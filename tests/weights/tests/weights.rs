use std::collections::HashMap;
use std::convert::Infallible;
use std::path::{Path, PathBuf};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
};
use std::time::Duration;

use axum::{
    Json, Router,
    body::Body,
    extract::Query,
    http::{HeaderMap, StatusCode, header::AUTHORIZATION},
    routing::{MethodRouter, get, head},
};
use protocol::{
    DownloadHubVisionRequest, DownloadHubWeightRequest, HostMemory, HubWeightSort,
    LinkedLocalWeight, MemoryFitLevel, MemoryKind, WeightDownloadState, WeightSource,
    WeightsFormat,
};
use tokio::net::TcpListener;
use weights::{CatalogVariant, CatalogWeight, InspectedLocalWeight, WeightError, WeightStore};

const COMMIT_SHA: &str = "0123456789abcdef0123456789abcdef01234567";

/// Spawns an ephemeral local Axum mock server for `routes` and returns its base URL.
async fn spawn_routes<const N: usize>(routes: [(&str, MethodRouter); N]) -> String {
    let router = routes
        .into_iter()
        .fold(Router::new(), |r, (path, handler)| r.route(path, handler));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, router).await.unwrap();
    });
    format!("http://{addr}")
}

/// Seeds a file in standard Hugging Face Hub cache layout (`blobs/`, `refs/main`, `snapshots/`).
fn seed_hf_cached_file(cache_dir: &Path, repo: &str, filename: &str, etag: &str, bytes: &[u8]) {
    let repo_dir = cache_dir.join(format!("models--{}", repo.replace('/', "--")));
    let snap_dir = repo_dir.join("snapshots").join(COMMIT_SHA);
    for dir in [
        repo_dir.join("blobs"),
        snap_dir.clone(),
        repo_dir.join("refs"),
    ] {
        std::fs::create_dir_all(dir).unwrap();
    }
    let blob_path = repo_dir.join("blobs").join(etag);
    std::fs::write(&blob_path, bytes).unwrap();
    std::fs::write(repo_dir.join("refs").join("main"), COMMIT_SHA).unwrap();
    let pointer = snap_dir.join(filename);
    if let Some(parent) = pointer.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    #[cfg(unix)]
    {
        let depth = Path::new(filename).components().count().saturating_sub(1);
        let rel_prefix = "../".repeat(depth + 2);
        std::os::unix::fs::symlink(format!("{rel_prefix}blobs/{etag}"), pointer).unwrap();
    }
    #[cfg(windows)]
    std::fs::copy(&blob_path, pointer).unwrap();
}

/// Returns `<cache_dir>/models--<owner>--<name>/blobs/<blob_name>`.
fn blob_path(cache_dir: &Path, repo: &str, blob_name: &str) -> PathBuf {
    cache_dir
        .join(format!("models--{}", repo.replace('/', "--")))
        .join("blobs")
        .join(blob_name)
}

/// Builds a [`WeightStore`] wrapped in [`Arc`] pointed at `endpoint`.
fn test_store(cache_dir: &Path, catalog: Vec<CatalogWeight>, endpoint: String) -> Arc<WeightStore> {
    Arc::new(WeightStore::new(cache_dir.to_path_buf(), catalog).with_endpoint(Some(endpoint)))
}

/// Builds a single-variant GGUF [`CatalogWeight`] fixture with standard test defaults.
fn test_weight(id: &str, repo: &str, files: &[&str], size_bytes: u64) -> CatalogWeight {
    CatalogWeight {
        id: id.to_string(),
        name: id.to_string(),
        format: WeightsFormat::Gguf,
        parameters: "0.8B".to_string(),
        license: "Apache 2.0".to_string(),
        variants: vec![CatalogVariant {
            id: id.to_string(),
            quantization: "Q4_K_M".to_string(),
            repo: repo.to_string(),
            files: files.iter().map(|f| (*f).to_string()).collect(),
            size_bytes,
        }],
    }
}

/// Finds a [`protocol::WeightVariant`] by variant `id` across all grouped models in `snap`.
fn find_variant<'a>(
    snap: &'a protocol::WeightsResponse,
    weight_id: &str,
) -> Option<&'a protocol::WeightVariant> {
    snap.weights
        .iter()
        .flat_map(|model| model.variants.iter())
        .find(|variant| variant.id == weight_id)
}

