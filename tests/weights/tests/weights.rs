use std::convert::Infallible;
use std::path::Path;
use std::sync::Arc;

use axum::{
    Router,
    http::{StatusCode, header},
    routing::{get, head},
};
use protocol::{WeightDownloadState, WeightsFormat};
use tokio::net::TcpListener;
use weights::{CatalogWeight, WeightError, WeightStore};

const COMMIT_SHA: &str = "0123456789abcdef0123456789abcdef01234567";

async fn spawn_router(router: Router) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, router).await.unwrap();
    });
    format!("http://{addr}")
}

fn seed_hf_cached_file(cache_dir: &Path, repo: &str, filename: &str, etag: &str, bytes: &[u8]) {
    let repo_dir = cache_dir.join(format!("models--{}", repo.replace('/', "--")));
    let blobs_dir = repo_dir.join("blobs");
    let snap_dir = repo_dir.join("snapshots").join(COMMIT_SHA);
    let refs_dir = repo_dir.join("refs");
    std::fs::create_dir_all(&blobs_dir).unwrap();
    std::fs::create_dir_all(&snap_dir).unwrap();
    std::fs::create_dir_all(&refs_dir).unwrap();

    let blob_path = blobs_dir.join(etag);
    std::fs::write(&blob_path, bytes).unwrap();
    std::fs::write(refs_dir.join("main"), COMMIT_SHA).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(
        format!("../../blobs/{etag}"),
        snap_dir.join(filename),
    )
    .unwrap();
    #[cfg(windows)]
    std::fs::copy(&blob_path, snap_dir.join(filename)).unwrap();
}

#[test]
fn default_catalog_includes_qwen35_qwen36_and_inkling2_variants_with_unique_identities() {
    let defaults = CatalogWeight::defaults();
    assert_eq!(defaults.len(), 8);

    // Every catalog entry must have a unique ID and unique display name so active-weight matching
    // and delete protection stay unambiguous across 4-bit and 8-bit variants.
    let ids: std::collections::HashSet<&str> = defaults.iter().map(|w| w.id.as_str()).collect();
    let names: std::collections::HashSet<&str> = defaults.iter().map(|w| w.name.as_str()).collect();
    assert_eq!(ids.len(), defaults.len());
    assert_eq!(names.len(), defaults.len());

    assert!(defaults.iter().any(|w| {
        w.id == "qwen3.5-0.8b-gguf-q4_k_m"
            && w.format == WeightsFormat::Gguf
            && w.repo == "unsloth/Qwen3.5-0.8B-GGUF"
            && w.files == vec!["Qwen3.5-0.8B-Q4_K_M.gguf"]
    }));
    assert!(defaults.iter().any(|w| {
        w.id == "qwen3.5-0.8b-mlx-4bit"
            && w.format == WeightsFormat::Mlx
            && w.repo == "mlx-community/Qwen3.5-0.8B-MLX-4bit"
            && w.files.contains(&"config.json".to_string())
            && w.files.contains(&"model.safetensors".to_string())
    }));

    // Qwen3.6 35B A3B: 4-bit GGUF, 8-bit GGUF, and 4-bit MLX.
    assert!(defaults.iter().any(|w| {
        w.id == "qwen3.6-35b-a3b-gguf-ud-q4_k_m"
            && w.format == WeightsFormat::Gguf
            && w.quantization == "UD-Q4_K_M"
            && w.repo == "unsloth/Qwen3.6-35B-A3B-GGUF"
            && w.files == vec!["Qwen3.6-35B-A3B-UD-Q4_K_M.gguf"]
    }));
    assert!(defaults.iter().any(|w| {
        w.id == "qwen3.6-35b-a3b-gguf-q8_0"
            && w.format == WeightsFormat::Gguf
            && w.quantization == "Q8_0"
            && w.repo == "unsloth/Qwen3.6-35B-A3B-GGUF"
            && w.files == vec!["Qwen3.6-35B-A3B-Q8_0.gguf"]
    }));
    assert!(defaults.iter().any(|w| {
        w.id == "qwen3.6-35b-a3b-mlx-4bit"
            && w.format == WeightsFormat::Mlx
            && w.quantization == "4-bit"
            && w.repo == "mlx-community/Qwen3.6-35B-A3B-4bit"
            && w.files.len() == 9
            && w.files.contains(&"model-00004-of-00004.safetensors".to_string())
    }));

    // Inkling 2 Mini: 4-bit GGUF, 8-bit GGUF, and 4-bit MLX.
    assert!(defaults.iter().any(|w| {
        w.id == "inkling-2-mini-gguf-ud-q4_k_m"
            && w.format == WeightsFormat::Gguf
            && w.quantization == "UD-Q4_K_M"
            && w.repo == "unsloth/Inkling-2-Mini-GGUF"
            && w.files == vec!["Inkling-2-Mini-UD-Q4_K_M.gguf"]
    }));
    assert!(defaults.iter().any(|w| {
        w.id == "inkling-2-mini-gguf-ud-q8_k_xl"
            && w.format == WeightsFormat::Gguf
            && w.quantization == "UD-Q8_K_XL"
            && w.repo == "unsloth/Inkling-2-Mini-GGUF"
            && w.files == vec!["Inkling-2-Mini-UD-Q8_K_XL.gguf"]
    }));
    assert!(defaults.iter().any(|w| {
        w.id == "inkling-2-mini-mlx-4bit"
            && w.format == WeightsFormat::Mlx
            && w.quantization == "4-bit"
            && w.repo == "mlx-community/Inkling-2-Mini-4bit"
            && w.files.len() == 9
            && w.files.contains(&"model-00004-of-00004.safetensors".to_string())
    }));
}

