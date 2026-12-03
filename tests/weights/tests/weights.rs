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
    http::StatusCode,
    routing::{MethodRouter, get, head},
};
use protocol::{DownloadHubWeightRequest, HubWeightSort, WeightDownloadState, WeightsFormat};
use tokio::net::TcpListener;
use weights::{CatalogVariant, CatalogWeight, WeightError, WeightStore};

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
    #[cfg(unix)]
    std::os::unix::fs::symlink(format!("../../blobs/{etag}"), snap_dir.join(filename)).unwrap();
    #[cfg(windows)]
    std::fs::copy(&blob_path, snap_dir.join(filename)).unwrap();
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
fn xet_redirect_route(part: &'static str, xet_hash: &'static str) -> MethodRouter {
    head(move || async move {
        (
            StatusCode::FOUND,
            [
                ("location", format!("https://cdn.example.invalid/{part}")),
                ("x-linked-etag", format!("\"xet-{part}\"")),
                ("x-linked-size", "4096".to_string()),
                ("x-repo-commit", COMMIT_SHA.to_string()),
                ("x-xet-hash", xet_hash.to_string()),
            ],
        )
    })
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
fn default_catalog_groups_qwen35_0_8b_variants_under_one_model() {
    let defaults = CatalogWeight::defaults();
    assert_eq!(defaults.len(), 1);

    let model = &defaults[0];
    assert_eq!(model.id, "qwen3.5-0.8b");
    assert_eq!(model.name, "Qwen3.5 0.8B");
    assert_eq!(model.format, WeightsFormat::Gguf);
    assert_eq!(model.parameters, "0.8B");
    assert_eq!(model.license, "Apache 2.0");
    assert_eq!(model.variants.len(), 2);

    assert_eq!(model.variants[0].id, "qwen3.5-0.8b-gguf-q4_k_m");
    assert_eq!(model.variants[0].quantization, "Q4_K_M");
    assert_eq!(model.variants[0].repo, "unsloth/Qwen3.5-0.8B-GGUF");
    assert_eq!(model.variants[0].files, vec!["Qwen3.5-0.8B-Q4_K_M.gguf"]);
    assert_eq!(model.variants[0].size_bytes, 532_517_120);

    assert_eq!(model.variants[1].id, "qwen3.5-0.8b-gguf-q8_0");
    assert_eq!(model.variants[1].quantization, "Q8_0");
    assert_eq!(model.variants[1].repo, "unsloth/Qwen3.5-0.8B-GGUF");
    assert_eq!(model.variants[1].files, vec!["Qwen3.5-0.8B-Q8_0.gguf"]);
    assert_eq!(model.variants[1].size_bytes, 811_843_840);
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

    // A failing or cancelled sibling in the same repo must not delete q4's active .incomplete file.
    store.start_download("shared-q8").unwrap();
    wait_failed(&store, "shared-q8").await;
    assert!(
        q4_incomplete.exists(),
        "failed sibling download must not wipe active .incomplete blob in shared repo"
    );

    store.cancel_download("shared-q8").unwrap();
    assert!(
        q4_incomplete.exists(),
        "cancelling sibling must not wipe active .incomplete blob in shared repo"
    );

    store.delete("shared-q8", "").unwrap();
    assert!(
        q4_incomplete.exists(),
        "deleting sibling must not wipe active .incomplete blob in shared repo"
    );

    // Cancelling the last active download in the shared repo cleans up its .incomplete blob.
    store.cancel_download("shared-q4").unwrap();
    assert!(!q4_incomplete.exists());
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
async fn search_hub_groups_by_base_repo_normalizes_urls_and_handles_gated_values() {
    let seen = Arc::new(Mutex::new((String::new(), String::new())));
    let seen_route = Arc::clone(&seen);
    let mock_hf = spawn_routes([(
        "/api/models",
        get(move |Query(params): Query<HashMap<String, String>>| {
            *seen_route.lock().unwrap() = (
                params.get("search").cloned().unwrap_or_default(),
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
                        "lastModified": "2026-11-10T01:00:00.000Z",
                        "tags": ["gguf", "base_model:google/gemma-3-4b-it", "license:gemma"]
                    },
                    {
                        "id": "ggml-org/gemma-3-4b-it-GGUF",
                        "downloads": 161060,
                        "likes": 210,
                        "gated": false,
                        "private": false,
                        "lastModified": "2026-11-12T01:00:00.000Z",
                        "tags": ["gguf", "base_model:quantized:google/gemma-3-4b-it", "license:gemma"]
                    },
                    {
                        "id": "atomicchat/gemma-3-4b-it-GGUF",
                        "downloads": 12000,
                        "likes": 50,
                        "gated": false,
                        "private": false,
                        "tags": ["gguf"]
                    },
                    {
                        "id": "bartowski/Llama-3.2-3B-Instruct-GGUF",
                        "downloads": 80000,
                        "likes": 950,
                        "gated": "manual",
                        "private": false,
                        "lastModified": "2026-12-01T01:00:00.000Z",
                        "tags": ["gguf", "license:llama3.2"]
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
            "unsloth/gemma-3-4b-it-GGUF".to_string(),
            "downloads".to_string()
        )
    );
    assert_eq!(resp.results.len(), 2);

    // Gemma 3 4B IT merges unsloth, ggml-org, and atomicchat (even without base_model tag) into one model.
    let gemma = &resp.results[0];
    assert_eq!(gemma.display_name, "gemma 3 4b it");
    assert_eq!(gemma.base_repo.as_deref(), Some("google/gemma-3-4b-it"));
    assert_eq!(gemma.total_downloads, 193_167 + 161_060 + 12_000);
    assert_eq!(gemma.sources.len(), 3);
    assert_eq!(gemma.sources[0].author, "unsloth");
    assert_eq!(gemma.sources[1].author, "ggml-org");
    assert_eq!(gemma.sources[2].author, "atomicchat");

    // Polymorphic string `"manual"` decodes to `gated == true`.
    let llama = &resp.results[1];
    assert_eq!(llama.display_name, "Llama 3.2 3B Instruct");
    assert!(llama.sources[0].gated);
    assert_eq!(llama.sources[0].license.as_deref(), Some("llama3.2"));

    // Sorting by Likes orders Llama (950 likes) before Gemma (418 likes).
    let by_likes = store
        .search_hub("gemma", HubWeightSort::Likes, 12)
        .await
        .unwrap();
    assert_eq!(seen.lock().unwrap().1, "likes");
    assert_eq!(by_likes.results[0].display_name, "Llama 3.2 3B Instruct");

    // Blank search query is rejected as InvalidInput.
    assert!(matches!(
        store.search_hub("   ", HubWeightSort::Downloads, 12).await,
        Err(WeightError::InvalidInput(_))
    ));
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

    // Overlapping Q4_K_M is deduplicated (keeping primary unsloth source), while unique UD-Q4_K_XL
    // and F16 from both uploaders merge into one sorted precision list.
    let quants: Vec<(&str, &str)> = detail
        .variants
        .iter()
        .map(|v| (v.quantization.as_str(), v.repo.as_str()))
        .collect();
    assert_eq!(
        quants,
        vec![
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
        })
        .unwrap();
    wait_downloaded(&store, &custom_id, payload.len() as u64).await;

    let snap = store.snapshot("");
    assert_eq!(snap.weights.len(), 1);
    assert_eq!(snap.weights[0].name, "Qwen3.5 0.8B");
    let quants: Vec<&str> = snap.weights[0]
        .variants
        .iter()
        .map(|v| v.quantization.as_str())
        .collect();
    assert_eq!(quants, vec!["Q4_K_M", "Q5_K_M", "Q8_0"]);
}