/// Polls `cond` every 20 ms until it returns `true`, failing with `msg` after 3 seconds.
async fn wait_until(msg: &str, mut cond: impl FnMut() -> bool) {
    tokio::time::timeout(Duration::from_secs(3), async {
        while !cond() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect(msg);
}

/// Polls `store.snapshot("")` until `weight_id` reaches `Failed`.
async fn wait_failed(store: &WeightStore, weight_id: &str) {
    wait_until(&format!("{weight_id} should fail"), || {
        find_variant(&store.snapshot(""), weight_id)
            .is_some_and(|v| matches!(v.download, WeightDownloadState::Failed { .. }))
    })
    .await;
}

/// Polls `store.snapshot("")` until `weight_id` finishes downloading `size_bytes`.
async fn wait_downloaded(store: &WeightStore, weight_id: &str, size_bytes: u64) {
    wait_until(&format!("{weight_id} should finish downloading"), || {
        find_variant(&store.snapshot(""), weight_id)
            .is_some_and(|v| v.download == WeightDownloadState::Downloaded { size_bytes })
    })
    .await;
}

/// Builds standard Hugging Face Hub `Content-Length`, `ETag`, and `x-repo-commit` response headers.
fn hf_headers(len: usize, etag: &str) -> [(&'static str, String); 3] {
    [
        ("content-length", len.to_string()),
        ("etag", format!("\"{etag}\"")),
        ("x-repo-commit", COMMIT_SHA.to_string()),
    ]
}

/// Builds a `HEAD` + `GET` mock route serving a static in-memory payload with Hub metadata headers.
fn static_file_route(etag: &'static str, body: Vec<u8>) -> MethodRouter {
    let len = body.len();
    head(move || async move { hf_headers(len, etag) })
        .get(move || std::future::ready((hf_headers(body.len(), etag), body.clone())))
}

/// Builds a `HEAD` + `GET` mock route streaming 51,200 bytes slowly in 256-byte chunks.
fn slow_file_route(etag: &'static str, fill: u8, delay_ms: u64) -> MethodRouter {
    head(move || async move { hf_headers(51_200, etag) }).get(move || async move {
        let stream = futures::stream::unfold(0usize, move |i| async move {
            tokio::time::sleep(Duration::from_millis(delay_ms)).await;
            (i < 200).then(|| (Ok::<Vec<u8>, Infallible>(vec![fill; 256]), i + 1))
        });
        (hf_headers(51_200, etag), Body::from_stream(stream))
    })
}

/// Builds a `HEAD` mock route advertising a 302 Xet redirect with linked ETag, size, and hash.
fn xet_head_route(
    filename: &'static str,
    etag: impl Into<String>,
    size: usize,
    xet_hash: String,
) -> MethodRouter {
    let etag_header = format!("\"{}\"", etag.into());
    let size_header = size.to_string();
    head(move || {
        let hash = xet_hash.clone();
        let etag = etag_header.clone();
        let size = size_header.clone();
        async move {
            (
                StatusCode::FOUND,
                [
                    (
                        "location",
                        format!("https://cdn.example.invalid/{filename}"),
                    ),
                    ("x-linked-etag", etag),
                    ("x-linked-size", size),
                    ("x-repo-commit", COMMIT_SHA.to_string()),
                    ("x-xet-hash", hash),
                ],
            )
        }
    })
}

/// Builds a 4 KiB `HEAD` mock Xet redirect route for `part` and `xet_hash`.
fn xet_redirect_route(part: &'static str, xet_hash: &'static str) -> MethodRouter {
    xet_head_route(part, format!("xet-{part}"), 4096, xet_hash.to_string())
}

/// Builds a `HEAD` + `GET` mock route returning `502 Bad Gateway`.
fn bad_gateway_route() -> MethodRouter {
    head(|| async { StatusCode::BAD_GATEWAY }).get(|| async { StatusCode::BAD_GATEWAY })
}

/// Builds a `GET` mock route returning a fixed JSON payload.
fn json_route(payload: serde_json::Value) -> MethodRouter {
    get(move || std::future::ready(Json(payload.clone())))
}

#[test]
fn default_catalog_groups_starter_models_and_variants() {
    let defaults = CatalogWeight::defaults();
    assert_eq!(defaults.len(), 2);

    let qwen35 = &defaults[0];
    assert_eq!(qwen35.id, "qwen3.5-0.8b");
    assert_eq!(qwen35.name, "Qwen3.5 0.8B");
    assert_eq!(qwen35.format, WeightsFormat::Gguf);
    assert_eq!(qwen35.parameters, "0.8B");
    assert_eq!(qwen35.license, "Apache 2.0");
    assert_eq!(qwen35.variants.len(), 2);

    assert_eq!(qwen35.variants[0].id, "qwen3.5-0.8b-gguf-q4_k_m");
    assert_eq!(qwen35.variants[0].quantization, "Q4_K_M");
    assert_eq!(qwen35.variants[0].repo, "unsloth/Qwen3.5-0.8B-GGUF");
    assert_eq!(qwen35.variants[0].files, vec!["Qwen3.5-0.8B-Q4_K_M.gguf"]);
    assert_eq!(qwen35.variants[0].size_bytes, 532_517_120);

    assert_eq!(qwen35.variants[1].id, "qwen3.5-0.8b-gguf-q8_0");
    assert_eq!(qwen35.variants[1].quantization, "Q8_0");
    assert_eq!(qwen35.variants[1].repo, "unsloth/Qwen3.5-0.8B-GGUF");
    assert_eq!(qwen35.variants[1].files, vec!["Qwen3.5-0.8B-Q8_0.gguf"]);
    assert_eq!(qwen35.variants[1].size_bytes, 811_843_840);

    let qwen4 = &defaults[1];
    assert_eq!(qwen4.id, "qwen4-35b-a3b");
    assert_eq!(qwen4.name, "Qwen4 35B A3B");
    assert_eq!(qwen4.format, WeightsFormat::Gguf);
    assert_eq!(qwen4.parameters, "35B-A3B");
    assert_eq!(qwen4.license, "Apache 2.0");
    assert_eq!(qwen4.variants.len(), 2);

    assert_eq!(qwen4.variants[0].id, "qwen4-35b-a3b-gguf-q4_k");
    assert_eq!(qwen4.variants[0].quantization, "Q4_K");
    assert_eq!(qwen4.variants[0].repo, "ggml-org/Qwen4-35B-A3B-GGUF");
    assert_eq!(
        qwen4.variants[0].files,
        vec![
            "Qwen4-35B-A3B-Q4_K-00001-of-00003.gguf",
            "Qwen4-35B-A3B-Q4_K-00002-of-00003.gguf",
            "Qwen4-35B-A3B-Q4_K-00003-of-00003.gguf",
        ]
    );
    assert_eq!(qwen4.variants[0].size_bytes, 32_897_838_496);

    assert_eq!(qwen4.variants[1].id, "qwen4-35b-a3b-gguf-q8_0");
    assert_eq!(qwen4.variants[1].quantization, "Q8_0");
    assert_eq!(qwen4.variants[1].repo, "ggml-org/Qwen4-35B-A3B-GGUF");
    assert_eq!(
        qwen4.variants[1].files,
        vec![
            "Qwen4-35B-A3B-Q8_0-00001-of-00003.gguf",
            "Qwen4-35B-A3B-Q8_0-00002-of-00003.gguf",
            "Qwen4-35B-A3B-Q8_0-00003-of-00003.gguf",
        ]
    );
    assert_eq!(qwen4.variants[1].size_bytes, 49_003_965_856);
}

#[tokio::test]
async fn shared_repo_cancel_and_delete_do_not_clobber_sibling_download_or_cache() {
    let cache_dir = tempfile::tempdir().unwrap();
    let mock_hf = spawn_routes([
        (
            "/test/shared/resolve/main/q4.gguf",
            slow_file_route("q4-etag", b'4', 35),
        ),
        ("/test/shared/resolve/main/q8.gguf", bad_gateway_route()),
    ])
    .await;

    let catalog = vec![
        test_weight("shared-q4", "test/shared", &["q4.gguf"], 51_200),
        test_weight("shared-q8", "test/shared", &["q8.gguf"], 102_400),
    ];
    let store = test_store(cache_dir.path(), catalog, mock_hf);

    // Start slow q4 download and wait until its .incomplete blob is created on disk.
    store.start_download("shared-q4").unwrap();
    let q4_incomplete = blob_path(cache_dir.path(), "test/shared", "q4-etag.incomplete");
    wait_until("q4 download should create .incomplete blob", || {
        q4_incomplete.exists()
    })
    .await;

    // Starting a sibling while q4 is active queues it cleanly without touching q4's .incomplete blob.
    store.start_download("shared-q8").unwrap();
    assert_eq!(
        find_variant(&store.snapshot(""), "shared-q8")
            .unwrap()
            .download,
        WeightDownloadState::Queued {
            position: 1,
            downloaded_bytes: 0,
            total_bytes: Some(102_400),
        }
    );
    assert!(matches!(
        store.delete("shared-q8", ""),
        Err(WeightError::Conflict(_))
    ));

    // Cancelling or deleting the queued sibling must not wipe q4's active .incomplete blob.
    store.cancel_download("shared-q8").unwrap();
    assert!(
        q4_incomplete.exists(),
        "cancelling queued sibling must not wipe active .incomplete blob in shared repo"
    );

    store.delete("shared-q8", "").unwrap();
    assert!(
        q4_incomplete.exists(),
        "deleting sibling must not wipe active .incomplete blob in shared repo"
    );

    // Cancelling the active download in the shared repo cleans up its .incomplete blob.
    store.cancel_download("shared-q4").unwrap();
    assert!(!q4_incomplete.exists());

    // Once idle, starting shared-q8 runs immediately and fails cleanly.
    store.start_download("shared-q8").unwrap();
    wait_failed(&store, "shared-q8").await;
}

#[tokio::test]
async fn xet_advertised_files_use_direct_xet_token_endpoint_and_clean_up_on_error() {
    let cache_dir = tempfile::tempdir().unwrap();
    let token_hits = Arc::new(AtomicUsize::new(0));
    let token_hits_route = Arc::clone(&token_hits);

    let mock_hf = spawn_routes([
        (
            "/test/xetrepo/resolve/main/part-1.gguf",
            xet_redirect_route(
                "part-1",
                "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
            ),
        ),
        (
            "/test/xetrepo/resolve/main/part-2.gguf",
            xet_redirect_route(
                "part-2",
                "fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210",
            ),
        ),
        (
            "/api/models/test/xetrepo/xet-read-token/{rev}",
            get(move || {
                token_hits_route.fetch_add(1, Ordering::SeqCst);
                async { StatusCode::SERVICE_UNAVAILABLE }
            }),
        ),
    ])
    .await;

    let catalog = vec![test_weight(
        "xet-weights",
        "test/xetrepo",
        &["part-1.gguf", "part-2.gguf"],
        8192,
    )];
    let store = test_store(cache_dir.path(), catalog, mock_hf);

    store.start_download("xet-weights").unwrap();
    wait_failed(&store, "xet-weights").await;

    assert_eq!(
        token_hits.load(Ordering::SeqCst),
        1,
        "direct Xet download path should request xet-read-token once from the Hub"
    );
    let snap = store.snapshot("");
    let WeightDownloadState::Failed { message } = &snap.weights[0].variants[0].download else {
        panic!("expected Failed state");
    };
    assert!(
        message.contains("Xet"),
        "expected Xet error message, got: {message}"
    );
}

#[test]
fn weight_store_reuses_preexisting_shared_hf_cache_without_network() {
    let cache_dir = tempfile::tempdir().unwrap();
    seed_hf_cached_file(
        cache_dir.path(),
        "test/preexisting",
        "preexisting.gguf",
        "preexisting-etag",
        b"cached-gguf-payload",
    );

    let mut entry = test_weight("preexisting", "test/preexisting", &["preexisting.gguf"], 19);
    entry.name = "Preexisting".to_string();
    let store = WeightStore::new(cache_dir.path().to_path_buf(), vec![entry]);
    let snap = store.snapshot("");
    assert_eq!(
        snap.weights[0].variants[0].download,
        WeightDownloadState::Downloaded { size_bytes: 19 }
    );

    let gguf = store.resolve_loadable("preexisting").unwrap();
    assert_eq!(gguf.format, WeightsFormat::Gguf);
    assert_eq!(gguf.name, "Preexisting · Q4_K_M");
    assert_eq!(std::fs::read(&gguf.path).unwrap(), b"cached-gguf-payload");
}

#[tokio::test]
async fn weight_store_downloads_resolves_cancels_fails_and_deletes() {
    let cache_dir = tempfile::tempdir().unwrap();
    let stale_incomplete = blob_path(cache_dir.path(), "test/fast", "old-etag.incomplete");
    std::fs::create_dir_all(stale_incomplete.parent().unwrap()).unwrap();
    std::fs::write(&stale_incomplete, b"stale").unwrap();

    let payload = vec![b'G'; 4096];
    let mock_hf = spawn_routes([
        (
            "/test/fast/resolve/main/fast.gguf",
            static_file_route("fast-etag-sha", payload.clone()),
        ),
        (
            "/test/slow/resolve/main/slow.gguf",
            slow_file_route("slow-etag-sha", b'x', 40),
        ),
        ("/test/fail/resolve/main/fail.gguf", bad_gateway_route()),
    ])
    .await;

    let mut fast = test_weight(
        "fast-weights",
        "test/fast",
        &["fast.gguf"],
        payload.len() as u64,
    );
    fast.name = "Fast Test".to_string();
    let catalog = vec![
        fast,
        test_weight("slow-weights", "test/slow", &["slow.gguf"], 51_200),
        test_weight("fail-weights", "test/fail", &["fail.gguf"], 1024),
    ];
    let store = test_store(cache_dir.path(), catalog, mock_hf);

    // Stale .incomplete files are cleaned at construction time.
    assert!(!stale_incomplete.exists());

    // Unknown weights IDs return NotFound.
    assert!(matches!(
        store.start_download("missing"),
        Err(WeightError::NotFound(_))
    ));
    assert!(matches!(
        store.resolve_loadable("fast-weights"),
        Err(WeightError::Conflict(_))
    ));

    // Fast GGUF download completes into standard HF cache blobs + snapshots symlink.
    store.start_download("fast-weights").unwrap();
    wait_downloaded(&store, "fast-weights", payload.len() as u64).await;

    let loadable = store.resolve_loadable("fast-weights").unwrap();
    let fast_blob = blob_path(cache_dir.path(), "test/fast", "fast-etag-sha");
    assert_eq!(loadable.format, WeightsFormat::Gguf);
    assert_eq!(std::fs::read(&loadable.path).unwrap(), payload);
    assert!(fast_blob.is_file());

    // Active weights cannot be deleted; inactive weights delete both snapshot pointer and blob.
    assert!(matches!(
        store.delete("fast-weights", "Fast Test · Q4_K_M"),
        Err(WeightError::Conflict(_))
    ));
    store.delete("fast-weights", "").unwrap();
    assert!(!loadable.path.exists());
    assert!(!fast_blob.exists());

    // Slow download rejects delete/load while active, then cancels and deletes .incomplete.
    store.start_download("slow-weights").unwrap();
    tokio::time::sleep(Duration::from_millis(120)).await;
    assert!(matches!(
        store.resolve_loadable("slow-weights"),
        Err(WeightError::Conflict(_))
    ));
    assert!(matches!(
        store.delete("slow-weights", ""),
        Err(WeightError::Conflict(_))
    ));
    store.cancel_download("slow-weights").unwrap();
    assert_eq!(
        store.snapshot("").weights[1].variants[0].download,
        WeightDownloadState::NotDownloaded
    );
    assert!(!blob_path(cache_dir.path(), "test/slow", "slow-etag-sha.incomplete").exists());

    // Upstream HTTP failure records Failed state.
    store.start_download("fail-weights").unwrap();
    wait_failed(&store, "fail-weights").await;
}

#[tokio::test]
async fn search_hub_returns_flat_repos_with_dates_scale_and_empty_query_browsing() {
    let seen = Arc::new(Mutex::new((None::<String>, String::new())));
    let seen_route = Arc::clone(&seen);
    let mock_hf = spawn_routes([(
        "/api/models",
        get(move |Query(params): Query<HashMap<String, String>>| {
            *seen_route.lock().unwrap() = (
                params.get("search").cloned(),
                params.get("sort").cloned().unwrap_or_default(),
            );
            async {
                Json(serde_json::json!([
                    {
                        "id": "unsloth/gemma-3-4b-it-GGUF",
                        "downloads": 193167,
                        "likes": 418,
                        "gated": false,
                        "private": false,
                        "createdAt": "2025-03-12T09:04:23.000Z",
                        "lastModified": "2026-11-10T01:00:00.000Z",
                        "tags": ["gguf", "base_model:google/gemma-3-4b-it", "license:gemma"],
                        "gguf": {
                            "total": 3_880_263_168u64,
                            "context_length": 131_072,
                            "architecture": "gemma3"
                        }
                    },
                    {
                        "id": "ggml-org/gemma-3-4b-it-GGUF",
                        "downloads": 161060,
                        "likes": 210,
                        "gated": false,
                        "private": false,
                        "createdAt": "2025-03-13T01:00:00.000Z",
                        "lastModified": "2026-11-12T01:00:00.000Z",
                        "tags": ["gguf", "base_model:quantized:google/gemma-3-4b-it", "license:gemma"],
                        "gguf": {
                            "total": 26_817_024u64
                        }
                    },
                    {
                        "id": "bartowski/Llama-3.2-3B-Instruct-GGUF",
                        "downloads": 80000,
                        "likes": 950,
                        "gated": "manual",
                        "private": false,
                        "createdAt": "2026-12-18T12:00:00.000Z",
                        "lastModified": "2026-12-20T01:00:00.000Z",
                        "tags": ["gguf", "license:llama3.2"],
                        "gguf": {
                            "total": 3_212_749_824u64,
                            "context_length": 131_072,
                            "architecture": "llama"
                        }
                    }
                ]))
            }
        }),
    )])
    .await;

    let cache_dir = tempfile::tempdir().unwrap();
    let store = test_store(cache_dir.path(), vec![], mock_hf);

    let resp = store
        .search_hub(
            "https://huggingface.co/unsloth/gemma-3-4b-it-GGUF/tree/main",
            HubWeightSort::Downloads,
            12,
        )
        .await
        .unwrap();
    assert_eq!(
        *seen.lock().unwrap(),
        (
            Some("unsloth/gemma-3-4b-it-GGUF".to_string()),
            "downloads".to_string()
        )
    );
    assert_eq!(resp.results.len(), 3);

    // Every Hugging Face repository remains a distinct flat row with publish date and real scale.
    let gemma = &resp.results[0];
    assert_eq!(gemma.repo, "unsloth/gemma-3-4b-it-GGUF");
    assert_eq!(gemma.author, "unsloth");
    assert_eq!(gemma.name, "gemma-3-4b-it");
    assert_eq!(gemma.base_repo.as_deref(), Some("google/gemma-3-4b-it"));
    assert_eq!(
        gemma.created_at.as_deref(),
        Some("2025-03-12T09:04:23.000Z")
    );
    assert_eq!(gemma.parameters.as_deref(), Some("3.9B"));
    assert_eq!(gemma.context_length, Some(131_072));

    // Tiny sidecar-only gguf.total counts (< 100M) are omitted instead of showing bogus scale.
    assert_eq!(resp.results[1].repo, "ggml-org/gemma-3-4b-it-GGUF");
    assert_eq!(resp.results[1].parameters, None);

    // Polymorphic string `"manual"` decodes to `gated == true`.
    let llama = &resp.results[2];
    assert_eq!(llama.name, "Llama-3.2-3B-Instruct");
    assert!(llama.gated);
    assert_eq!(llama.license.as_deref(), Some("llama3.2"));

    // Sorting by Newest sends `createdAt` and orders by publish date descending.
    let by_newest = store
        .search_hub("   ", HubWeightSort::Newest, 12)
        .await
        .unwrap();
    assert_eq!(*seen.lock().unwrap(), (None, "createdAt".to_string()));
    assert_eq!(by_newest.query, "");
    assert_eq!(
        by_newest.results[0].repo,
        "bartowski/Llama-3.2-3B-Instruct-GGUF"
    );

    // Sorting by Likes orders Llama (950 likes) before Gemma (418 likes).
    let by_likes = store
        .search_hub("gemma", HubWeightSort::Likes, 12)
        .await
        .unwrap();
    assert_eq!(seen.lock().unwrap().1, "likes");
    assert_eq!(by_likes.results[0].name, "Llama-3.2-3B-Instruct");
}

#[tokio::test]
async fn list_hub_variants_excludes_aux_groups_split_shards_and_sorts_by_size() {
    let mock_hf = spawn_routes([(
        "/api/models/unsloth/Qwen3.5-0.8B-GGUF/tree/main",
        json_route(serde_json::json!([
            { "type": "file", "path": "mmproj-BF16.gguf", "size": 207_346_528 },
            { "type": "file", "path": "imatrix_unsloth.gguf", "size": 12_000_000 },
            {
                "type": "file",
                "path": "BF16/Qwen3.5-0.8B-BF16-00002-of-00002.gguf",
                "size": 516_744_736u64,
                "lfs": { "size": 516_744_736u64 }
            },
            {
                "type": "file",
                "path": "BF16/Qwen3.5-0.8B-BF16-00001-of-00002.gguf",
                "size": 1_000_000_000u64,
                "lfs": { "size": 1_000_000_000u64 }
            },
            { "type": "file", "path": "Qwen3.5-0.8B-Q8_0.gguf", "size": 811_843_840u64 },
            { "type": "file", "path": "Qwen3.5-0.8B-Q4_K_M.gguf", "size": 532_517_120u64 },
            { "type": "file", "path": "Qwen3.5-0.8B-UD-IQ2_XXS.gguf", "size": 338_227_456u64 },
            { "type": "file", "path": "broken/model-00001-of-00003.gguf", "size": 1_000 }
        ])),
    )])
    .await;

    let cache_dir = tempfile::tempdir().unwrap();
    // Pre-cache Q8_0 locally so its live status reflects Downloaded.
    seed_hf_cached_file(
        cache_dir.path(),
        "unsloth/Qwen3.5-0.8B-GGUF",
        "Qwen3.5-0.8B-Q8_0.gguf",
        "q8-etag",
        b"cached-q8-bytes",
    );

    let store = test_store(cache_dir.path(), CatalogWeight::defaults(), mock_hf);
    let files = store
        .list_hub_variants(&["unsloth/Qwen3.5-0.8B-GGUF".to_string()], None)
        .await
        .unwrap();

    let quants: Vec<&str> = files
        .variants
        .iter()
        .map(|v| v.quantization.as_str())
        .collect();
    assert_eq!(quants, vec!["UD-IQ2_XXS", "Q4_K_M", "Q8_0", "BF16"]);

    // Built-in starter precisions reuse canonical catalog IDs while other precisions get
    // deterministic dynamic IDs.
    assert!(files.variants[0].weight_id.starts_with("hf--"));
    assert_eq!(files.variants[1].weight_id, "qwen3.5-0.8b-gguf-q4_k_m");
    assert_eq!(files.variants[2].weight_id, "qwen3.5-0.8b-gguf-q8_0");
    assert!(matches!(
        files.variants[2].download,
        WeightDownloadState::Downloaded { size_bytes: 15 }
    ));

    // Split BF16 shards are grouped and ordered 00001 before 00002 with summed bytes.
    assert_eq!(
        files.variants[3].files,
        vec![
            "BF16/Qwen3.5-0.8B-BF16-00001-of-00002.gguf".to_string(),
            "BF16/Qwen3.5-0.8B-BF16-00002-of-00002.gguf".to_string(),
        ]
    );
    assert_eq!(files.variants[3].size_bytes, 1_000_000_000 + 516_744_736);

    // Auxiliary mmproj and imatrix files are classified transparently rather than silently dropped.
    let aux: Vec<(&str, protocol::HubAuxiliaryRole)> = files
        .auxiliary_files
        .iter()
        .map(|f| (f.path.as_str(), f.role))
        .collect();
    assert_eq!(
        aux,
        vec![
            ("mmproj-BF16.gguf", protocol::HubAuxiliaryRole::Vision),
            (
                "imatrix_unsloth.gguf",
                protocol::HubAuxiliaryRole::Calibration
            ),
        ]
    );
}

#[tokio::test]
async fn custom_hub_download_persists_across_restart_and_cleans_up_on_cancel_and_delete() {
    let payload = b"custom-gguf-weights-payload".to_vec();
    let mock_hf = spawn_routes([
        (
            "/custom/Demo-3B-GGUF/resolve/main/Demo-3B-Q4_K_M.gguf",
            static_file_route("demo-q4-etag", payload.clone()),
        ),
        (
            "/custom/Demo-3B-GGUF/resolve/main/Demo-3B-Q8_0.gguf",
            slow_file_route("demo-q8-etag", 0xAB, 35),
        ),
    ])
    .await;

    let cache_dir = tempfile::tempdir().unwrap();
    let store = test_store(cache_dir.path(), vec![], mock_hf.clone());

    let demo_req = |file: &str, size_bytes: u64, quant: &str, license: Option<&str>| {
        DownloadHubWeightRequest {
            repo: "custom/Demo-3B-GGUF".to_string(),
            display_name: Some("Demo 3B".to_string()),
            files: vec![file.to_string()],
            size_bytes,
            quantization: Some(quant.to_string()),
            license: license.map(str::to_string),
            vision_files: None,
            vision_size_bytes: None,
            vision_quantization: None,
        }
    };

    // Start custom download and wait for completion.
    let started_id = store
        .start_hub_download(&demo_req(
            "Demo-3B-Q4_K_M.gguf",
            payload.len() as u64,
            "Q4_K_M",
            Some("MIT"),
        ))
        .unwrap();

    wait_downloaded(&store, &started_id, payload.len() as u64).await;

    // Simulate restart with an empty built-in catalog: cached custom GGUF is rediscovered as one
    // grouped model with the same variant ID.
    let restarted = test_store(cache_dir.path(), vec![], mock_hf);
    let restarted_snap = restarted.snapshot("");
    assert_eq!(restarted_snap.weights.len(), 1);
    assert_eq!(restarted_snap.weights[0].name, "Demo 3B");
    assert_eq!(restarted_snap.weights[0].variants.len(), 1);
    assert_eq!(restarted_snap.weights[0].variants[0].id, started_id);
    assert_eq!(restarted_snap.weights[0].variants[0].quantization, "Q4_K_M");
    let resolved = restarted.resolve_loadable(&started_id).unwrap();
    assert_eq!(std::fs::read(&resolved.path).unwrap(), payload);

    // Start a second quantization for the same model: both variants group under one model card.
    let slow_id = restarted
        .start_hub_download(&demo_req("Demo-3B-Q8_0.gguf", 51_200, "Q8_0", None))
        .unwrap();
    tokio::time::sleep(Duration::from_millis(80)).await;
    let grouped_snap = restarted.snapshot(&resolved.name);
    assert_eq!(grouped_snap.weights.len(), 1);
    assert_eq!(grouped_snap.weights[0].variants.len(), 2);
    assert!(grouped_snap.weights[0].variants[0].active);
    assert!(!grouped_snap.weights[0].variants[1].active);

    // Cancelling the second quantization drops only that variant while preserving the model card.
    restarted.cancel_download(&slow_id).unwrap();
    let after_cancel = restarted.snapshot("");
    assert_eq!(after_cancel.weights.len(), 1);
    assert_eq!(after_cancel.weights[0].variants.len(), 1);
    assert!(find_variant(&after_cancel, &slow_id).is_none());

    // Deleting the last remaining variant removes the custom model from both disk and snapshot.
    restarted.delete(&started_id, "").unwrap();
    assert!(restarted.snapshot("").weights.is_empty());
    assert!(!resolved.path.exists());
}

#[tokio::test]
async fn list_hub_variants_merges_multiple_uploaders_and_fetches_cleaned_model_card() {
    let mock_hf = spawn_routes([
        (
            "/api/models/unsloth/gemma-3-4b-it-GGUF/tree/main",
            json_route(serde_json::json!([
                { "type": "file", "path": "gemma-3-4b-it-Q4_K_M.gguf", "size": 2_500_000_000u64 },
                { "type": "file", "path": "gemma-3-4b-it-UD-Q4_K_XL.gguf", "size": 2_600_000_000u64 }
            ])),
        ),
        (
            "/api/models/ggml-org/gemma-3-4b-it-GGUF/tree/main",
            json_route(serde_json::json!([
                { "type": "file", "path": "gemma-3-4b-it-Q4_K_M.gguf", "size": 2_490_000_000u64 },
                { "type": "file", "path": "gemma-3-4b-it-f16.gguf", "size": 7_800_000_000u64 }
            ])),
        ),
        (
            "/api/models/unsloth/gemma-3-4b-it-GGUF",
            json_route(serde_json::json!({
                "id": "unsloth/gemma-3-4b-it-GGUF",
                "lastModified": "2025-08-14T19:57:28.000Z",
                "pipeline_tag": "image-text-to-text",
                "tags": ["gguf", "license:gemma"],
                "gguf": {
                    "architecture": "gemma3",
                    "context_length": 131072,
                    "total": 3_880_263_168u64
                }
            })),
        ),
        (
            "/google/gemma-3-4b-it/raw/main/README.md",
            get(|| async { StatusCode::UNAUTHORIZED }),
        ),
        (
            "/unsloth/gemma-3-4b-it-GGUF/raw/main/README.md",
            get(|| async {
                "---\nlicense: gemma\n---\n<div><p><strong>Gemma 3 4B IT</strong> is a lightweight open model.</p></div>\n\n[![badge](https://example.com/b.svg)](https://example.com)\n\nSupports [128K context](https://example.com) and [Gemma Terms][terms].\n\n[terms]: https://example.com/terms\n"
            }),
        ),
    ])
    .await;

    let cache_dir = tempfile::tempdir().unwrap();
    let store = test_store(cache_dir.path(), vec![], mock_hf);
    let detail = store
        .list_hub_variants(
            &[
                "unsloth/gemma-3-4b-it-GGUF".to_string(),
                "ggml-org/gemma-3-4b-it-GGUF".to_string(),
            ],
            Some("google/gemma-3-4b-it"),
        )
        .await
        .unwrap();

    // Distinct `(repo, files)` entries across uploaders are preserved without lossy precision
    // clobbering, sorted ascending by total byte size.
    let quants: Vec<(&str, &str)> = detail
        .variants
        .iter()
        .map(|v| (v.quantization.as_str(), v.repo.as_str()))
        .collect();
    assert_eq!(
        quants,
        vec![
            ("Q4_K_M", "ggml-org/gemma-3-4b-it-GGUF"),
            ("Q4_K_M", "unsloth/gemma-3-4b-it-GGUF"),
            ("UD-Q4_K_XL", "unsloth/gemma-3-4b-it-GGUF"),
            ("F16", "ggml-org/gemma-3-4b-it-GGUF"),
        ]
    );

    // Model card falls back cleanly from 401 gated base repo to primary GGUF README and strips HTML/YAML.
    let card = detail.card.expect("model card should be populated");
    assert_eq!(card.architecture.as_deref(), Some("gemma3"));
    assert_eq!(card.parameters.as_deref(), Some("3.9B"));
    assert_eq!(card.context_length, Some(131_072));
    assert_eq!(card.license.as_deref(), Some("gemma"));
    assert!(
        card.summary
            .contains("Gemma 3 4B IT is a lightweight open model.")
    );
    assert!(
        card.summary
            .contains("Supports 128K context and Gemma Terms.")
    );
    assert!(!card.summary.contains("[terms]"));
    assert!(!card.summary.contains("<div>"));
    assert!(!card.summary.contains("license: gemma"));
    assert!(!card.summary.contains("badge"));
}

#[tokio::test]
async fn custom_quantization_for_builtin_model_merges_into_same_model_group() {
    let payload = b"qwen-q5-gguf-payload".to_vec();
    let mock_hf = spawn_routes([(
        "/unsloth/Qwen3.5-0.8B-GGUF/resolve/main/Qwen3.5-0.8B-Q5_K_M.gguf",
        static_file_route("qwen-q5-etag", payload.clone()),
    )])
    .await;

    let cache_dir = tempfile::tempdir().unwrap();
    let store = test_store(cache_dir.path(), CatalogWeight::defaults(), mock_hf);

    let custom_id = store
        .start_hub_download(&DownloadHubWeightRequest {
            repo: "unsloth/Qwen3.5-0.8B-GGUF".to_string(),
            display_name: Some("Qwen3.5 0.8B".to_string()),
            files: vec!["Qwen3.5-0.8B-Q5_K_M.gguf".to_string()],
            size_bytes: 590_057_728,
            quantization: Some("Q5_K_M".to_string()),
            license: Some("Apache 2.0".to_string()),
            vision_files: None,
            vision_size_bytes: None,
            vision_quantization: None,
        })
        .unwrap();
    wait_downloaded(&store, &custom_id, payload.len() as u64).await;

    let snap = store.snapshot("");
    assert_eq!(snap.weights.len(), 2);
    assert_eq!(snap.weights[0].name, "Qwen3.5 0.8B");
    let quants: Vec<&str> = snap.weights[0]
        .variants
        .iter()
        .map(|v| v.quantization.as_str())
        .collect();
    assert_eq!(quants, vec!["Q4_K_M", "Q5_K_M", "Q8_0"]);
}

#[tokio::test]
async fn list_hub_variants_and_cache_discovery_exclude_mtp_sidecars_and_reuse_qwen4_catalog_ids() {
    let mock_hf = spawn_routes([
        (
            "/api/models/ggml-org/Qwen4-35B-A3B-GGUF/tree/main",
            json_route(serde_json::json!([
                { "type": "file", "path": "imatrix-Qwen4-35B-A3B.gguf", "size": 389_436_480u64 },
                { "type": "file", "path": "mmproj-Qwen4-35B-A3B-BF16.gguf", "size": 902_822_368u64 },
                { "type": "file", "path": "mtp-Qwen4-35B-A3B-Q4_K_M.gguf", "size": 1_288_913_120u64 },
                { "type": "file", "path": "mtp-Qwen4-35B-A3B-Q8_0.gguf", "size": 2_018_664_448u64 },
                { "type": "file", "path": "mtp-Qwen4-35B-A3B-BF16.gguf", "size": 3_763_560_448u64 },
                { "type": "file", "path": "Qwen4-35B-A3B-Q4_K-00001-of-00003.gguf", "size": 10_948_032u64 },
                { "type": "file", "path": "Qwen4-35B-A3B-Q4_K-00002-of-00003.gguf", "size": 27_989_660_224u64 },
                { "type": "file", "path": "Qwen4-35B-A3B-Q4_K-00003-of-00003.gguf", "size": 4_897_230_240u64 },
                { "type": "file", "path": "Qwen4-35B-A3B-Q8_0-00001-of-00003.gguf", "size": 10_948_032u64 },
                { "type": "file", "path": "Qwen4-35B-A3B-Q8_0-00002-of-00003.gguf", "size": 42_619_392_576u64 },
                { "type": "file", "path": "Qwen4-35B-A3B-Q8_0-00003-of-00003.gguf", "size": 6_373_625_248u64 }
            ])),
        ),
        (
            "/api/models/unsloth/Qwen4-35B-A3B-GGUF/tree/main",
            json_route(serde_json::json!([
                { "type": "file", "path": "MTP/mtp-Qwen4-35B-A3B-Q8_0.gguf", "size": 2_006_805_984u64 },
                { "type": "file", "path": "UD-Q4_K_M/Qwen4-35B-A3B-UD-Q4_K_M-00001-of-00002.gguf", "size": 23_664_328_800u64 },
                { "type": "file", "path": "UD-Q4_K_M/Qwen4-35B-A3B-UD-Q4_K_M-00002-of-00002.gguf", "size": 11_520_258_240u64 }
            ])),
        ),
    ])
    .await;

    let cache_dir = tempfile::tempdir().unwrap();
    // Seed a cached MTP sidecar file to verify offline cache discovery ignores it too.
    seed_hf_cached_file(
        cache_dir.path(),
        "ggml-org/Qwen4-35B-A3B-GGUF",
        "mtp-Qwen4-35B-A3B-Q4_K_M.gguf",
        "mtp-q4-etag",
        b"mtp-draft-head",
    );

    let store = test_store(cache_dir.path(), CatalogWeight::defaults(), mock_hf);
    let snap = store.snapshot("");
    let qwen4_group = snap
        .weights
        .iter()
        .find(|m| m.id == "qwen4-35b-a3b")
        .expect("Qwen4 starter model should be present");
    assert_eq!(qwen4_group.variants.len(), 2);

    let files = store
        .list_hub_variants(
            &[
                "ggml-org/Qwen4-35B-A3B-GGUF".to_string(),
                "unsloth/Qwen4-35B-A3B-GGUF".to_string(),
            ],
            None,
        )
        .await
        .unwrap();

    let summary: Vec<(&str, &str, u64)> = files
        .variants
        .iter()
        .map(|v| (v.quantization.as_str(), v.weight_id.as_str(), v.size_bytes))
        .collect();
    assert_eq!(
        summary,
        vec![
            ("Q4_K", "qwen4-35b-a3b-gguf-q4_k", 32_897_838_496),
            (
                "UD-Q4_K_M",
                files.variants[1].weight_id.as_str(),
                35_184_587_040
            ),
            ("Q8_0", "qwen4-35b-a3b-gguf-q8_0", 49_003_965_856),
        ]
    );
    assert!(files.variants[1].weight_id.starts_with("hf--"));
    assert_eq!(files.auxiliary_files.len(), 6);
    assert_eq!(
        files
            .auxiliary_files
            .iter()
            .filter(|f| f.role == protocol::HubAuxiliaryRole::Draft)
            .count(),
        4
    );
}

#[tokio::test]
async fn muse_glimmer_dflash_sidecars_and_duplicate_labels_do_not_clobber_real_weights() {
    let q8_full = 29_635_274_342u64; // 27.6 GB
    let nvfp4_full = 16_320_875_725u64; // 15.2 GB
    let dflash_q8 = 2_963_527_434u64; // 2.8 GB
    let dflash_q4 = 1_932_735_283u64; // 1.8 GB
    let mmproj_size = 900_000_000u64;
    let lora_size = 320_000_000u64;
    let imatrix_size = 45_000_000u64;

    let mock_hf = spawn_routes([(
        "/api/models/unsloth/Muse-Glimmer-1.5-30B-GGUF/tree/main",
        json_route(serde_json::json!([
            { "type": "file", "path": "dflash/dflash-Muse-Glimmer-1.5-30B-Q8_0.gguf", "size": dflash_q8 },
            { "type": "file", "path": "dflash-Muse-Glimmer-1.5-30B-Q4_K_M.gguf", "size": dflash_q4 },
            { "type": "file", "path": "mmproj-Muse-Glimmer-1.5-30B-BF16.gguf", "size": mmproj_size },
            { "type": "file", "path": "Muse-Glimmer-1.5-30B-LoRA.gguf", "size": lora_size },
            { "type": "file", "path": "imatrix-Muse-Glimmer-1.5-30B.gguf", "size": imatrix_size },
            { "type": "file", "path": "Muse-Glimmer-1.5-30B-Q8_0.gguf", "size": q8_full },
            { "type": "file", "path": "Muse-Glimmer-1.5-30B-NVFP4.gguf", "size": nvfp4_full },
            { "type": "file", "path": "Muse-Glimmer-1.5-30B-customA.gguf", "size": 12_000_000_000u64 },
            { "type": "file", "path": "Muse-Glimmer-1.5-30B-customB.gguf", "size": 13_000_000_000u64 }
        ])),
    )])
    .await;

    let cache_dir = tempfile::tempdir().unwrap();
    // Pre-cache auxiliary sidecars locally to prove offline cache discovery skips all of them.
    for (path, etag) in [
        (
            "dflash/dflash-Muse-Glimmer-1.5-30B-Q8_0.gguf",
            "dflash-etag",
        ),
        ("mmproj-Muse-Glimmer-1.5-30B-BF16.gguf", "mmproj-etag"),
        ("Muse-Glimmer-1.5-30B-LoRA.gguf", "lora-etag"),
        ("imatrix-Muse-Glimmer-1.5-30B.gguf", "imatrix-etag"),
    ] {
        seed_hf_cached_file(
            cache_dir.path(),
            "unsloth/Muse-Glimmer-1.5-30B-GGUF",
            path,
            etag,
            b"aux-sidecar",
        );
    }

    let store = test_store(cache_dir.path(), vec![], mock_hf);
    assert!(
        store.snapshot("").weights.is_empty(),
        "cached auxiliary sidecars must never appear as runnable chat weights"
    );

    let files = store
        .list_hub_variants(&["unsloth/Muse-Glimmer-1.5-30B-GGUF".to_string()], None)
        .await
        .unwrap();

    // Real Q8_0 (27.6 GB), NVFP4 (15.2 GB), and both disambiguated custom files survive intact.
    let loaded: Vec<(&str, u64)> = files
        .variants
        .iter()
        .map(|v| (v.quantization.as_str(), v.size_bytes))
        .collect();
    assert_eq!(
        loaded,
        vec![
            ("customA", 12_000_000_000),
            ("customB", 13_000_000_000),
            ("NVFP4", nvfp4_full),
            ("Q8_0", q8_full),
        ]
    );

    // Every auxiliary sidecar is classified with its role and sorted by role, size, path.
    let aux: Vec<(&str, protocol::HubAuxiliaryRole, u64)> = files
        .auxiliary_files
        .iter()
        .map(|f| (f.path.as_str(), f.role, f.size_bytes))
        .collect();
    assert_eq!(
        aux,
        vec![
            (
                "dflash-Muse-Glimmer-1.5-30B-Q4_K_M.gguf",
                protocol::HubAuxiliaryRole::Draft,
                dflash_q4,
            ),
            (
                "dflash/dflash-Muse-Glimmer-1.5-30B-Q8_0.gguf",
                protocol::HubAuxiliaryRole::Draft,
                dflash_q8,
            ),
            (
                "mmproj-Muse-Glimmer-1.5-30B-BF16.gguf",
                protocol::HubAuxiliaryRole::Vision,
                mmproj_size,
            ),
            (
                "imatrix-Muse-Glimmer-1.5-30B.gguf",
                protocol::HubAuxiliaryRole::Calibration,
                imatrix_size,
            ),
            (
                "Muse-Glimmer-1.5-30B-LoRA.gguf",
                protocol::HubAuxiliaryRole::Adapter,
                lora_size,
            ),
        ]
    );
}

#[tokio::test]
async fn saved_hf_home_token_is_sent_on_hub_search_probe_and_xet_token_requests() {
    type AuthLog = Arc<Mutex<Vec<(String, Option<String>)>>>;

    let seen_auth: AuthLog = Arc::new(Mutex::new(Vec::new()));
    let record = |label: &'static str, log: &AuthLog| {
        let log = Arc::clone(log);
        move |headers: &HeaderMap| {
            let value = headers
                .get(AUTHORIZATION)
                .and_then(|v| v.to_str().ok())
                .map(str::to_string);
            log.lock().unwrap().push((label.to_string(), value));
        }
    };

    let rec_search = record("search", &seen_auth);
    let rec_head = record("head", &seen_auth);
    let rec_xet = record("xet-token", &seen_auth);

    let mock_hf = spawn_routes([
        (
            "/api/models",
            get(move |headers: HeaderMap| {
                rec_search(&headers);
                async { Json(serde_json::json!([])) }
            }),
        ),
        (
            "/test/authrepo/resolve/main/model.gguf",
            head(move |headers: HeaderMap| {
                rec_head(&headers);
                async {
                    (
                        StatusCode::FOUND,
                        [
                            ("location", "https://cdn.example.invalid/model.gguf"),
                            ("x-linked-etag", "\"auth-etag\""),
                            ("x-linked-size", "4096"),
                            ("x-repo-commit", COMMIT_SHA),
                            (
                                "x-xet-hash",
                                "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
                            ),
                        ],
                    )
                }
            }),
        ),
        (
            "/api/models/test/authrepo/xet-read-token/{rev}",
            get(move |headers: HeaderMap| {
                rec_xet(&headers);
                async { StatusCode::SERVICE_UNAVAILABLE }
            }),
        ),
    ])
    .await;

    let cache_dir = tempfile::tempdir().unwrap();
    let hf_home = tempfile::tempdir().unwrap();
    std::fs::write(hf_home.path().join("token"), "  hf_saved_token_123 \n").unwrap();

    let catalog = vec![test_weight(
        "auth-weights",
        "test/authrepo",
        &["model.gguf"],
        4096,
    )];
    let store = Arc::new(
        WeightStore::new(cache_dir.path().to_path_buf(), catalog)
            .with_endpoint(Some(mock_hf))
            .with_hf_home(Some(hf_home.path().to_path_buf())),
    );

    store
        .search_hub("qwen4", HubWeightSort::Downloads, 5)
        .await
        .unwrap();
    store.start_download("auth-weights").unwrap();
    wait_failed(&store, "auth-weights").await;

    let recorded = seen_auth.lock().unwrap().clone();
    assert_eq!(
        recorded,
        vec![
            (
                "search".to_string(),
                Some("Bearer hf_saved_token_123".to_string())
            ),
            (
                "head".to_string(),
                Some("Bearer hf_saved_token_123".to_string())
            ),
            (
                "xet-token".to_string(),
                Some("Bearer hf_saved_token_123".to_string())
            ),
        ]
    );
}

#[tokio::test]
async fn resumable_incomplete_blob_survives_startup_and_failure_but_clears_on_cancel() {
    let cache_dir = tempfile::tempdir().unwrap();
    let blobs_dir = cache_dir
        .path()
        .join("models--test--resumefail")
        .join("blobs");
    std::fs::create_dir_all(&blobs_dir).unwrap();

    // Seed one bare stale `.incomplete` (must be cleaned on startup) and one valid resumable pair.
    let stale_incomplete = blobs_dir.join("stale-etag.incomplete");
    std::fs::write(&stale_incomplete, b"stale").unwrap();

    let resumable_incomplete = blobs_dir.join("xet-part.incomplete");
    let resumable_sidecar = blobs_dir.join("xet-part.incomplete.resume");
    std::fs::write(&resumable_incomplete, vec![0u8; 4096]).unwrap();
    std::fs::write(
        &resumable_sidecar,
        r#"{"file_size":4096,"ranges":[[0,2048]]}"#,
    )
    .unwrap();

    let mock_hf = spawn_routes([
        (
            "/test/resumefail/resolve/main/part.gguf",
            xet_redirect_route(
                "part",
                "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
            ),
        ),
        (
            "/api/models/test/resumefail/xet-read-token/{rev}",
            get(|| async { StatusCode::SERVICE_UNAVAILABLE }),
        ),
    ])
    .await;

    let catalog = vec![test_weight(
        "resume-fail",
        "test/resumefail",
        &["part.gguf"],
        4096,
    )];
    let store = test_store(cache_dir.path(), catalog, mock_hf);

    // Startup removes bare stale `.incomplete` but preserves valid resumable partial state.
    assert!(!stale_incomplete.exists());
    assert!(resumable_incomplete.exists());
    assert!(resumable_sidecar.exists());

    // Transient failure preserves resumable partial state so Retry can continue.
    store.start_download("resume-fail").unwrap();
    wait_failed(&store, "resume-fail").await;
    assert!(resumable_incomplete.exists());
    assert!(resumable_sidecar.exists());

    // Explicit Cancel clears both the `.incomplete` blob and its `.resume` sidecar.
    store.cancel_download("resume-fail").unwrap();
    assert!(!resumable_incomplete.exists());
    assert!(!resumable_sidecar.exists());
}

/// Uploads `payload` into an ephemeral `local://` `hf-xet` CAS directory and returns its Xet hash.
async fn upload_local_xet_cas(cas_dir: &Path, filename: &str, payload: Vec<u8>) -> String {
    let endpoint = format!("local://{}", cas_dir.display());
    let name = filename.to_string();
    tokio::task::spawn_blocking(move || {
        let session = xet::xet_session::XetSessionBuilder::new().build().unwrap();
        let commit = session
            .new_upload_commit()
            .unwrap()
            .with_endpoint(endpoint)
            .build_blocking()
            .unwrap();
        let handle = commit
            .upload_bytes_blocking(payload, xet::xet_session::Sha256Policy::Compute, Some(name))
            .unwrap();
        let meta = handle.finalize_ingestion_blocking().unwrap();
        commit.commit_blocking().unwrap();
        meta.xet_info.hash().to_string()
    })
    .await
    .unwrap()
}

/// Generates a deterministic non-repeating test payload of `len` bytes.
fn synthetic_payload(len: usize, seed: u32) -> Vec<u8> {
    (0u32..(len as u32))
        .map(|i| ((i.wrapping_mul(seed) ^ (i >> 6)) & 0xff) as u8)
        .collect()
}

/// Builds a mock Xet read-token JSON response pointing at `cas_url`.
fn xet_token_json(cas_url: String) -> Json<serde_json::Value> {
    Json(serde_json::json!({
        "accessToken": "local-test-token",
        "casUrl": cas_url,
        "exp": 4_102_444_800u64,
    }))
}

/// Writes an `.incomplete` blob with copied `ranges` from `payload` and its `.incomplete.resume` sidecar.
fn seed_resumable_blob(
    blobs_dir: &Path,
    etag: &str,
    filename: Option<&str>,
    payload: &[u8],
    ranges: &[(usize, usize)],
) -> (std::path::PathBuf, std::path::PathBuf) {
    std::fs::create_dir_all(blobs_dir).unwrap();
    let mut partial = vec![0u8; payload.len()];
    for &(start, end) in ranges {
        partial[start..end].copy_from_slice(&payload[start..end]);
    }
    let incomplete_path = blobs_dir.join(format!("{etag}.incomplete"));
    let sidecar_path = blobs_dir.join(format!("{etag}.incomplete.resume"));
    std::fs::write(&incomplete_path, &partial).unwrap();
    let json = match filename {
        Some(name) => serde_json::json!({
            "filename": name,
            "file_size": payload.len(),
            "ranges": ranges,
        }),
        None => serde_json::json!({
            "file_size": payload.len(),
            "ranges": ranges,
        }),
    };
    std::fs::write(&sidecar_path, json.to_string()).unwrap();
    (incomplete_path, sidecar_path)
}

#[tokio::test]
async fn xet_download_resumes_missing_byte_ranges_from_existing_incomplete_blob() {
    let cas_dir = tempfile::tempdir().unwrap();
    let endpoint = format!("local://{}", cas_dir.path().display());
    let payload = synthetic_payload(128 * 1024, 31);
    let xet_hash = upload_local_xet_cas(cas_dir.path(), "model.gguf", payload.clone()).await;

    // Seed `.incomplete` with two non-contiguous already-downloaded slices and zeroed gaps so
    // resuming must preserve existing slices and write missing gaps at exact file offsets.
    let cache_dir = tempfile::tempdir().unwrap();
    let blobs_dir = cache_dir
        .path()
        .join("models--test--xetresume")
        .join("blobs");
    let (incomplete_path, sidecar_path) = seed_resumable_blob(
        &blobs_dir,
        "xet-resume-etag",
        None,
        &payload,
        &[(0, 32_768), (65_536, 98_304)],
    );

    let mock_hf = spawn_routes([
        (
            "/test/xetresume/resolve/main/model.gguf",
            xet_head_route("model.gguf", "xet-resume-etag", payload.len(), xet_hash),
        ),
        (
            "/api/models/test/xetresume/xet-read-token/{rev}",
            get(move || {
                let cas_url = endpoint.clone();
                async move { xet_token_json(cas_url) }
            }),
        ),
    ])
    .await;

    let catalog = vec![test_weight(
        "xet-resume",
        "test/xetresume",
        &["model.gguf"],
        payload.len() as u64,
    )];
    let store = test_store(cache_dir.path(), catalog, mock_hf);

    store.start_download("xet-resume").unwrap();
    wait_downloaded(&store, "xet-resume", payload.len() as u64).await;

    let resolved = store.resolve_loadable("xet-resume").unwrap();
    assert_eq!(std::fs::read(&resolved.path).unwrap(), payload);
    assert!(!sidecar_path.exists());
    assert!(!incomplete_path.exists());
}

#[tokio::test]
async fn xet_download_automatically_resumes_after_transient_stream_failure() {
    let cas_dir = tempfile::tempdir().unwrap();
    let good_endpoint = format!("local://{}", cas_dir.path().display());
    let payload = synthetic_payload(64 * 1024, 17);
    let xet_hash = upload_local_xet_cas(cas_dir.path(), "retry.gguf", payload.clone()).await;

    // First CAS attempt points at an empty local CAS so Xet stream fails immediately; second
    // attempt points at the populated local CAS so automatic in-job resume completes cleanly.
    let empty_cas_dir = tempfile::tempdir().unwrap();
    let bad_endpoint = format!("local://{}", empty_cas_dir.path().display());
    let attempts = Arc::new(AtomicUsize::new(0));
    let attempts_route = Arc::clone(&attempts);

    let mock_hf = spawn_routes([
        (
            "/test/xetretry/resolve/main/retry.gguf",
            xet_head_route("retry.gguf", "xet-retry-etag", payload.len(), xet_hash),
        ),
        (
            "/api/models/test/xetretry/xet-read-token/{rev}",
            get(move || {
                let attempt = attempts_route.fetch_add(1, Ordering::SeqCst);
                let cas_url = if attempt == 0 {
                    bad_endpoint.clone()
                } else {
                    good_endpoint.clone()
                };
                async move { xet_token_json(cas_url) }
            }),
        ),
    ])
    .await;

    let cache_dir = tempfile::tempdir().unwrap();
    let catalog = vec![test_weight(
        "xet-retry",
        "test/xetretry",
        &["retry.gguf"],
        payload.len() as u64,
    )];
    let store = test_store(cache_dir.path(), catalog, mock_hf);

    store.start_download("xet-retry").unwrap();
    // Allow >2s backoff between attempt 1 failure and automatic resume attempt 2.
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if find_variant(&store.snapshot(""), "xet-retry").is_some_and(|v| {
                v.download
                    == WeightDownloadState::Downloaded {
                        size_bytes: payload.len() as u64,
                    }
            }) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("automatic Xet resume should recover after first transient stream failure");

    assert_eq!(attempts.load(Ordering::SeqCst), 2);
    let resolved = store.resolve_loadable("xet-retry").unwrap();
    assert_eq!(std::fs::read(&resolved.path).unwrap(), payload);
}

#[tokio::test]
async fn pause_download_preserves_resumable_blob_reports_paused_across_restart_and_resumes_to_completion()
 {
    let cas_dir = tempfile::tempdir().unwrap();
    let endpoint = format!("local://{}", cas_dir.path().display());
    let payload = synthetic_payload(128 * 1024, 29);
    let xet_hash = upload_local_xet_cas(cas_dir.path(), "paused.gguf", payload.clone()).await;

    let cache_dir = tempfile::tempdir().unwrap();
    let blobs_dir = cache_dir
        .path()
        .join("models--test--xetpause")
        .join("blobs");

    // Seed a valid resumable partial blob with filename metadata to simulate an app restart
    // after pausing halfway through a download.
    let (incomplete_path, sidecar_path) = seed_resumable_blob(
        &blobs_dir,
        "xet-pause-etag",
        Some("paused.gguf"),
        &payload,
        &[(0, 32_768)],
    );

    let mock_hf = spawn_routes([
        (
            "/test/xetpause/resolve/main/paused.gguf",
            xet_head_route("paused.gguf", "xet-pause-etag", payload.len(), xet_hash),
        ),
        (
            "/api/models/test/xetpause/xet-read-token/{rev}",
            get(move || {
                let cas_url = endpoint.clone();
                async move { xet_token_json(cas_url) }
            }),
        ),
        (
            "/test/xetpause/resolve/main/slow.gguf",
            slow_file_route("slow-pause-etag", 0x5A, 60),
        ),
    ])
    .await;

    let catalog = vec![
        test_weight(
            "xet-paused",
            "test/xetpause",
            &["paused.gguf"],
            payload.len() as u64,
        ),
        test_weight("slow-paused", "test/xetpause", &["slow.gguf"], 51_200),
    ];
    let store = test_store(cache_dir.path(), catalog, mock_hf);

    // Offline startup inspection surfaces Paused with persisted progress and blocks loading.
    let initial = find_variant(&store.snapshot(""), "xet-paused")
        .unwrap()
        .download
        .clone();
    assert_eq!(
        initial,
        WeightDownloadState::Paused {
            downloaded_bytes: 32_768,
            total_bytes: Some(payload.len() as u64),
        }
    );
    assert!(matches!(
        store.resolve_loadable("xet-paused"),
        Err(WeightError::Conflict(_))
    ));

    // Pausing an active sibling job stops it immediately without deleting the resumable pair.
    store.start_download("slow-paused").unwrap();
    tokio::time::sleep(Duration::from_millis(60)).await;
    store.pause_download("slow-paused").unwrap();
    assert!(incomplete_path.exists());
    assert!(sidecar_path.exists());
    assert!(matches!(
        store.pause_download("does-not-exist"),
        Err(WeightError::NotFound(_))
    ));

    // Resuming the paused Xet download completes remaining ranges cleanly.
    store.start_download("xet-paused").unwrap();
    wait_downloaded(&store, "xet-paused", payload.len() as u64).await;
    let resolved = store.resolve_loadable("xet-paused").unwrap();
    assert_eq!(std::fs::read(&resolved.path).unwrap(), payload);
    assert!(!incomplete_path.exists());
    assert!(!sidecar_path.exists());

    // Explicit cancel on a paused blob removes `.incomplete` + `.incomplete.resume` and resets state.
    let (discard_incomplete, discard_sidecar) = seed_resumable_blob(
        &blobs_dir,
        "discard-etag",
        Some("slow.gguf"),
        &vec![0u8; 4096],
        &[(0, 2048)],
    );
    assert_eq!(
        find_variant(&store.snapshot(""), "slow-paused")
            .unwrap()
            .download,
        WeightDownloadState::Paused {
            downloaded_bytes: 2048,
            total_bytes: Some(4096),
        }
    );
    store.cancel_download("slow-paused").unwrap();
    assert!(!discard_incomplete.exists());
    assert!(!discard_sidecar.exists());
    assert_eq!(
        find_variant(&store.snapshot(""), "slow-paused")
            .unwrap()
            .download,
        WeightDownloadState::NotDownloaded
    );
}

#[tokio::test]
async fn custom_single_file_xet_download_survives_restart_and_resumes_without_clobbering_siblings()
{
    let cas_dir = tempfile::tempdir().unwrap();
    let good_endpoint = format!("local://{}", cas_dir.path().display());
    let empty_cas_dir = tempfile::tempdir().unwrap();
    let empty_endpoint = format!("local://{}", empty_cas_dir.path().display());

    let payload = synthetic_payload(128 * 1024, 41);
    let xet_hash = upload_local_xet_cas(
        cas_dir.path(),
        "Muse-Glimmer-1.5-30B-Q8_0.gguf",
        payload.clone(),
    )
    .await;

    let use_good_cas = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let use_good_cas_route = Arc::clone(&use_good_cas);

    let mock_hf = spawn_routes([
        (
            "/unsloth/Muse-Glimmer-1.5-30B-GGUF/resolve/main/Muse-Glimmer-1.5-30B-Q8_0.gguf",
            xet_head_route(
                "Muse-Glimmer-1.5-30B-Q8_0.gguf",
                "muse-q8-etag",
                payload.len(),
                xet_hash,
            ),
        ),
        (
            "/api/models/unsloth/Muse-Glimmer-1.5-30B-GGUF/xet-read-token/{rev}",
            get(move || {
                let cas_url = if use_good_cas_route.load(Ordering::SeqCst) {
                    good_endpoint.clone()
                } else {
                    empty_endpoint.clone()
                };
                async move { xet_token_json(cas_url) }
            }),
        ),
    ])
    .await;

    let cache_dir = tempfile::tempdir().unwrap();
    let store = test_store(cache_dir.path(), vec![], mock_hf.clone());

    // Start a real custom Hugging Face download so `.incomplete` + `.incomplete.resume` are
    // written with full variant metadata even before the first chunk completes, then pause.
    let q8_id = store
        .start_hub_download(&DownloadHubWeightRequest {
            repo: "unsloth/Muse-Glimmer-1.5-30B-GGUF".to_string(),
            display_name: Some("Muse-Glimmer-1.5-30B".to_string()),
            files: vec!["Muse-Glimmer-1.5-30B-Q8_0.gguf".to_string()],
            size_bytes: payload.len() as u64,
            quantization: Some("Q8_0".to_string()),
            license: Some("apache-2.0".to_string()),
            vision_files: None,
            vision_size_bytes: None,
            vision_quantization: None,
        })
        .unwrap();

    let blobs_dir = cache_dir
        .path()
        .join("models--unsloth--Muse-Glimmer-1.5-30B-GGUF")
        .join("blobs");
    let q8_sidecar = blobs_dir.join("muse-q8-etag.incomplete.resume");
    wait_until(
        "initial .incomplete.resume sidecar should be written",
        || q8_sidecar.exists(),
    )
    .await;
    store.pause_download(&q8_id).unwrap();

    // Also seed a second paused variant in the SAME repo and a paused auxiliary sidecar (must be ignored).
    let q4_payload = synthetic_payload(64 * 1024, 19);
    let (q4_incomplete, q4_sidecar) = seed_resumable_blob(
        &blobs_dir,
        "muse-q4-etag",
        Some("Muse-Glimmer-1.5-30B-Q4_K_M.gguf"),
        &q4_payload,
        &[(0, 16_384)],
    );
    seed_resumable_blob(
        &blobs_dir,
        "muse-mmproj-etag",
        Some("mmproj-Muse-Glimmer-1.5-30B-BF16.gguf"),
        &vec![0u8; 4096],
        &[(0, 1024)],
    );

    // Simulate a full app restart by creating a brand new WeightStore on the same cache directory.
    use_good_cas.store(true, Ordering::SeqCst);
    let restarted = test_store(cache_dir.path(), vec![], mock_hf);
    let snap = restarted.snapshot("");

    // Both loadable paused variants reappear (auxiliary mmproj is skipped) with exact ID and metadata.
    assert_eq!(snap.weights.len(), 1);
    assert_eq!(snap.weights[0].variants.len(), 2);
    let q8_row = find_variant(&snap, &q8_id).expect("paused custom Q8_0 should survive restart");
    assert_eq!(q8_row.quantization, "Q8_0");
    assert_eq!(q8_row.size_bytes, payload.len() as u64);
    assert_eq!(
        q8_row.download,
        WeightDownloadState::Paused {
            downloaded_bytes: 0,
            total_bytes: Some(payload.len() as u64),
        }
    );

    let q4_row = snap.weights[0]
        .variants
        .iter()
        .find(|v| v.quantization == "Q4_K_M")
        .expect("paused legacy-sidecar Q4_K_M should survive restart");
    let q4_id = q4_row.id.clone();
    assert_eq!(
        q4_row.download,
        WeightDownloadState::Paused {
            downloaded_bytes: 16_384,
            total_bytes: Some(q4_payload.len() as u64),
        }
    );

    // Cancelling Q4_K_M removes only Q4_K_M's blobs without touching sibling paused Q8_0.
    restarted.cancel_download(&q4_id).unwrap();
    assert!(!q4_incomplete.exists());
    assert!(!q4_sidecar.exists());
    assert!(q8_sidecar.exists());
    let after_cancel = restarted.snapshot("");
    assert!(find_variant(&after_cancel, &q4_id).is_none());
    assert!(find_variant(&after_cancel, &q8_id).is_some());

    // Resuming Q8_0 after restart completes cleanly and resolves to the exact payload.
    restarted.start_download(&q8_id).unwrap();
    wait_downloaded(&restarted, &q8_id, payload.len() as u64).await;
    let resolved = restarted.resolve_loadable(&q8_id).unwrap();
    assert_eq!(std::fs::read(&resolved.path).unwrap(), payload);
    assert!(!q8_sidecar.exists());
}

#[tokio::test]
async fn custom_multi_shard_xet_download_survives_restart_and_resumes_remaining_shards() {
    let cas_dir = tempfile::tempdir().unwrap();
    let endpoint = format!("local://{}", cas_dir.path().display());

    let shard1_name = "Split-Demo-Q4_K-00001-of-00002.gguf";
    let shard2_name = "Split-Demo-Q4_K-00002-of-00002.gguf";
    let shard1 = synthetic_payload(96 * 1024, 53);
    let shard2 = synthetic_payload(64 * 1024, 71);
    let total_size = (shard1.len() + shard2.len()) as u64;

    let hash1 = upload_local_xet_cas(cas_dir.path(), shard1_name, shard1.clone()).await;
    let hash2 = upload_local_xet_cas(cas_dir.path(), shard2_name, shard2.clone()).await;

    let mock_hf = spawn_routes([
        (
            "/custom/Split-Demo-GGUF/resolve/main/Split-Demo-Q4_K-00001-of-00002.gguf",
            xet_head_route(shard1_name, "split-etag-1", shard1.len(), hash1),
        ),
        (
            "/custom/Split-Demo-GGUF/resolve/main/Split-Demo-Q4_K-00002-of-00002.gguf",
            xet_head_route(shard2_name, "split-etag-2", shard2.len(), hash2),
        ),
        (
            "/api/models/custom/Split-Demo-GGUF/xet-read-token/{rev}",
            get(move || {
                let cas_url = endpoint.clone();
                async move { xet_token_json(cas_url) }
            }),
        ),
    ])
    .await;

    let cache_dir = tempfile::tempdir().unwrap();
    let blobs_dir = cache_dir
        .path()
        .join("models--custom--Split-Demo-GGUF")
        .join("blobs");
    std::fs::create_dir_all(&blobs_dir).unwrap();

    // Case 1: Shard 1 paused halfway with persisted variant metadata (shard 2 not started yet).
    let mut partial1 = vec![0u8; shard1.len()];
    partial1[..32_768].copy_from_slice(&shard1[..32_768]);
    let inc1 = blobs_dir.join("split-etag-1.incomplete");
    let side1 = blobs_dir.join("split-etag-1.incomplete.resume");
    std::fs::write(&inc1, &partial1).unwrap();
    std::fs::write(
        &side1,
        serde_json::json!({
            "filename": shard1_name,
            "file_size": shard1.len(),
            "ranges": [[0, 32_768]],
            "files": [shard1_name, shard2_name],
            "display_name": "Split Demo",
            "quantization": "Q4_K",
            "total_size_bytes": total_size,
            "license": "mit"
        })
        .to_string(),
    )
    .unwrap();

    let restarted1 = test_store(cache_dir.path(), vec![], mock_hf.clone());
    let snap1 = restarted1.snapshot("");
    assert_eq!(snap1.weights.len(), 1);
    assert_eq!(snap1.weights[0].name, "Split Demo");
    assert_eq!(snap1.weights[0].license, "mit");
    assert_eq!(snap1.weights[0].variants.len(), 1);
    let variant1 = &snap1.weights[0].variants[0];
    let split_id = variant1.id.clone();
    assert_eq!(variant1.files, vec![shard1_name, shard2_name]);
    assert_eq!(variant1.size_bytes, total_size);
    assert_eq!(
        variant1.download,
        WeightDownloadState::Paused {
            downloaded_bytes: 32_768,
            total_bytes: Some(total_size),
        }
    );

    // Case 2: Shard 1 already cached in snapshots and shard 2 paused with legacy sidecar (no `files` field).
    std::fs::remove_file(&inc1).unwrap();
    std::fs::remove_file(&side1).unwrap();
    seed_hf_cached_file(
        cache_dir.path(),
        "custom/Split-Demo-GGUF",
        shard1_name,
        "split-etag-1",
        &shard1,
    );
    let (inc2, side2) = seed_resumable_blob(
        &blobs_dir,
        "split-etag-2",
        Some(shard2_name),
        &shard2,
        &[(0, 16_384)],
    );

    let restarted2 = test_store(cache_dir.path(), vec![], mock_hf);
    let snap2 = restarted2.snapshot("");
    let variant2 = find_variant(&snap2, &split_id)
        .expect("split shard with legacy sidecar should reconstruct identical deterministic ID");
    assert_eq!(variant2.files, vec![shard1_name, shard2_name]);
    assert_eq!(
        variant2.download,
        WeightDownloadState::Paused {
            downloaded_bytes: shard1.len() as u64 + 16_384,
            total_bytes: Some(total_size),
        }
    );

    // Resuming downloads only missing bytes of shard 2 and finalizes the full split checkpoint.
    restarted2.start_download(&split_id).unwrap();
    wait_downloaded(&restarted2, &split_id, total_size).await;
    assert!(!inc2.exists());
    assert!(!side2.exists());

    let resolved = restarted2.resolve_loadable(&split_id).unwrap();
    assert_eq!(std::fs::read(&resolved.path).unwrap(), shard1);
    let shard2_path = resolved.path.with_file_name(shard2_name);
    assert_eq!(std::fs::read(&shard2_path).unwrap(), shard2);
}

#[tokio::test]
async fn download_queue_runs_fifo_promotes_on_pause_cancel_and_failure() {
    let payload_d = vec![b'D'; 4096];
    let mock_hf = spawn_routes([
        (
            "/queue/a/resolve/main/a.gguf",
            slow_file_route("qa-etag", b'a', 40),
        ),
        ("/queue/b/resolve/main/b.gguf", bad_gateway_route()),
        (
            "/queue/c/resolve/main/c.gguf",
            static_file_route("qc-etag", vec![b'C'; 2048]),
        ),
        (
            "/queue/d/resolve/main/d.gguf",
            static_file_route("qd-etag", payload_d.clone()),
        ),
    ])
    .await;

    let cache_dir = tempfile::tempdir().unwrap();
    let catalog = vec![
        test_weight("q-a", "queue/a", &["a.gguf"], 51_200),
        test_weight("q-b", "queue/b", &["b.gguf"], 4096),
        test_weight("q-c", "queue/c", &["c.gguf"], 2048),
        test_weight("q-d", "queue/d", &["d.gguf"], payload_d.len() as u64),
    ];
    let store = test_store(cache_dir.path(), catalog, mock_hf);

    // Start slow A, then queue B, C, and D in strict FIFO order (duplicates are ignored).
    store.start_download("q-a").unwrap();
    store.start_download("q-b").unwrap();
    store.start_download("q-b").unwrap();
    store.start_download("q-c").unwrap();
    store.start_download("q-d").unwrap();

    let snap = store.snapshot("");
    assert!(matches!(
        find_variant(&snap, "q-a").unwrap().download,
        WeightDownloadState::Downloading { .. }
    ));
    assert_eq!(
        find_variant(&snap, "q-b").unwrap().download,
        WeightDownloadState::Queued {
            position: 1,
            downloaded_bytes: 0,
            total_bytes: Some(4096),
        }
    );
    assert_eq!(
        find_variant(&snap, "q-c").unwrap().download,
        WeightDownloadState::Queued {
            position: 2,
            downloaded_bytes: 0,
            total_bytes: Some(2048),
        }
    );
    assert_eq!(
        find_variant(&snap, "q-d").unwrap().download,
        WeightDownloadState::Queued {
            position: 3,
            downloaded_bytes: 0,
            total_bytes: Some(payload_d.len() as u64),
        }
    );
    assert!(matches!(
        store.resolve_loadable("q-b"),
        Err(WeightError::Conflict(_))
    ));
    assert!(matches!(
        store.delete("q-b", ""),
        Err(WeightError::Conflict(_))
    ));

    // Cancelling queued C shifts D up to position 2 without interrupting active A.
    store.cancel_download("q-c").unwrap();
    let after_cancel_c = store.snapshot("");
    assert_eq!(
        find_variant(&after_cancel_c, "q-c").unwrap().download,
        WeightDownloadState::NotDownloaded
    );
    assert_eq!(
        find_variant(&after_cancel_c, "q-d").unwrap().download,
        WeightDownloadState::Queued {
            position: 2,
            downloaded_bytes: 0,
            total_bytes: Some(payload_d.len() as u64),
        }
    );

    // Pausing active A promotes B (which fails on 502), and B's failure promotes D to completion.
    store.pause_download("q-a").unwrap();
    wait_failed(&store, "q-b").await;
    wait_downloaded(&store, "q-d", payload_d.len() as u64).await;
    let resolved_d = store.resolve_loadable("q-d").unwrap();
    assert_eq!(std::fs::read(&resolved_d.path).unwrap(), payload_d);
}

#[tokio::test]
async fn download_queue_persists_and_auto_resumes_after_restart_without_unpausing_manual_pauses() {
    let cas_dir = tempfile::tempdir().unwrap();
    let good_endpoint = format!("local://{}", cas_dir.path().display());
    let empty_cas_dir = tempfile::tempdir().unwrap();
    let empty_endpoint = format!("local://{}", empty_cas_dir.path().display());

    let payload_a = synthetic_payload(96 * 1024, 13);
    let payload_b = synthetic_payload(64 * 1024, 23);
    let payload_c = synthetic_payload(48 * 1024, 37);
    let hash_a = upload_local_xet_cas(cas_dir.path(), "Auto-A-Q8_0.gguf", payload_a.clone()).await;
    let hash_b =
        upload_local_xet_cas(cas_dir.path(), "Auto-B-Q4_K_M.gguf", payload_b.clone()).await;
    let hash_c =
        upload_local_xet_cas(cas_dir.path(), "Manual-C-Q4_K_M.gguf", payload_c.clone()).await;

    let use_good = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let use_good_a = Arc::clone(&use_good);
    let use_good_b = Arc::clone(&use_good);
    let use_good_c = Arc::clone(&use_good);
    let good_a = good_endpoint.clone();
    let good_b = good_endpoint.clone();
    let good_c = good_endpoint;
    let empty_a = empty_endpoint.clone();
    let empty_b = empty_endpoint.clone();
    let empty_c = empty_endpoint;

    let mock_hf = spawn_routes([
        (
            "/custom/Auto-A-GGUF/resolve/main/Auto-A-Q8_0.gguf",
            xet_head_route("Auto-A-Q8_0.gguf", "auto-a-etag", payload_a.len(), hash_a),
        ),
        (
            "/api/models/custom/Auto-A-GGUF/xet-read-token/{rev}",
            get(move || {
                let cas = if use_good_a.load(Ordering::SeqCst) {
                    good_a.clone()
                } else {
                    empty_a.clone()
                };
                async move { xet_token_json(cas) }
            }),
        ),
        (
            "/custom/Auto-B-GGUF/resolve/main/Auto-B-Q4_K_M.gguf",
            xet_head_route("Auto-B-Q4_K_M.gguf", "auto-b-etag", payload_b.len(), hash_b),
        ),
        (
            "/api/models/custom/Auto-B-GGUF/xet-read-token/{rev}",
            get(move || {
                let cas = if use_good_b.load(Ordering::SeqCst) {
                    good_b.clone()
                } else {
                    empty_b.clone()
                };
                async move { xet_token_json(cas) }
            }),
        ),
        (
            "/custom/Manual-C-GGUF/resolve/main/Manual-C-Q4_K_M.gguf",
            xet_head_route(
                "Manual-C-Q4_K_M.gguf",
                "manual-c-etag",
                payload_c.len(),
                hash_c,
            ),
        ),
        (
            "/api/models/custom/Manual-C-GGUF/xet-read-token/{rev}",
            get(move || {
                let cas = if use_good_c.load(Ordering::SeqCst) {
                    good_c.clone()
                } else {
                    empty_c.clone()
                };
                async move { xet_token_json(cas) }
            }),
        ),
    ])
    .await;

    let cache_dir = tempfile::tempdir().unwrap();
    let store = test_store(cache_dir.path(), vec![], mock_hf.clone());

    // Start C and explicitly Pause it: manual pauses must NOT auto-resume on restart.
    let id_c = store
        .start_hub_download(&DownloadHubWeightRequest {
            repo: "custom/Manual-C-GGUF".to_string(),
            display_name: Some("Manual C".to_string()),
            files: vec!["Manual-C-Q4_K_M.gguf".to_string()],
            size_bytes: payload_c.len() as u64,
            quantization: Some("Q4_K_M".to_string()),
            license: None,
            vision_files: None,
            vision_size_bytes: None,
            vision_quantization: None,
        })
        .unwrap();
    let c_sidecar = blob_path(
        cache_dir.path(),
        "custom/Manual-C-GGUF",
        "manual-c-etag.incomplete.resume",
    );
    wait_until("manual C sidecar should exist before pause", || {
        c_sidecar.exists()
    })
    .await;
    store.pause_download(&id_c).unwrap();

    // Start A (active) and enqueue B behind A, then simulate an abrupt app restart without pausing A.
    let id_a = store
        .start_hub_download(&DownloadHubWeightRequest {
            repo: "custom/Auto-A-GGUF".to_string(),
            display_name: Some("Auto A".to_string()),
            files: vec!["Auto-A-Q8_0.gguf".to_string()],
            size_bytes: payload_a.len() as u64,
            quantization: Some("Q8_0".to_string()),
            license: Some("apache-2.0".to_string()),
            vision_files: None,
            vision_size_bytes: None,
            vision_quantization: None,
        })
        .unwrap();
    let id_b = store
        .start_hub_download(&DownloadHubWeightRequest {
            repo: "custom/Auto-B-GGUF".to_string(),
            display_name: Some("Auto B".to_string()),
            files: vec!["Auto-B-Q4_K_M.gguf".to_string()],
            size_bytes: payload_b.len() as u64,
            quantization: Some("Q4_K_M".to_string()),
            license: Some("mit".to_string()),
            vision_files: None,
            vision_size_bytes: None,
            vision_quantization: None,
        })
        .unwrap();
    let a_sidecar = blob_path(
        cache_dir.path(),
        "custom/Auto-A-GGUF",
        "auto-a-etag.incomplete.resume",
    );
    wait_until("active A sidecar should exist before restart", || {
        a_sidecar.exists()
    })
    .await;

    // Simulate restart on the same cache dir with healthy CAS.
    use_good.store(true, Ordering::SeqCst);
    let restarted = test_store(cache_dir.path(), vec![], mock_hf);

    // Before startup auto-resume runs, A and B are restored in FIFO order while C remains Paused.
    let before_resume = restarted.snapshot("");
    assert_eq!(
        find_variant(&before_resume, &id_a).unwrap().download,
        WeightDownloadState::Queued {
            position: 1,
            downloaded_bytes: 0,
            total_bytes: Some(payload_a.len() as u64),
        }
    );
    assert_eq!(
        find_variant(&before_resume, &id_b).unwrap().download,
        WeightDownloadState::Queued {
            position: 2,
            downloaded_bytes: 0,
            total_bytes: Some(payload_b.len() as u64),
        }
    );
    assert_eq!(
        find_variant(&before_resume, &id_c).unwrap().download,
        WeightDownloadState::Paused {
            downloaded_bytes: 0,
            total_bytes: Some(payload_c.len() as u64),
        }
    );

    // Triggering startup auto-resume completes A then B in order while keeping manual C paused.
    restarted.resume_queued_downloads();
    wait_downloaded(&restarted, &id_a, payload_a.len() as u64).await;
    wait_downloaded(&restarted, &id_b, payload_b.len() as u64).await;

    assert_eq!(
        std::fs::read(restarted.resolve_loadable(&id_a).unwrap().path).unwrap(),
        payload_a
    );
    assert_eq!(
        std::fs::read(restarted.resolve_loadable(&id_b).unwrap().path).unwrap(),
        payload_b
    );
    assert_eq!(
        find_variant(&restarted.snapshot(""), &id_c)
            .unwrap()
            .download,
        WeightDownloadState::Paused {
            downloaded_bytes: 0,
            total_bytes: Some(payload_c.len() as u64),
        }
    );
    assert!(
        !cache_dir
            .path()
            .join(".localchat-download-queue.json")
            .exists()
    );
}

#[test]
fn memory_fit_evaluates_unified_discrete_gpu_system_ram_inferred_params_and_none() {
    const GIB: u64 = 1024 * 1024 * 1024;
    const MIB: u64 = 1024 * 1024;

    let cache_dir = tempfile::tempdir().unwrap();
    let catalog = vec![
        CatalogWeight {
            id: "demo-30b".to_string(),
            name: "Demo 30B".to_string(),
            format: WeightsFormat::Gguf,
            parameters: "30.0B".to_string(),
            license: "Apache 2.0".to_string(),
            variants: vec![
                CatalogVariant {
                    id: "demo-30b-q4".to_string(),
                    quantization: "Q4_K_M".to_string(),
                    repo: "demo/Demo-30B-GGUF".to_string(),
                    files: vec!["Demo-30B-Q4_K_M.gguf".to_string()],
                    size_bytes: (18.6 * GIB as f64) as u64,
                },
                CatalogVariant {
                    id: "demo-30b-q5".to_string(),
                    quantization: "Q5_K_M".to_string(),
                    repo: "demo/Demo-30B-GGUF".to_string(),
                    files: vec!["Demo-30B-Q5_K_M.gguf".to_string()],
                    size_bytes: (21.5 * GIB as f64) as u64,
                },
                CatalogVariant {
                    id: "demo-30b-q6".to_string(),
                    quantization: "Q6_K".to_string(),
                    repo: "demo/Demo-30B-GGUF".to_string(),
                    files: vec!["Demo-30B-Q6_K.gguf".to_string()],
                    size_bytes: (24.6 * GIB as f64) as u64,
                },
                CatalogVariant {
                    id: "demo-zero".to_string(),
                    quantization: "Q4_K_M".to_string(),
                    repo: "demo/Demo-30B-GGUF".to_string(),
                    files: vec!["Demo-30B-Zero.gguf".to_string()],
                    size_bytes: 0,
                },
            ],
        },
        CatalogWeight {
            id: "demo-moe".to_string(),
            name: "Demo MoE".to_string(),
            format: WeightsFormat::Gguf,
            parameters: "35B-A3B".to_string(),
            license: "Apache 2.0".to_string(),
            variants: vec![CatalogVariant {
                id: "demo-moe-q4".to_string(),
                quantization: "Q4_K".to_string(),
                repo: "demo/Demo-MoE-GGUF".to_string(),
                files: vec!["Demo-MoE-Q4_K.gguf".to_string()],
                size_bytes: 20 * GIB,
            }],
        },
        CatalogWeight {
            id: "demo-small".to_string(),
            name: "Demo Small".to_string(),
            format: WeightsFormat::Gguf,
            parameters: "800M".to_string(),
            license: "Apache 2.0".to_string(),
            variants: vec![CatalogVariant {
                id: "demo-small-q4".to_string(),
                quantization: "Q4_K_M".to_string(),
                repo: "demo/Demo-Small-GGUF".to_string(),
                files: vec!["Demo-Small-Q4_K_M.gguf".to_string()],
                size_bytes: 500 * MIB,
            }],
        },
        CatalogWeight {
            id: "demo-inferred".to_string(),
            name: "Demo Inferred".to_string(),
            format: WeightsFormat::Gguf,
            parameters: String::new(),
            license: "Apache 2.0".to_string(),
            variants: vec![
                CatalogVariant {
                    id: "demo-inf-q4".to_string(),
                    quantization: "Q4_K_M".to_string(),
                    repo: "demo/Demo-Inferred-GGUF".to_string(),
                    files: vec!["Demo-Inferred-Q4_K_M.gguf".to_string()],
                    size_bytes: 8 * GIB,
                },
                CatalogVariant {
                    id: "demo-inf-bf16".to_string(),
                    quantization: "BF16".to_string(),
                    repo: "demo/Demo-Inferred-GGUF".to_string(),
                    files: vec!["Demo-Inferred-BF16.gguf".to_string()],
                    size_bytes: 8 * GIB,
                },
            ],
        },
    ];

    // 1. Unified 36 GiB (27 GiB usable): Q4 Fits, Q5 Tight, Q6_K (24.6 GiB < 27 GiB raw) TooLarge once KV is added.
    let unified_36 = HostMemory {
        kind: MemoryKind::Unified,
        total_ram_bytes: 36 * GIB,
        gpu_memory_bytes: Some(27 * GIB),
        usable_bytes: 27 * GIB,
    };
    let store_36 = WeightStore::new(cache_dir.path().to_path_buf(), catalog.clone())
        .with_host_memory(Some(unified_36));
    let snap_36 = store_36.snapshot("");
    assert_eq!(snap_36.host_memory, Some(unified_36));

    let q4_fit = find_variant(&snap_36, "demo-30b-q4").unwrap().fit.unwrap();
    assert_eq!(q4_fit.level, MemoryFitLevel::Fits);
    assert_eq!(q4_fit.weights_bytes, (18.6 * GIB as f64) as u64);
    assert_eq!(
        q4_fit.estimated_bytes,
        q4_fit.weights_bytes + q4_fit.kv_overhead_bytes
    );
    assert_eq!(q4_fit.budget_bytes, 27 * GIB);

    let q5_fit = find_variant(&snap_36, "demo-30b-q5").unwrap().fit.unwrap();
    assert_eq!(q5_fit.level, MemoryFitLevel::Tight);
    assert!(q5_fit.estimated_bytes <= 27 * GIB);

    let q6_fit = find_variant(&snap_36, "demo-30b-q6").unwrap().fit.unwrap();
    assert_eq!(q6_fit.level, MemoryFitLevel::TooLarge);
    assert!(q6_fit.weights_bytes < q6_fit.budget_bytes);
    assert!(q6_fit.estimated_bytes > q6_fit.budget_bytes);

    assert_eq!(find_variant(&snap_36, "demo-zero").unwrap().fit, None);

    // MoE "35B-A3B" parses 35B total params and "800M" parses 0.8B.
    let moe_fit = find_variant(&snap_36, "demo-moe-q4").unwrap().fit.unwrap();
    let small_fit = find_variant(&snap_36, "demo-small-q4")
        .unwrap()
        .fit
        .unwrap();
    assert!(moe_fit.kv_overhead_bytes > small_fit.kv_overhead_bytes);
    assert_eq!(small_fit.level, MemoryFitLevel::Fits);

    // Without parameters, 8 GiB Q4_K_M implies more parameters (higher KV cache) than 8 GiB BF16.
    let inf_q4 = find_variant(&snap_36, "demo-inf-q4").unwrap().fit.unwrap();
    let inf_bf16 = find_variant(&snap_36, "demo-inf-bf16")
        .unwrap()
        .fit
        .unwrap();
    assert!(inf_q4.kv_overhead_bytes > inf_bf16.kv_overhead_bytes);

    // 2. Unified 16 GiB (12 GiB usable) and 128 GiB (96 GiB usable) boundaries.
    let store_16 = WeightStore::new(cache_dir.path().to_path_buf(), catalog.clone())
        .with_host_memory(Some(HostMemory {
            kind: MemoryKind::Unified,
            total_ram_bytes: 16 * GIB,
            gpu_memory_bytes: Some(12 * GIB),
            usable_bytes: 12 * GIB,
        }));
    let snap_16 = store_16.snapshot("");
    assert_eq!(
        find_variant(&snap_16, "demo-30b-q4")
            .unwrap()
            .fit
            .unwrap()
            .level,
        MemoryFitLevel::TooLarge
    );
    assert_eq!(
        find_variant(&snap_16, "demo-small-q4")
            .unwrap()
            .fit
            .unwrap()
            .level,
        MemoryFitLevel::Fits
    );

    let store_128 = WeightStore::new(cache_dir.path().to_path_buf(), catalog.clone())
        .with_host_memory(Some(HostMemory {
            kind: MemoryKind::Unified,
            total_ram_bytes: 128 * GIB,
            gpu_memory_bytes: Some(96 * GIB),
            usable_bytes: 96 * GIB,
        }));
    let snap_128 = store_128.snapshot("");
    assert_eq!(
        find_variant(&snap_128, "demo-30b-q6")
            .unwrap()
            .fit
            .unwrap()
            .level,
        MemoryFitLevel::Fits
    );

    // 3. Discrete GPU (12 GiB VRAM + 64 GiB RAM): small Fits VRAM, 18.6 GiB spills to RAM (Tight);
    //    on 8 GiB VRAM + 16 GiB RAM, 18.6 GiB exceeds both VRAM and RAM (TooLarge).
    let store_dgpu_big_ram = WeightStore::new(cache_dir.path().to_path_buf(), catalog.clone())
        .with_host_memory(Some(HostMemory {
            kind: MemoryKind::DiscreteGpu,
            total_ram_bytes: 64 * GIB,
            gpu_memory_bytes: Some(12 * GIB),
            usable_bytes: 12 * GIB,
        }));
    let snap_dgpu_big = store_dgpu_big_ram.snapshot("");
    assert_eq!(
        find_variant(&snap_dgpu_big, "demo-small-q4")
            .unwrap()
            .fit
            .unwrap()
            .level,
        MemoryFitLevel::Fits
    );
    let spill_fit = find_variant(&snap_dgpu_big, "demo-30b-q4")
        .unwrap()
        .fit
        .unwrap();
    assert_eq!(spill_fit.level, MemoryFitLevel::Tight);
    assert_eq!(spill_fit.budget_bytes, 12 * GIB);

    let store_dgpu_small_ram = WeightStore::new(cache_dir.path().to_path_buf(), catalog.clone())
        .with_host_memory(Some(HostMemory {
            kind: MemoryKind::DiscreteGpu,
            total_ram_bytes: 16 * GIB,
            gpu_memory_bytes: Some(8 * GIB),
            usable_bytes: 8 * GIB,
        }));
    let snap_dgpu_small = store_dgpu_small_ram.snapshot("");
    assert_eq!(
        find_variant(&snap_dgpu_small, "demo-30b-q4")
            .unwrap()
            .fit
            .unwrap()
            .level,
        MemoryFitLevel::TooLarge
    );

    // 4. CPU-only SystemRam (32 GiB RAM -> 25.6 GiB usable): 80% Fits, 100% Tight, >100% TooLarge.
    let usable_32 = (32 * GIB) - (32 * GIB / 5);
    let store_cpu = WeightStore::new(cache_dir.path().to_path_buf(), catalog.clone())
        .with_host_memory(Some(HostMemory {
            kind: MemoryKind::SystemRam,
            total_ram_bytes: 32 * GIB,
            gpu_memory_bytes: None,
            usable_bytes: usable_32,
        }));
    let snap_cpu = store_cpu.snapshot("");
    assert_eq!(
        find_variant(&snap_cpu, "demo-small-q4")
            .unwrap()
            .fit
            .unwrap()
            .level,
        MemoryFitLevel::Fits
    );
    assert_eq!(
        find_variant(&snap_cpu, "demo-30b-q4")
            .unwrap()
            .fit
            .unwrap()
            .level,
        MemoryFitLevel::Tight
    );
    assert_eq!(
        find_variant(&snap_cpu, "demo-30b-q6")
            .unwrap()
            .fit
            .unwrap()
            .level,
        MemoryFitLevel::TooLarge
    );

    // 5. Downloaded local variant uses actual cached file size when computing fit.
    let cached_payload = vec![0xAB; 64 * 1024];
    seed_hf_cached_file(
        cache_dir.path(),
        "demo/Demo-Small-GGUF",
        "Demo-Small-Q4_K_M.gguf",
        "small-etag",
        &cached_payload,
    );
    let snap_cached = store_36.snapshot("");
    let cached_fit = find_variant(&snap_cached, "demo-small-q4")
        .unwrap()
        .fit
        .unwrap();
    assert_eq!(cached_fit.weights_bytes, cached_payload.len() as u64);

    // 6. None host memory omits host_memory and all fit estimates cleanly.
    let store_none =
        WeightStore::new(cache_dir.path().to_path_buf(), catalog.clone()).with_host_memory(None);
    let snap_none = store_none.snapshot("");
    assert_eq!(snap_none.host_memory, None);
    for model in &snap_none.weights {
        for variant in &model.variants {
            assert_eq!(variant.fit, None);
        }
    }

    // 7. Live default host probe returns plausible non-zero memory on the current machine.
    let live_store = WeightStore::new(cache_dir.path().to_path_buf(), catalog);
    let live_host = live_store
        .snapshot("")
        .host_memory
        .expect("live host memory probe should succeed on desktop platforms");
    assert!(live_host.total_ram_bytes > 0);
    assert!(live_host.usable_bytes > 0);
    assert!(live_host.usable_bytes <= live_host.total_ram_bytes);
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    {
        assert_eq!(live_host.kind, MemoryKind::Unified);
        assert_eq!(live_host.gpu_memory_bytes, Some(live_host.usable_bytes));
    }
}

#[tokio::test]
async fn list_hub_variants_populates_fit_from_card_scale_and_omits_when_host_memory_absent() {
    const GIB: u64 = 1024 * 1024 * 1024;
    let q4_size = (18.6 * GIB as f64) as u64;
    let q6_size = (24.6 * GIB as f64) as u64;

    let mock_hf = spawn_routes([
        (
            "/api/models/demo/Scale-30B-GGUF/tree/main",
            get(move || async move {
                Json(serde_json::json!([
                    { "type": "file", "path": "Scale-30B-Q4_K_M.gguf", "size": q4_size },
                    { "type": "file", "path": "Scale-30B-Q6_K.gguf", "size": q6_size }
                ]))
            }),
        ),
        (
            "/api/models/demo/Scale-30B-GGUF",
            get(|| async {
                Json(serde_json::json!({
                    "tags": ["license:apache-2.0"],
                    "gguf": {
                        "architecture": "qwen2",
                        "context_length": 32768,
                        "total": 30_000_000_000_u64
                    }
                }))
            }),
        ),
        (
            "/api/models/demo/ShortCtx-30B-GGUF/tree/main",
            get(move || async move {
                Json(serde_json::json!([
                    { "type": "file", "path": "ShortCtx-30B-Q4_K_M.gguf", "size": q4_size }
                ]))
            }),
        ),
        (
            "/api/models/demo/ShortCtx-30B-GGUF",
            get(|| async {
                Json(serde_json::json!({
                    "tags": ["license:apache-2.0"],
                    "gguf": {
                        "architecture": "qwen2",
                        "context_length": 2048,
                        "total": 30_000_000_000_u64
                    }
                }))
            }),
        ),
    ])
    .await;

    let cache_dir = tempfile::tempdir().unwrap();
    let host = HostMemory {
        kind: MemoryKind::Unified,
        total_ram_bytes: 36 * GIB,
        gpu_memory_bytes: Some(27 * GIB),
        usable_bytes: 27 * GIB,
    };
    let store = WeightStore::new(cache_dir.path().to_path_buf(), vec![])
        .with_endpoint(Some(mock_hf.clone()))
        .with_host_memory(Some(host));

    let long_ctx = store
        .list_hub_variants(&["demo/Scale-30B-GGUF".to_string()], None)
        .await
        .unwrap();
    assert_eq!(long_ctx.variants.len(), 2);
    let q4_fit = long_ctx.variants[0].fit.unwrap();
    let q6_fit = long_ctx.variants[1].fit.unwrap();
    assert_eq!(q4_fit.level, MemoryFitLevel::Fits);
    assert_eq!(q6_fit.level, MemoryFitLevel::TooLarge);
    assert_eq!(
        q4_fit.estimated_bytes,
        q4_fit.weights_bytes + q4_fit.kv_overhead_bytes
    );

    let short_ctx = store
        .list_hub_variants(&["demo/ShortCtx-30B-GGUF".to_string()], None)
        .await
        .unwrap();
    let short_fit = short_ctx.variants[0].fit.unwrap();
    assert!(
        short_fit.kv_overhead_bytes < q4_fit.kv_overhead_bytes,
        "2048 context should require less KV cache than 8192-capped context"
    );

    let store_none = WeightStore::new(cache_dir.path().to_path_buf(), vec![])
        .with_endpoint(Some(mock_hf))
        .with_host_memory(None);
    let no_host = store_none
        .list_hub_variants(&["demo/Scale-30B-GGUF".to_string()], None)
        .await
        .unwrap();
    assert!(no_host.variants.iter().all(|v| v.fit.is_none()));
}

/// Writes a minimal valid GGUF header (`magic`, little-endian `version`) padded to `total_len` bytes.
fn write_fake_gguf(path: &Path, version: u32, total_len: usize) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    let mut bytes = vec![0u8; total_len.max(8)];
    bytes[0..4].copy_from_slice(b"GGUF");
    bytes[4..8].copy_from_slice(&version.to_le_bytes());
    bytes.truncate(total_len);
    std::fs::write(path, bytes).unwrap();
}

#[test]
fn inspect_local_weight_validates_single_split_symlinks_and_rejects_unsafe_inputs() {
    let tmp = tempfile::tempdir().unwrap();
    let cache_dir = tmp.path().join("hf-cache");
    std::fs::create_dir_all(&cache_dir).unwrap();
    let external = tmp.path().join("My Local Models");
    std::fs::create_dir_all(&external).unwrap();

    let store = WeightStore::new(cache_dir.clone(), vec![]);

    // 1. Valid single GGUF v3 file with spaces and outer quotes.
    let single_path = external.join("Qwen3-8B-Q4_K_M.gguf");
    write_fake_gguf(&single_path, 3, 4096);
    let quoted = format!("  '{}'  ", single_path.display());
    let inspected: InspectedLocalWeight = store.inspect_local_weight(&quoted, None).unwrap();
    assert_eq!(inspected.name, "Qwen3 8B");
    assert_eq!(inspected.quantization, "Q4_K_M");
    assert_eq!(inspected.files, vec!["Qwen3-8B-Q4_K_M.gguf"]);
    assert_eq!(inspected.size_bytes, 4096);
    assert_eq!(
        PathBuf::from(&inspected.entry_path),
        std::fs::canonicalize(&external)
            .unwrap()
            .join("Qwen3-8B-Q4_K_M.gguf")
    );

    // 2. Valid GGUF v2 precision-only filename falls back to parent directory name.
    let quant_only_dir = external.join("Qwen3-30B-A3B");
    let quant_only_path = quant_only_dir.join("UD-Q4_K_XL.gguf");
    write_fake_gguf(&quant_only_path, 2, 2048);
    let inspected_v2 = store
        .inspect_local_weight(quant_only_path.to_str().unwrap(), None)
        .unwrap();
    assert_eq!(inspected_v2.name, "Qwen3 30B A3B");
    assert_eq!(inspected_v2.quantization, "UD-Q4_K_XL");
    assert_eq!(inspected_v2.size_bytes, 2048);

    // 3. Split-shard GGUF inspected from shard 2 normalizes entry_path to shard 1 and sums bytes.
    let split_dir = external.join("split");
    let shard1 = split_dir.join("Qwen4-35B-A3B-Q4_K-00001-of-00003.gguf");
    let shard2 = split_dir.join("Qwen4-35B-A3B-Q4_K-00002-of-00003.gguf");
    let shard3 = split_dir.join("Qwen4-35B-A3B-Q4_K-00003-of-00003.gguf");
    write_fake_gguf(&shard1, 3, 1000);
    write_fake_gguf(&shard2, 3, 2000);
    write_fake_gguf(&shard3, 3, 3000);
    let split_info = store
        .inspect_local_weight(shard2.to_str().unwrap(), None)
        .unwrap();
    assert_eq!(split_info.name, "Qwen4 35B A3B");
    assert_eq!(split_info.quantization, "Q4_K");
    assert_eq!(split_info.size_bytes, 6000);
    assert_eq!(
        split_info.files,
        vec![
            "Qwen4-35B-A3B-Q4_K-00001-of-00003.gguf",
            "Qwen4-35B-A3B-Q4_K-00002-of-00003.gguf",
            "Qwen4-35B-A3B-Q4_K-00003-of-00003.gguf",
        ]
    );
    assert_eq!(
        PathBuf::from(&split_info.entry_path),
        std::fs::canonicalize(&split_dir)
            .unwrap()
            .join("Qwen4-35B-A3B-Q4_K-00001-of-00003.gguf")
    );

    // Missing shard in split set rejects with InvalidInput.
    let incomplete_dir = external.join("incomplete-split");
    let inc1 = incomplete_dir.join("Demo-Q4_K-00001-of-00003.gguf");
    let inc2 = incomplete_dir.join("Demo-Q4_K-00002-of-00003.gguf");
    write_fake_gguf(&inc1, 3, 1000);
    write_fake_gguf(&inc2, 3, 1000);
    assert!(matches!(
        store.inspect_local_weight(inc1.to_str().unwrap(), None),
        Err(WeightError::InvalidInput(_))
    ));

    // Corrupted sibling shard in split set rejects with InvalidInput.
    let inc3 = incomplete_dir.join("Demo-Q4_K-00003-of-00003.gguf");
    std::fs::write(&inc3, vec![b'X'; 64]).unwrap();
    assert!(matches!(
        store.inspect_local_weight(inc1.to_str().unwrap(), None),
        Err(WeightError::InvalidInput(_))
    ));

    // Excessive shard count (> 64) rejects with InvalidInput.
    let too_many = external.join("Huge-Q4_K-00001-of-00065.gguf");
    write_fake_gguf(&too_many, 3, 1024);
    assert!(matches!(
        store.inspect_local_weight(too_many.to_str().unwrap(), None),
        Err(WeightError::InvalidInput(_))
    ));

    // 4. Rejects missing file, relative path, ~user, directory, truncated, bad magic, bad version, and auxiliary GGUFs.
    assert!(matches!(
        store.inspect_local_weight(external.join("does-not-exist.gguf").to_str().unwrap(), None),
        Err(WeightError::NotFound(_))
    ));
    assert!(matches!(
        store.inspect_local_weight("~/definitely-missing-lch-47-local-weight.gguf", None),
        Err(WeightError::NotFound(_))
    ));
    assert!(matches!(
        store.inspect_local_weight("~otheruser/model.gguf", None),
        Err(WeightError::InvalidInput(_))
    ));
    assert!(matches!(
        store.inspect_local_weight("relative/model.gguf", None),
        Err(WeightError::InvalidInput(_))
    ));

    let fake_dir = external.join("folder.gguf");
    std::fs::create_dir_all(&fake_dir).unwrap();
    assert!(matches!(
        store.inspect_local_weight(fake_dir.to_str().unwrap(), None),
        Err(WeightError::InvalidInput(_))
    ));

    let tiny = external.join("tiny-Q4_K_M.gguf");
    write_fake_gguf(&tiny, 3, 16);
    assert!(matches!(
        store.inspect_local_weight(tiny.to_str().unwrap(), None),
        Err(WeightError::InvalidInput(_))
    ));

    let bad_magic = external.join("bad-magic-Q4_K_M.gguf");
    std::fs::write(&bad_magic, vec![b'N'; 64]).unwrap();
    assert!(matches!(
        store.inspect_local_weight(bad_magic.to_str().unwrap(), None),
        Err(WeightError::InvalidInput(_))
    ));

    let bad_ver = external.join("v1-Q4_K_M.gguf");
    write_fake_gguf(&bad_ver, 1, 64);
    assert!(matches!(
        store.inspect_local_weight(bad_ver.to_str().unwrap(), None),
        Err(WeightError::InvalidInput(_))
    ));

    for aux_name in [
        "mmproj-Qwen3-F16.gguf",
        "imatrix-Qwen3.gguf",
        "Qwen3-lora-F16.gguf",
        "dflash-Qwen3-draft-Q8_0.gguf",
    ] {
        let aux_path = external.join(aux_name);
        write_fake_gguf(&aux_path, 3, 64);
        assert!(
            matches!(
                store.inspect_local_weight(aux_path.to_str().unwrap(), None),
                Err(WeightError::InvalidInput(_))
            ),
            "expected auxiliary GGUF `{aux_name}` to be rejected"
        );
    }

    // 5. Rejects files inside HF_HUB_CACHE with Conflict.
    let inside_cache = cache_dir.join("models--demo--m/snapshots/rev/Demo-Q4_K_M.gguf");
    write_fake_gguf(&inside_cache, 3, 1024);
    assert!(matches!(
        store.inspect_local_weight(inside_cache.to_str().unwrap(), None),
        Err(WeightError::Conflict(_))
    ));

    // 6. Unix symlink handling: leaf symlink preserves its link name; symlink into cache is rejected; dangling symlink fails.
    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;

        let blob_target = external.join("sha256-raw-blob");
        write_fake_gguf(&blob_target, 3, 2560);
        let leaf_link = external.join("Symlink-Model-Q6_K.gguf");
        symlink(&blob_target, &leaf_link).unwrap();
        let sym_info = store
            .inspect_local_weight(leaf_link.to_str().unwrap(), None)
            .unwrap();
        assert_eq!(sym_info.name, "Symlink Model");
        assert_eq!(sym_info.quantization, "Q6_K");
        assert_eq!(sym_info.size_bytes, 2560);
        assert!(
            sym_info.entry_path.ends_with("Symlink-Model-Q6_K.gguf"),
            "leaf symlink filename must be preserved for llama.cpp"
        );

        let escape_into_cache = external.join("Cache-Escape-Q4_K_M.gguf");
        symlink(&inside_cache, &escape_into_cache).unwrap();
        assert!(matches!(
            store.inspect_local_weight(escape_into_cache.to_str().unwrap(), None),
            Err(WeightError::Conflict(_))
        ));

        let dangling = external.join("Dangling-Q4_K_M.gguf");
        symlink(external.join("missing-target.gguf"), &dangling).unwrap();
        assert!(matches!(
            store.inspect_local_weight(dangling.to_str().unwrap(), None),
            Err(WeightError::InvalidInput(_))
        ));
    }
}