#[tokio::test]
async fn shared_repo_cancel_and_delete_do_not_clobber_sibling_download_or_cache() {
    let cache_dir = tempfile::tempdir().unwrap();
    let mock_hf = spawn_router(
        Router::new()
            .route(
                "/test/shared/resolve/main/q4.gguf",
                head(|| async {
                    [
                        (header::CONTENT_LENGTH, "51200".to_string()),
                        (header::ETAG, "\"q4-etag\"".to_string()),
                        (
                            header::HeaderName::from_static("x-repo-commit"),
                            COMMIT_SHA.to_string(),
                        ),
                    ]
                })
                .get(|| async {
                    let stream = futures::stream::unfold(0usize, |i| async move {
                        tokio::time::sleep(std::time::Duration::from_millis(35)).await;
                        if i >= 200 {
                            None
                        } else {
                            Some((Ok::<Vec<u8>, Infallible>(vec![b'4'; 256]), i + 1))
                        }
                    });
                    (
                        [
                            (header::CONTENT_LENGTH, "51200".to_string()),
                            (header::ETAG, "\"q4-etag\"".to_string()),
                            (
                                header::HeaderName::from_static("x-repo-commit"),
                                COMMIT_SHA.to_string(),
                            ),
                        ],
                        axum::body::Body::from_stream(stream),
                    )
                }),
            )
            .route(
                "/test/shared/resolve/main/q8.gguf",
                head(|| async { StatusCode::BAD_GATEWAY })
                    .get(|| async { StatusCode::BAD_GATEWAY }),
            ),
    )
    .await;

    let catalog = vec![
        CatalogWeight {
            id: "shared-q4".to_string(),
            name: "Shared 4-bit (GGUF)".to_string(),
            format: WeightsFormat::Gguf,
            parameters: "35B-A3B".to_string(),
            quantization: "UD-Q4_K_M".to_string(),
            license: "Apache 2.0".to_string(),
            repo: "test/shared".to_string(),
            files: vec!["q4.gguf".to_string()],
            size_bytes: 51_200,
        },
        CatalogWeight {
            id: "shared-q8".to_string(),
            name: "Shared 8-bit (GGUF)".to_string(),
            format: WeightsFormat::Gguf,
            parameters: "35B-A3B".to_string(),
            quantization: "Q8_0".to_string(),
            license: "Apache 2.0".to_string(),
            repo: "test/shared".to_string(),
            files: vec!["q8.gguf".to_string()],
            size_bytes: 102_400,
        },
    ];

    let store = Arc::new(
        WeightStore::new(cache_dir.path().to_path_buf(), catalog).with_endpoint(Some(mock_hf)),
    );

    // Start slow q4 download and wait until its .incomplete blob is created on disk.
    store.start_download("shared-q4").unwrap();
    let q4_incomplete = cache_dir
        .path()
        .join("models--test--shared")
        .join("blobs")
        .join("q4-etag.incomplete");
    tokio::time::timeout(std::time::Duration::from_secs(3), async {
        while !q4_incomplete.exists() {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("q4 download should create .incomplete blob");

    // A failing or cancelled sibling in the same repo must not delete q4's active .incomplete file.
    store.start_download("shared-q8").unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(3), async {
        loop {
            if matches!(
                store.snapshot("").weights[1].download,
                WeightDownloadState::Failed { .. }
            ) {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("shared-q8 should fail");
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
    let token_hits = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let token_hits_route = Arc::clone(&token_hits);

    let mock_hf = spawn_router(
        Router::new()
            .route(
                "/test/xetrepo/resolve/main/shard-1.safetensors",
                head(|| async {
                    (
                        StatusCode::FOUND,
                        [
                            (header::LOCATION, "https://cdn.example.invalid/shard-1"),
                            (header::HeaderName::from_static("x-linked-etag"), "\"xet-shard-1\""),
                            (header::HeaderName::from_static("x-linked-size"), "4096"),
                            (header::HeaderName::from_static("x-repo-commit"), COMMIT_SHA),
                            (
                                header::HeaderName::from_static("x-xet-hash"),
                                "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
                            ),
                        ],
                    )
                }),
            )
            .route(
                "/test/xetrepo/resolve/main/shard-2.safetensors",
                head(|| async {
                    (
                        StatusCode::FOUND,
                        [
                            (header::LOCATION, "https://cdn.example.invalid/shard-2"),
                            (header::HeaderName::from_static("x-linked-etag"), "\"xet-shard-2\""),
                            (header::HeaderName::from_static("x-linked-size"), "4096"),
                            (header::HeaderName::from_static("x-repo-commit"), COMMIT_SHA),
                            (
                                header::HeaderName::from_static("x-xet-hash"),
                                "fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210",
                            ),
                        ],
                    )
                }),
            )
            .route(
                "/api/models/test/xetrepo/xet-read-token/{rev}",
                get(move || {
                    let hits = Arc::clone(&token_hits_route);
                    async move {
                        hits.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                        StatusCode::SERVICE_UNAVAILABLE
                    }
                }),
            ),
    )
    .await;

    let catalog = vec![CatalogWeight {
        id: "xet-model".to_string(),
        name: "Xet Model (MLX)".to_string(),
        format: WeightsFormat::Mlx,
        parameters: "35B-A3B".to_string(),
        quantization: "4-bit".to_string(),
        license: "Apache 2.0".to_string(),
        repo: "test/xetrepo".to_string(),
        files: vec![
            "shard-1.safetensors".to_string(),
            "shard-2.safetensors".to_string(),
        ],
        size_bytes: 8192,
    }];

    let store = Arc::new(
        WeightStore::new(cache_dir.path().to_path_buf(), catalog).with_endpoint(Some(mock_hf)),
    );

    store.start_download("xet-model").unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(3), async {
        loop {
            if matches!(
                store.snapshot("").weights[0].download,
                WeightDownloadState::Failed { .. }
            ) {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("xet-model should fail cleanly when xet-read-token fails");

    assert_eq!(
        token_hits.load(std::sync::atomic::Ordering::SeqCst),
        1,
        "direct Xet download path should request xet-read-token once from the Hub"
    );
    let WeightDownloadState::Failed { message } = &store.snapshot("").weights[0].download else {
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
    seed_hf_cached_file(
        cache_dir.path(),
        "test/preexisting-mlx",
        "config.json",
        "mlx-cfg-etag",
        b"{}",
    );
    seed_hf_cached_file(
        cache_dir.path(),
        "test/preexisting-mlx",
        "model.safetensors",
        "mlx-st-etag",
        b"safetensors-bytes",
    );

    let catalog = vec![
        CatalogWeight {
            id: "preexisting".to_string(),
            name: "Preexisting (GGUF)".to_string(),
            format: WeightsFormat::Gguf,
            parameters: "0.8B".to_string(),
            quantization: "Q4_K_M".to_string(),
            license: "Apache 2.0".to_string(),
            repo: "test/preexisting".to_string(),
            files: vec!["preexisting.gguf".to_string()],
            size_bytes: 19,
        },
        CatalogWeight {
            id: "preexisting-mlx".to_string(),
            name: "Preexisting (MLX)".to_string(),
            format: WeightsFormat::Mlx,
            parameters: "0.8B".to_string(),
            quantization: "4-bit".to_string(),
            license: "Apache 2.0".to_string(),
            repo: "test/preexisting-mlx".to_string(),
            files: vec!["config.json".to_string(), "model.safetensors".to_string()],
            size_bytes: 19,
        },
    ];

    let store = WeightStore::new(cache_dir.path().to_path_buf(), catalog);
    let snap = store.snapshot("");
    assert_eq!(
        snap.weights[0].download,
        WeightDownloadState::Downloaded { size_bytes: 19 }
    );
    assert_eq!(
        snap.weights[1].download,
        WeightDownloadState::Downloaded { size_bytes: 19 }
    );

    let gguf = store.resolve_loadable("preexisting").unwrap();
    assert_eq!(gguf.format, WeightsFormat::Gguf);
    assert_eq!(gguf.name, "Preexisting (GGUF)");
    assert_eq!(std::fs::read(&gguf.path).unwrap(), b"cached-gguf-payload");

    let mlx = store.resolve_loadable("preexisting-mlx").unwrap();
    assert_eq!(mlx.format, WeightsFormat::Mlx);
    assert_eq!(mlx.name, "Preexisting (MLX)");
    assert!(mlx.path.is_dir());
    assert_eq!(std::fs::read(mlx.path.join("config.json")).unwrap(), b"{}");
    assert_eq!(
        std::fs::read(mlx.path.join("model.safetensors")).unwrap(),
        b"safetensors-bytes"
    );
}

#[tokio::test]
async fn weight_store_downloads_resolves_cancels_fails_and_deletes() {
    let cache_dir = tempfile::tempdir().unwrap();
    let stale_dir = cache_dir
        .path()
        .join("models--test--fast")
        .join("blobs");
    std::fs::create_dir_all(&stale_dir).unwrap();
    let stale_incomplete = stale_dir.join("old-etag.incomplete");
    std::fs::write(&stale_incomplete, b"stale").unwrap();

    let payload = vec![b'G'; 4096];
    let payload_for_route = payload.clone();
    let mock_hf = spawn_router(
        Router::new()
            .route(
                "/test/fast/resolve/main/fast.gguf",
                get(move || {
                    let body = payload_for_route.clone();
                    async move {
                        (
                            [
                                (header::CONTENT_LENGTH, body.len().to_string()),
                                (header::ETAG, "\"fast-etag-sha\"".to_string()),
                                (
                                    header::HeaderName::from_static("x-repo-commit"),
                                    COMMIT_SHA.to_string(),
                                ),
                            ],
                            body,
                        )
                    }
                }),
            )
            .route(
                "/test/slow/resolve/main/slow.gguf",
                head(|| async {
                    [
                        (header::CONTENT_LENGTH, "51200".to_string()),
                        (header::ETAG, "\"slow-etag-sha\"".to_string()),
                        (
                            header::HeaderName::from_static("x-repo-commit"),
                            COMMIT_SHA.to_string(),
                        ),
                    ]
                })
                .get(|| async {
                    let stream = futures::stream::unfold(0usize, |i| async move {
                        tokio::time::sleep(std::time::Duration::from_millis(40)).await;
                        if i >= 200 {
                            None
                        } else {
                            Some((Ok::<Vec<u8>, Infallible>(vec![b'x'; 256]), i + 1))
                        }
                    });
                    (
                        [
                            (header::CONTENT_LENGTH, "51200".to_string()),
                            (header::ETAG, "\"slow-etag-sha\"".to_string()),
                            (
                                header::HeaderName::from_static("x-repo-commit"),
                                COMMIT_SHA.to_string(),
                            ),
                        ],
                        axum::body::Body::from_stream(stream),
                    )
                }),
            )
            .route(
                "/test/mlx/resolve/main/config.json",
                get(|| async {
                    let body = b"{\"model_type\":\"qwen3_5\"}".to_vec();
                    (
                        [
                            (header::CONTENT_LENGTH, body.len().to_string()),
                            (header::ETAG, "\"mlx-cfg-etag\"".to_string()),
                            (
                                header::HeaderName::from_static("x-repo-commit"),
                                COMMIT_SHA.to_string(),
                            ),
                        ],
                        body,
                    )
                }),
            )
            .route(
                "/test/mlx/resolve/main/model.safetensors",
                get(|| async {
                    let body = vec![b'M'; 1024];
                    (
                        [
                            (header::CONTENT_LENGTH, body.len().to_string()),
                            (header::ETAG, "\"mlx-st-etag\"".to_string()),
                            (
                                header::HeaderName::from_static("x-repo-commit"),
                                COMMIT_SHA.to_string(),
                            ),
                        ],
                        body,
                    )
                }),
            )
            .route(
                "/test/fail/resolve/main/fail.gguf",
                head(|| async { StatusCode::BAD_GATEWAY })
                    .get(|| async { StatusCode::BAD_GATEWAY }),
            ),
    )
    .await;

    let catalog = vec![
        CatalogWeight {
            id: "fast-weights".to_string(),
            name: "Fast Test".to_string(),
            format: WeightsFormat::Gguf,
            parameters: "0.8B".to_string(),
            quantization: "Q4_K_M".to_string(),
            license: "Apache 2.0".to_string(),
            repo: "test/fast".to_string(),
            files: vec!["fast.gguf".to_string()],
            size_bytes: payload.len() as u64,
        },
        CatalogWeight {
            id: "slow-weights".to_string(),
            name: "Slow Test".to_string(),
            format: WeightsFormat::Gguf,
            parameters: "0.8B".to_string(),
            quantization: "Q4_K_M".to_string(),
            license: "Apache 2.0".to_string(),
            repo: "test/slow".to_string(),
            files: vec!["slow.gguf".to_string()],
            size_bytes: 51_200,
        },
        CatalogWeight {
            id: "fail-weights".to_string(),
            name: "Fail Test".to_string(),
            format: WeightsFormat::Gguf,
            parameters: "0.8B".to_string(),
            quantization: "Q4_K_M".to_string(),
            license: "Apache 2.0".to_string(),
            repo: "test/fail".to_string(),
            files: vec!["fail.gguf".to_string()],
            size_bytes: 1024,
        },
        CatalogWeight {
            id: "mlx-weights".to_string(),
            name: "MLX Test".to_string(),
            format: WeightsFormat::Mlx,
            parameters: "0.8B".to_string(),
            quantization: "4-bit".to_string(),
            license: "Apache 2.0".to_string(),
            repo: "test/mlx".to_string(),
            files: vec!["config.json".to_string(), "model.safetensors".to_string()],
            size_bytes: 1048,
        },
    ];

    let store = Arc::new(
        WeightStore::new(cache_dir.path().to_path_buf(), catalog).with_endpoint(Some(mock_hf)),
    );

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
    tokio::time::timeout(std::time::Duration::from_secs(3), async {
        loop {
            let snap = store.snapshot("");
            if matches!(
                snap.weights[0].download,
                WeightDownloadState::Downloaded { size_bytes } if size_bytes == payload.len() as u64
            ) {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("fast-weights should finish downloading");

    let loadable = store.resolve_loadable("fast-weights").unwrap();
    let blob_path = cache_dir
        .path()
        .join("models--test--fast")
        .join("blobs")
        .join("fast-etag-sha");
    assert_eq!(loadable.format, WeightsFormat::Gguf);
    assert_eq!(std::fs::read(&loadable.path).unwrap(), payload);
    assert!(blob_path.is_file());

    // Active weights cannot be deleted; inactive weights delete both snapshot pointer and blob.
    assert!(matches!(
        store.delete("fast-weights", "Fast Test"),
        Err(WeightError::Conflict(_))
    ));
    store.delete("fast-weights", "").unwrap();
    assert!(!loadable.path.exists());
    assert!(!blob_path.exists());

    // Multi-file MLX download fetches every checkpoint file and resolves to the snapshot directory.
    store.start_download("mlx-weights").unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(3), async {
        loop {
            let snap = store.snapshot("");
            if matches!(
                snap.weights[3].download,
                WeightDownloadState::Downloaded { size_bytes } if size_bytes == 1048
            ) {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("mlx-weights should finish downloading");

    let mlx_loadable = store.resolve_loadable("mlx-weights").unwrap();
    assert_eq!(mlx_loadable.format, WeightsFormat::Mlx);
    assert!(mlx_loadable.path.is_dir());
    assert!(mlx_loadable.path.join("config.json").is_file());
    assert!(mlx_loadable.path.join("model.safetensors").is_file());
    store.delete("mlx-weights", "").unwrap();
    assert!(!mlx_loadable.path.join("config.json").exists());
    assert!(!mlx_loadable.path.join("model.safetensors").exists());

    // Slow download rejects delete/load while active, then cancels and deletes .incomplete.
    store.start_download("slow-weights").unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(120)).await;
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
        store.snapshot("").weights[1].download,
        WeightDownloadState::NotDownloaded
    );
    let slow_incomplete = cache_dir
        .path()
        .join("models--test--slow")
        .join("blobs")
        .join("slow-etag-sha.incomplete");
    assert!(!slow_incomplete.exists());

    // Upstream HTTP failure records Failed state.
    store.start_download("fail-weights").unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(3), async {
        loop {
            if matches!(
                store.snapshot("").weights[2].download,
                WeightDownloadState::Failed { .. }
            ) {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("fail-weights should report Failed");
}