#[tokio::test]
async fn linked_local_weights_snapshot_live_resolve_guard_mutations_and_never_delete_disk_files() {
    const GIB: u64 = 1024 * 1024 * 1024;
    let tmp = tempfile::tempdir().unwrap();
    let cache_dir = tmp.path().join("hf-cache");
    let external = tmp.path().join("external");
    let shard1 = external.join("Local-Mix-Q4_K-00001-of-00002.gguf");
    let shard2 = external.join("Local-Mix-Q4_K-00002-of-00002.gguf");
    write_fake_gguf(&shard1, 3, 1200);
    write_fake_gguf(&shard2, 3, 1800);

    let store = Arc::new(
        WeightStore::new(cache_dir, vec![]).with_host_memory(Some(HostMemory {
            kind: MemoryKind::Unified,
            total_ram_bytes: 36 * GIB,
            gpu_memory_bytes: Some(27 * GIB),
            usable_bytes: 27 * GIB,
        })),
    );

    let inspected = store
        .inspect_local_weight(shard1.to_str().unwrap(), None)
        .unwrap();
    let linked = LinkedLocalWeight {
        id: "local--test-1".to_string(),
        name: inspected.name,
        quantization: inspected.quantization,
        entry_path: inspected.entry_path.clone(),
        files: inspected.files,
        size_bytes: inspected.size_bytes,
        active_label: "Local Mix · Q4_K · Local".to_string(),
        created_at: 100,
        mmproj_path: None,
        mmproj_size_bytes: None,
    };
    store.load_linked_weights(vec![linked.clone()]);
    assert_eq!(store.linked_local(&linked.id), Some(linked.clone()));

    // Snapshot reports Local source, live summed size, memory fit, and active matching.
    let snap = store.snapshot(&linked.active_label);
    let variant = find_variant(&snap, &linked.id).expect("linked variant present");
    assert_eq!(variant.source, WeightSource::Local);
    assert_eq!(
        variant.local_path.as_deref(),
        Some(linked.entry_path.as_str())
    );
    assert_eq!(variant.repo, "");
    assert_eq!(variant.files.len(), 2);
    assert!(variant.active);
    assert_eq!(
        variant.download,
        WeightDownloadState::Downloaded { size_bytes: 3000 }
    );
    assert_eq!(variant.fit.map(|fit| fit.level), Some(MemoryFitLevel::Fits));

    // Resolving loadable path returns shard 1 entry_path and active_label.
    let resolved = store.resolve_loadable(&linked.id).unwrap();
    assert_eq!(resolved.name, linked.active_label);
    assert_eq!(resolved.format, WeightsFormat::Gguf);
    assert_eq!(resolved.path, PathBuf::from(&linked.entry_path));

    // Download, pause, cancel, and cache delete are all rejected on linked local IDs.
    assert!(matches!(
        store.start_download(&linked.id),
        Err(WeightError::Conflict(_))
    ));
    assert!(matches!(
        store.pause_download(&linked.id),
        Err(WeightError::Conflict(_))
    ));
    assert!(matches!(
        store.cancel_download(&linked.id),
        Err(WeightError::Conflict(_))
    ));
    assert!(matches!(
        store.delete(&linked.id, ""),
        Err(WeightError::Conflict(_))
    ));
    assert!(shard1.is_file() && shard2.is_file());

    // Removing one shard makes snapshot report Missing (with fit: None) and resolve_loadable fail.
    std::fs::remove_file(&shard2).unwrap();
    let missing_snap = store.snapshot("");
    let missing_var = find_variant(&missing_snap, &linked.id).expect("missing variant present");
    assert_eq!(missing_var.download, WeightDownloadState::Missing);
    assert_eq!(missing_var.fit, None);
    assert_eq!(missing_var.size_bytes, 3000);
    assert!(matches!(
        store.resolve_loadable(&linked.id),
        Err(WeightError::Conflict(_))
    ));

    // Restoring the shard brings it back to Downloaded immediately.
    write_fake_gguf(&shard2, 3, 2800);
    let restored_snap = store.snapshot("");
    let restored_var = find_variant(&restored_snap, &linked.id).unwrap();
    assert_eq!(
        restored_var.download,
        WeightDownloadState::Downloaded { size_bytes: 4000 }
    );

    // Unlink refuses while active, succeeds once unloaded, and NEVER deletes files on disk.
    assert!(matches!(
        store.unlink_local(&linked.id, &linked.active_label),
        Err(WeightError::Conflict(_))
    ));
    store.unlink_local(&linked.id, "").unwrap();
    assert_eq!(store.linked_local(&linked.id), None);
    assert!(find_variant(&store.snapshot(""), &linked.id).is_none());
    assert!(shard1.is_file(), "unlink must never delete user shard 1");
    assert!(shard2.is_file(), "unlink must never delete user shard 2");
}

#[test]
fn memory_fit_scales_with_configured_context_length_and_kv_cache_quant() {
    const GIB: u64 = 1024 * 1024 * 1024;
    let cache_dir = tempfile::tempdir().unwrap();
    let catalog = vec![CatalogWeight {
        id: "demo-16b".to_string(),
        name: "Demo 16B".to_string(),
        format: WeightsFormat::Gguf,
        parameters: "16.0B".to_string(),
        license: "Apache 2.0".to_string(),
        variants: vec![CatalogVariant {
            id: "demo-16b-q4".to_string(),
            quantization: "Q4_K_M".to_string(),
            repo: "demo/Demo-16B-GGUF".to_string(),
            files: vec!["Demo-16B-Q4_K_M.gguf".to_string()],
            size_bytes: 10 * GIB,
        }],
    }];
    let host = HostMemory {
        kind: MemoryKind::Unified,
        total_ram_bytes: 36 * GIB,
        gpu_memory_bytes: Some(27 * GIB),
        usable_bytes: 27 * GIB,
    };
    let store =
        WeightStore::new(cache_dir.path().to_path_buf(), catalog).with_host_memory(Some(host));

    let base_f16 = find_variant(&store.snapshot(""), "demo-16b-q4")
        .unwrap()
        .fit
        .unwrap();

    store.set_context_config(32_768, protocol::KvCacheQuant::F16);
    let ctx32k_f16 = find_variant(&store.snapshot(""), "demo-16b-q4")
        .unwrap()
        .fit
        .unwrap();
    assert_eq!(ctx32k_f16.weights_bytes, base_f16.weights_bytes);
    assert_eq!(
        ctx32k_f16.estimated_bytes,
        ctx32k_f16.weights_bytes + ctx32k_f16.kv_overhead_bytes
    );
    assert!(
        ctx32k_f16.kv_overhead_bytes > base_f16.kv_overhead_bytes * 2,
        "32K FP16 KV overhead ({}) should grow well above 8K ({})",
        ctx32k_f16.kv_overhead_bytes,
        base_f16.kv_overhead_bytes
    );

    store.set_context_config(32_768, protocol::KvCacheQuant::Q8_0);
    let ctx32k_q8 = find_variant(&store.snapshot(""), "demo-16b-q4")
        .unwrap()
        .fit
        .unwrap();
    assert!(ctx32k_q8.kv_overhead_bytes < ctx32k_f16.kv_overhead_bytes);

    store.set_context_config(32_768, protocol::KvCacheQuant::Q4_0);
    let ctx32k_q4 = find_variant(&store.snapshot(""), "demo-16b-q4")
        .unwrap()
        .fit
        .unwrap();
    assert!(ctx32k_q4.kv_overhead_bytes < ctx32k_q8.kv_overhead_bytes);
}

/// Writes a GGUF v3 file with string and bool metadata KVs to test Vision projector header checks.
fn write_gguf_with_kv(path: &Path, kvs: &[(&str, Result<&str, bool>)], min_len: usize) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    let mut bytes = Vec::new();
    bytes.extend_from_slice(b"GGUF");
    bytes.extend_from_slice(&3u32.to_le_bytes());
    bytes.extend_from_slice(&0u64.to_le_bytes()); // tensor count
    bytes.extend_from_slice(&(kvs.len() as u64).to_le_bytes());
    for (key, val) in kvs {
        bytes.extend_from_slice(&(key.len() as u64).to_le_bytes());
        bytes.extend_from_slice(key.as_bytes());
        match val {
            Ok(s) => {
                bytes.extend_from_slice(&8u32.to_le_bytes()); // GGUF_TYPE_STRING
                bytes.extend_from_slice(&(s.len() as u64).to_le_bytes());
                bytes.extend_from_slice(s.as_bytes());
            }
            Err(flag) => {
                bytes.extend_from_slice(&7u32.to_le_bytes()); // GGUF_TYPE_BOOL
                bytes.push(u8::from(*flag));
            }
        }
    }
    if bytes.len() < min_len {
        bytes.resize(min_len, 0);
    }
    std::fs::write(path, bytes).unwrap();
}

#[tokio::test]
async fn hub_vision_sidecars_queue_pair_prioritize_f16_guard_active_and_cleanup_orphans() {
    const GIB: u64 = 1024 * 1024 * 1024;
    let chat_q4 = b"vl-chat-q4-bytes".to_vec();
    let chat_q8 = b"vl-chat-q8-bytes".to_vec();
    let mmproj_bf16 = b"vl-mmproj-bf16-bytes-padded".to_vec();
    let mmproj_f16 = b"vl-mmproj-f16-bytes".to_vec();

    let mock_hf = spawn_routes([
        (
            "/custom/VL-4B-GGUF/resolve/main/VL-4B-Q4_K_M.gguf",
            static_file_route("vl-q4-etag", chat_q4.clone()),
        ),
        (
            "/custom/VL-4B-GGUF/resolve/main/VL-4B-Q8_0.gguf",
            static_file_route("vl-q8-etag", chat_q8.clone()),
        ),
        (
            "/custom/VL-4B-GGUF/resolve/main/mmproj-BF16.gguf",
            static_file_route("vl-mm-bf16-etag", mmproj_bf16.clone()),
        ),
        (
            "/custom/VL-4B-GGUF/resolve/main/mmproj-F16.gguf",
            static_file_route("vl-mm-f16-etag", mmproj_f16.clone()),
        ),
    ])
    .await;

    let cache_dir = tempfile::tempdir().unwrap();
    let host = HostMemory {
        kind: MemoryKind::Unified,
        total_ram_bytes: 36 * GIB,
        gpu_memory_bytes: Some(27 * GIB),
        usable_bytes: 27 * GIB,
    };
    let store = Arc::new(
        WeightStore::new(cache_dir.path().to_path_buf(), vec![])
            .with_endpoint(Some(mock_hf))
            .with_host_memory(Some(host)),
    );

    // 1. Downloading chat weight with optional vision_files queues Vision BF16 directly behind it.
    let q4_id = store
        .start_hub_download(&DownloadHubWeightRequest {
            repo: "custom/VL-4B-GGUF".to_string(),
            display_name: Some("VL 4B".to_string()),
            files: vec!["VL-4B-Q4_K_M.gguf".to_string()],
            size_bytes: chat_q4.len() as u64,
            quantization: Some("Q4_K_M".to_string()),
            license: Some("apache-2.0".to_string()),
            vision_files: Some(vec!["mmproj-BF16.gguf".to_string()]),
            vision_size_bytes: Some(mmproj_bf16.len() as u64),
            vision_quantization: Some("BF16".to_string()),
        })
        .unwrap();

    wait_downloaded(&store, &q4_id, chat_q4.len() as u64).await;
    wait_until("Vision BF16 sidecar should finish downloading", || {
        let snap = store.snapshot("");
        snap.vision_sidecars.iter().any(|v| {
            v.quantization == "BF16" && matches!(v.download, WeightDownloadState::Downloaded { .. })
        })
    })
    .await;

    let snap_bf16 = store.snapshot("");
    // Vision sidecar stays isolated in vision_sidecars and never adds a separate chat weight row.
    assert_eq!(snap_bf16.weights.len(), 1);
    assert_eq!(snap_bf16.weights[0].variants.len(), 1);
    let q4_var = find_variant(&snap_bf16, &q4_id).unwrap();
    assert!(q4_var.supports_vision);
    assert_eq!(q4_var.vision_quantization.as_deref(), Some("BF16"));
    assert_eq!(q4_var.vision_size_bytes, Some(mmproj_bf16.len() as u64));
    let fit = q4_var.fit.unwrap();
    assert_eq!(fit.vision_bytes, mmproj_bf16.len() as u64);
    assert_eq!(
        fit.estimated_bytes,
        fit.weights_bytes + fit.vision_bytes + fit.kv_overhead_bytes
    );

    let bf16_id = snap_bf16.vision_sidecars[0].id.clone();
    assert!(bf16_id.starts_with("hf-mmproj--"));
    // Vision sidecars cannot be loaded alone.
    assert!(matches!(
        store.resolve_loadable(&bf16_id),
        Err(WeightError::Conflict(_))
    ));

    // 2. Standalone Vision F16 download takes pairing priority over BF16 (`F16 > BF16 > Q8_0 > F32`).
    let f16_id = store
        .start_hub_vision_download(&DownloadHubVisionRequest {
            repo: "custom/VL-4B-GGUF".to_string(),
            display_name: Some("VL 4B".to_string()),
            files: vec!["mmproj-F16.gguf".to_string()],
            size_bytes: mmproj_f16.len() as u64,
            quantization: Some("F16".to_string()),
        })
        .unwrap();
    wait_until("Vision F16 sidecar should finish downloading", || {
        let snap = store.snapshot("");
        snap.vision_sidecars
            .iter()
            .any(|v| v.id == f16_id && matches!(v.download, WeightDownloadState::Downloaded { .. }))
    })
    .await;

    let resolved = store.resolve_loadable(&q4_id).unwrap();
    assert!(
        resolved
            .mmproj_path
            .as_ref()
            .is_some_and(|p| p.ends_with("mmproj-F16.gguf")),
        "expected F16 mmproj to win over BF16, got {:?}",
        resolved.mmproj_path
    );

    // 3. Deleting a Vision sidecar is blocked while any paired chat weight from that repo is active.
    let active_snap = store.snapshot(&resolved.name);
    assert!(
        active_snap
            .vision_sidecars
            .iter()
            .all(|sidecar| sidecar.in_use)
    );
    assert!(matches!(
        store.delete(&f16_id, &resolved.name),
        Err(WeightError::Conflict(_))
    ));

    // 4. Download sibling Q8_0 quant: deleting Q4_K_M preserves Vision sidecars while Q8_0 remains,
    //    then deleting the last chat weight (Q8_0) auto-cleans orphaned repo Vision sidecars.
    let q8_id = store
        .start_hub_download(&DownloadHubWeightRequest {
            repo: "custom/VL-4B-GGUF".to_string(),
            display_name: Some("VL 4B".to_string()),
            files: vec!["VL-4B-Q8_0.gguf".to_string()],
            size_bytes: chat_q8.len() as u64,
            quantization: Some("Q8_0".to_string()),
            license: None,
            vision_files: None,
            vision_size_bytes: None,
            vision_quantization: None,
        })
        .unwrap();
    wait_downloaded(&store, &q8_id, chat_q8.len() as u64).await;

    store.delete(&q4_id, "").unwrap();
    let after_q4_delete = store.snapshot("");
    assert_eq!(after_q4_delete.vision_sidecars.len(), 2);
    assert!(
        find_variant(&after_q4_delete, &q8_id)
            .unwrap()
            .supports_vision
    );

    store.delete(&q8_id, "").unwrap();
    let after_last_delete = store.snapshot("");
    assert!(after_last_delete.weights.is_empty());
    assert!(
        after_last_delete.vision_sidecars.is_empty(),
        "orphaned Vision sidecars must auto-clean when deleting last chat weight in repo"
    );
}

#[test]
fn local_mmproj_gguf_validation_additive_fit_and_missing_detection() {
    const GIB: u64 = 1024 * 1024 * 1024;
    let tmp = tempfile::tempdir().unwrap();
    let cache_dir = tmp.path().join("hf-cache");
    let external = tmp.path().join("external");
    std::fs::create_dir_all(&cache_dir).unwrap();
    std::fs::create_dir_all(&external).unwrap();

    let model_path = external.join("Local-VL-Q4_K_M.gguf");
    write_gguf_with_kv(
        &model_path,
        &[("general.architecture", Ok("qwen2vl"))],
        4096,
    );

    let valid_clip = external.join("mmproj-F16.gguf");
    write_gguf_with_kv(
        &valid_clip,
        &[
            ("general.architecture", Ok("clip")),
            ("clip.has_vision_encoder", Err(true)),
        ],
        2048,
    );

    let audio_only_clip = external.join("mmproj-audio-F16.gguf");
    write_gguf_with_kv(
        &audio_only_clip,
        &[
            ("general.architecture", Ok("clip")),
            ("clip.has_vision_encoder", Err(false)),
        ],
        2048,
    );

    let plain_chat = external.join("not-a-mmproj.gguf");
    write_gguf_with_kv(&plain_chat, &[("general.architecture", Ok("llama"))], 2048);

    let store = WeightStore::new(cache_dir, vec![]).with_host_memory(Some(HostMemory {
        kind: MemoryKind::Unified,
        total_ram_bytes: 36 * GIB,
        gpu_memory_bytes: Some(27 * GIB),
        usable_bytes: 27 * GIB,
    }));

    // Rejects same file, non-vision chat GGUF, and clip.has_vision_encoder=false.
    assert!(matches!(
        store.inspect_local_weight(
            model_path.to_str().unwrap(),
            Some(model_path.to_str().unwrap())
        ),
        Err(WeightError::InvalidInput(_))
    ));
    assert!(matches!(
        store.inspect_local_weight(
            model_path.to_str().unwrap(),
            Some(plain_chat.to_str().unwrap())
        ),
        Err(WeightError::InvalidInput(_))
    ));
    assert!(matches!(
        store.inspect_local_weight(
            model_path.to_str().unwrap(),
            Some(audio_only_clip.to_str().unwrap())
        ),
        Err(WeightError::InvalidInput(_))
    ));

    // Accepts valid clip Vision projector and computes additive MemoryFit.
    let inspected = store
        .inspect_local_weight(
            model_path.to_str().unwrap(),
            Some(valid_clip.to_str().unwrap()),
        )
        .unwrap();
    assert_eq!(inspected.mmproj_size_bytes, Some(2048));
    assert!(inspected.mmproj_path.is_some());

    let linked = LinkedLocalWeight {
        id: "local--vl-1".to_string(),
        name: inspected.name,
        quantization: inspected.quantization,
        entry_path: inspected.entry_path,
        files: inspected.files,
        size_bytes: inspected.size_bytes,
        active_label: "Local VL · Q4_K_M · Local".to_string(),
        created_at: 100,
        mmproj_path: inspected.mmproj_path,
        mmproj_size_bytes: inspected.mmproj_size_bytes,
    };
    store.register_linked_weight(linked.clone());

    let snap = store.snapshot("");
    let var = find_variant(&snap, &linked.id).unwrap();
    assert!(var.supports_vision);
    assert!(!var.vision_missing);
    assert_eq!(var.vision_size_bytes, Some(2048));
    let fit = var.fit.unwrap();
    assert_eq!(fit.vision_bytes, 2048);
    assert_eq!(
        fit.estimated_bytes,
        fit.weights_bytes + fit.vision_bytes + fit.kv_overhead_bytes
    );
    let resolved = store.resolve_loadable(&linked.id).unwrap();
    assert_eq!(
        resolved.mmproj_path,
        linked.mmproj_path.as_deref().map(PathBuf::from)
    );

    // Removing the local mmproj file flags vision_missing and blocks load cleanly.
    std::fs::remove_file(&valid_clip).unwrap();
    let missing_snap = store.snapshot("");
    let missing_var = find_variant(&missing_snap, &linked.id).unwrap();
    assert!(!missing_var.supports_vision);
    assert!(missing_var.vision_missing);
    assert!(matches!(
        store.resolve_loadable(&linked.id),
        Err(WeightError::Conflict(_))
    ));
}
