use std::convert::Infallible;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};

use anyhow::Result;
use api::{ApiConfig, ApiServer};
use axum::{
    Router,
    http::{StatusCode, header},
    routing::{get, head},
};
use futures::StreamExt;
use futures::channel::mpsc::{self, UnboundedReceiver};
use inference::{BoxFuture, InferenceEngine, WeightsTarget};
use protocol::{
    ChatMessage, ChatRequest, Conversation, ConversationSummary, CreateConversationRequest,
    DownloadHubWeightRequest, EngineStatus, GenerationParams, HealthResponse,
    HubWeightFilesResponse, HubWeightSearchResponse, Role, SendConversationMessageRequest,
    Settings, SettingsPatch, StreamEvent, UpdateConversationRequest, WeightDownloadState,
    WeightHealthResponse, WeightsFormat, WeightsResponse, sse::decode_sse_data_line,
};
use storage::Storage;
use tokio::net::TcpListener;
use weights::{CatalogWeight, WeightStore};

const COMMIT_SHA: &str = "0123456789abcdef0123456789abcdef01234567";

async fn spawn_router(router: Router) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, router).await.unwrap();
    });
    format!("http://{addr}")
}

async fn spawn_api(config: ApiConfig) -> String {
    let router = ApiServer::build(config).await;
    spawn_router(router).await
}

struct MockEngine {
    status: Mutex<WeightHealthResponse>,
    stream_forever: bool,
    cancelled: Arc<AtomicBool>,
    last_params: Arc<Mutex<Option<GenerationParams>>>,
}

impl MockEngine {
    fn unloaded() -> Self {
        Self {
            status: Mutex::new(WeightHealthResponse {
                status: EngineStatus::Unloaded,
                weights_name: "No weights loaded".to_string(),
                error: Some("Download weights on the Weights page to run locally.".to_string()),
            }),
            stream_forever: false,
            cancelled: Arc::new(AtomicBool::new(false)),
            last_params: Arc::new(Mutex::new(None)),
        }
    }

    fn with_status(status: WeightHealthResponse) -> Self {
        Self {
            status: Mutex::new(status),
            stream_forever: false,
            cancelled: Arc::new(AtomicBool::new(false)),
            last_params: Arc::new(Mutex::new(None)),
        }
    }

    fn with_status_and_capture(
        status: WeightHealthResponse,
        last_params: Arc<Mutex<Option<GenerationParams>>>,
    ) -> Self {
        Self {
            status: Mutex::new(status),
            stream_forever: false,
            cancelled: Arc::new(AtomicBool::new(false)),
            last_params,
        }
    }

    fn infinite_stream(cancelled: Arc<AtomicBool>) -> Self {
        Self {
            status: Mutex::new(WeightHealthResponse {
                status: EngineStatus::Ready,
                weights_name: "stream.gguf".to_string(),
                error: None,
            }),
            stream_forever: true,
            cancelled,
            last_params: Arc::new(Mutex::new(None)),
        }
    }
}

impl InferenceEngine for MockEngine {
    fn status(&self) -> WeightHealthResponse {
        self.status.lock().unwrap().clone()
    }

    fn load_weights(&self, target: WeightsTarget) -> BoxFuture<'_, Result<String>> {
        Box::pin(async move {
            let name = target.name;
            *self.status.lock().unwrap() = WeightHealthResponse {
                status: EngineStatus::Ready,
                weights_name: name.clone(),
                error: None,
            };
            Ok(name)
        })
    }

    fn stream_chat(
        &self,
        _messages: Vec<ChatMessage>,
        params: GenerationParams,
    ) -> Result<UnboundedReceiver<StreamEvent>, String> {
        *self.last_params.lock().unwrap() = Some(params);
        let status = self.status.lock().unwrap().clone();
        if status.status != EngineStatus::Ready {
            return Err(status
                .error
                .unwrap_or_else(|| "Weights are not ready".to_string()));
        }

        let (tx, rx) = mpsc::unbounded();
        if self.stream_forever {
            let cancelled = Arc::clone(&self.cancelled);
            tokio::spawn(async move {
                let mut idx = 0usize;
                loop {
                    if tx.is_closed() {
                        cancelled.store(true, Ordering::SeqCst);
                        break;
                    }
                    if tx
                        .unbounded_send(StreamEvent::Token(format!("tok{idx}")))
                        .is_err()
                    {
                        cancelled.store(true, Ordering::SeqCst);
                        break;
                    }
                    idx += 1;
                    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                }
            });
        } else {
            tokio::spawn(async move {
                let _ = tx.unbounded_send(StreamEvent::Token("In-process".to_string()));
                let _ = tx.unbounded_send(StreamEvent::Token(" reply".to_string()));
                let _ = tx.unbounded_send(StreamEvent::Done);
            });
        }
        Ok(rx)
    }
}

#[tokio::test]
async fn health_endpoint_reports_server_ok_and_weights_status_reflects_engine() {
    let ready_engine = Arc::new(MockEngine::with_status(WeightHealthResponse {
        status: EngineStatus::Ready,
        weights_name: "local-weights.gguf".to_string(),
        error: None,
    }));
    let api_url = spawn_api(ApiConfig::new().with_engine(ready_engine)).await;

    let client = reqwest::Client::new();
    let server_health: HealthResponse = client
        .get(format!("{api_url}/api/health"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(server_health, HealthResponse::ok());

    let res: WeightHealthResponse = client
        .get(format!("{api_url}/api/weights/status"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        res,
        WeightHealthResponse {
            status: EngineStatus::Ready,
            weights_name: "local-weights.gguf".to_string(),
            error: None,
        }
    );

    let loading_engine = Arc::new(MockEngine::with_status(WeightHealthResponse {
        status: EngineStatus::Loading,
        weights_name: "local-weights.gguf".to_string(),
        error: Some("Loading weights...".to_string()),
    }));
    let loading_url = spawn_api(ApiConfig::new().with_engine(loading_engine)).await;
    let loading_res: WeightHealthResponse = client
        .get(format!("{loading_url}/api/weights/status"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(loading_res.status, EngineStatus::Loading);
    assert_eq!(loading_res.error.as_deref(), Some("Loading weights..."));
}

#[tokio::test]
async fn chat_endpoint_rejects_empty_and_streams_sse_tokens() {
    let ready_engine = Arc::new(MockEngine::with_status(WeightHealthResponse {
        status: EngineStatus::Ready,
        weights_name: "local-weights.gguf".to_string(),
        error: None,
    }));
    let api_url = spawn_api(ApiConfig::new().with_engine(ready_engine)).await;

    let client = reqwest::Client::new();

    let bad_resp = client
        .post(format!("{api_url}/api/chat"))
        .json(&ChatRequest { messages: vec![] })
        .send()
        .await
        .unwrap();
    assert_eq!(bad_resp.status(), StatusCode::BAD_REQUEST);

    let resp = client
        .post(format!("{api_url}/api/chat"))
        .json(&ChatRequest {
            messages: vec![ChatMessage {
                role: Role::User,
                content: "Say hello".to_string(),
            }],
        })
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body = resp.text().await.unwrap();
    let events: Vec<StreamEvent> = body
        .lines()
        .filter_map(|line| decode_sse_data_line(line).unwrap())
        .collect();
    assert_eq!(
        events,
        vec![
            StreamEvent::Token("In-process".to_string()),
            StreamEvent::Token(" reply".to_string()),
            StreamEvent::Done,
        ]
    );
}

#[tokio::test]
async fn chat_endpoint_cancels_generation_when_client_disconnects() {
    let cancelled = Arc::new(AtomicBool::new(false));
    let engine = Arc::new(MockEngine::infinite_stream(Arc::clone(&cancelled)));
    let api_url = spawn_api(ApiConfig::new().with_engine(engine)).await;

    let client = reqwest::Client::new();
    let resp = client
        .post(format!("{api_url}/api/chat"))
        .json(&ChatRequest {
            messages: vec![ChatMessage {
                role: Role::User,
                content: "Stream forever".to_string(),
            }],
        })
        .send()
        .await
        .unwrap();
    let mut bytes = resp.bytes_stream();
    let first = bytes.next().await.unwrap().unwrap();
    assert!(!first.is_empty());
    drop(bytes);

    tokio::time::timeout(std::time::Duration::from_secs(2), async {
        while !cancelled.load(Ordering::SeqCst) {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("in-process generation should cancel when client disconnects");
}

#[tokio::test]
async fn unloaded_weights_reports_not_ready_and_chat_error() {
    let api_url = spawn_api(ApiConfig::new()).await;

    let client = reqwest::Client::new();
    let health: WeightHealthResponse = client
        .get(format!("{api_url}/api/weights/status"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(health.status, EngineStatus::Unloaded);
    assert_eq!(health.weights_name, "No weights loaded");
    assert!(health.error.as_deref().unwrap_or("").contains("Weights page"));

    let body = client
        .post(format!("{api_url}/api/chat"))
        .json(&ChatRequest {
            messages: vec![ChatMessage {
                role: Role::User,
                content: "Hello".to_string(),
            }],
        })
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    let events: Vec<StreamEvent> = body
        .lines()
        .filter_map(|line| decode_sse_data_line(line).unwrap())
        .collect();
    assert!(matches!(
        events.as_slice(),
        [StreamEvent::Error(msg)] if msg.contains("Weights page")
    ));
}

#[tokio::test]
async fn weights_endpoint_lists_qwen_catalog_and_downloads_cancels_and_deletes() {
    let weights_dir = tempfile::tempdir().unwrap();
    let stale_dir = weights_dir
        .path()
        .join("models--test--fast")
        .join("blobs");
    std::fs::create_dir_all(&stale_dir).unwrap();
    let stale_incomplete = stale_dir.join("stale-etag.incomplete");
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
    ];

    let store = Arc::new(
        WeightStore::new(weights_dir.path().to_path_buf(), catalog).with_endpoint(Some(mock_hf)),
    );
    let config = ApiConfig::new().with_weights(store);
    let api_url = spawn_api(config).await;

    let client = reqwest::Client::new();

    let defaults = CatalogWeight::defaults();
    assert_eq!(defaults.len(), 5);
    assert!(defaults.iter().all(|w| w.format == WeightsFormat::Gguf));
    assert!(defaults.iter().any(|w| {
        w.id == "qwen3.5-0.8b-gguf-q4_k_m"
            && w.format == WeightsFormat::Gguf
            && w.repo == "unsloth/Qwen3.5-0.8B-GGUF"
            && w.files == vec!["Qwen3.5-0.8B-Q4_K_M.gguf"]
    }));
    assert!(defaults.iter().any(|w| {
        w.id == "inkling-2-mini-gguf-ud-q4_k_m"
            && w.format == WeightsFormat::Gguf
            && w.repo == "unsloth/Inkling-2-Mini-GGUF"
            && w.files == vec!["Inkling-2-Mini-UD-Q4_K_M.gguf"]
    }));

    assert!(!stale_incomplete.exists());
    let initial: WeightsResponse = client
        .get(format!("{api_url}/api/weights"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(initial.weights.len(), 3);
    assert_eq!(initial.weights[0].download, WeightDownloadState::NotDownloaded);

    let start_resp = client
        .post(format!("{api_url}/api/weights/fast-weights/download"))
        .send()
        .await
        .unwrap();
    assert_eq!(start_resp.status(), StatusCode::OK);

    tokio::time::timeout(std::time::Duration::from_secs(3), async {
        loop {
            let list: WeightsResponse = client
                .get(format!("{api_url}/api/weights"))
                .send()
                .await
                .unwrap()
                .json()
                .await
                .unwrap();
            if matches!(
                list.weights[0].download,
                WeightDownloadState::Downloaded { size_bytes } if size_bytes == payload.len() as u64
            ) {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("fast-weights should finish downloading");
    let cached_snapshot = weights_dir
        .path()
        .join("models--test--fast")
        .join("snapshots")
        .join(COMMIT_SHA)
        .join("fast.gguf");
    assert_eq!(std::fs::read(&cached_snapshot).unwrap(), payload);

    let del_resp = client
        .delete(format!("{api_url}/api/weights/fast-weights"))
        .send()
        .await
        .unwrap();
    assert_eq!(del_resp.status(), StatusCode::OK);
    let after_del: WeightsResponse = del_resp.json().await.unwrap();
    assert_eq!(after_del.weights[0].download, WeightDownloadState::NotDownloaded);
    assert!(!cached_snapshot.exists());

    let slow_start = client
        .post(format!("{api_url}/api/weights/slow-weights/download"))
        .send()
        .await
        .unwrap();
    assert_eq!(slow_start.status(), StatusCode::OK);
    tokio::time::sleep(std::time::Duration::from_millis(120)).await;
    let cancel_resp = client
        .post(format!("{api_url}/api/weights/slow-weights/cancel"))
        .send()
        .await
        .unwrap();
    assert_eq!(cancel_resp.status(), StatusCode::OK);
    let after_cancel: WeightsResponse = cancel_resp.json().await.unwrap();
    assert_eq!(
        after_cancel.weights[1].download,
        WeightDownloadState::NotDownloaded
    );

    let fail_start = client
        .post(format!("{api_url}/api/weights/fail-weights/download"))
        .send()
        .await
        .unwrap();
    assert_eq!(fail_start.status(), StatusCode::OK);
    tokio::time::timeout(std::time::Duration::from_secs(3), async {
        loop {
            let list: WeightsResponse = client
                .get(format!("{api_url}/api/weights"))
                .send()
                .await
                .unwrap()
                .json()
                .await
                .unwrap();
            if matches!(list.weights[2].download, WeightDownloadState::Failed { .. }) {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("fail-weights should report Failed");

    let load_missing = client
        .post(format!("{api_url}/api/weights/fast-weights/load"))
        .send()
        .await
        .unwrap();
    assert_eq!(load_missing.status(), StatusCode::CONFLICT);
}

#[tokio::test]
async fn load_weights_activates_in_process_engine_and_streams_chat() {
    let weights_dir = tempfile::tempdir().unwrap();
    let repo_dir = weights_dir.path().join("models--test--ready");
    std::fs::create_dir_all(repo_dir.join("blobs")).unwrap();
    std::fs::create_dir_all(repo_dir.join("snapshots").join(COMMIT_SHA)).unwrap();
    std::fs::create_dir_all(repo_dir.join("refs")).unwrap();
    std::fs::write(repo_dir.join("blobs").join("ready-etag"), b"gguf-bytes").unwrap();
    std::fs::write(repo_dir.join("refs").join("main"), COMMIT_SHA).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(
        "../../blobs/ready-etag",
        repo_dir
            .join("snapshots")
            .join(COMMIT_SHA)
            .join("ready.gguf"),
    )
    .unwrap();
    #[cfg(windows)]
    std::fs::copy(
        repo_dir.join("blobs").join("ready-etag"),
        repo_dir
            .join("snapshots")
            .join(COMMIT_SHA)
            .join("ready.gguf"),
    )
    .unwrap();

    let alt_repo_dir = weights_dir.path().join("models--test--ready-alt");
    std::fs::create_dir_all(alt_repo_dir.join("blobs")).unwrap();
    std::fs::create_dir_all(alt_repo_dir.join("snapshots").join(COMMIT_SHA)).unwrap();
    std::fs::create_dir_all(alt_repo_dir.join("refs")).unwrap();
    std::fs::write(alt_repo_dir.join("blobs").join("alt-etag"), b"gguf-alt-bytes").unwrap();
    std::fs::write(alt_repo_dir.join("refs").join("main"), COMMIT_SHA).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(
        "../../blobs/alt-etag",
        alt_repo_dir
            .join("snapshots")
            .join(COMMIT_SHA)
            .join("ready-alt.gguf"),
    )
    .unwrap();
    #[cfg(windows)]
    std::fs::copy(
        alt_repo_dir.join("blobs").join("alt-etag"),
        alt_repo_dir
            .join("snapshots")
            .join(COMMIT_SHA)
            .join("ready-alt.gguf"),
    )
    .unwrap();

    let catalog = vec![
        CatalogWeight {
            id: "ready-weights".to_string(),
            name: "Ready Test (GGUF)".to_string(),
            format: WeightsFormat::Gguf,
            parameters: "0.8B".to_string(),
            quantization: "Q4_K_M".to_string(),
            license: "Apache 2.0".to_string(),
            repo: "test/ready".to_string(),
            files: vec!["ready.gguf".to_string()],
            size_bytes: 10,
        },
        CatalogWeight {
            id: "ready-alt".to_string(),
            name: "Ready Alt (GGUF)".to_string(),
            format: WeightsFormat::Gguf,
            parameters: "26.4B-A3.4B".to_string(),
            quantization: "UD-Q4_K_M".to_string(),
            license: "Apache 2.0".to_string(),
            repo: "test/ready-alt".to_string(),
            files: vec!["ready-alt.gguf".to_string()],
            size_bytes: 14,
        },
    ];

    let store = Arc::new(WeightStore::new(weights_dir.path().to_path_buf(), catalog));
    let local_cfg = ApiConfig::new()
        .with_weights(store)
        .with_engine(Arc::new(MockEngine::unloaded()));
    let local_url = spawn_api(local_cfg).await;

    let client = reqwest::Client::new();
    let load_resp = client
        .post(format!("{local_url}/api/weights/ready-weights/load"))
        .send()
        .await
        .unwrap();
    assert_eq!(load_resp.status(), StatusCode::OK);
    let weights: WeightsResponse = load_resp.json().await.unwrap();
    assert!(weights.weights[0].active);
    assert!(!weights.weights[1].active);

    let health: WeightHealthResponse = client
        .get(format!("{local_url}/api/weights/status"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(health.status, EngineStatus::Ready);
    assert_eq!(health.weights_name, "Ready Test (GGUF)");

    let load_alt = client
        .post(format!("{local_url}/api/weights/ready-alt/load"))
        .send()
        .await
        .unwrap();
    assert_eq!(load_alt.status(), StatusCode::OK);
    let weights: WeightsResponse = load_alt.json().await.unwrap();
    assert!(!weights.weights[0].active);
    assert!(weights.weights[1].active);

    let health: WeightHealthResponse = client
        .get(format!("{local_url}/api/weights/status"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(health.status, EngineStatus::Ready);
    assert_eq!(health.weights_name, "Ready Alt (GGUF)");

    let body = client
        .post(format!("{local_url}/api/chat"))
        .json(&ChatRequest {
            messages: vec![ChatMessage {
                role: Role::User,
                content: "Hi".to_string(),
            }],
        })
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    let events: Vec<StreamEvent> = body
        .lines()
        .filter_map(|line| decode_sse_data_line(line).unwrap())
        .collect();
    assert_eq!(
        events,
        vec![
            StreamEvent::Token("In-process".to_string()),
            StreamEvent::Token(" reply".to_string()),
            StreamEvent::Done,
        ]
    );

    let delete_active = client
        .delete(format!("{local_url}/api/weights/ready-alt"))
        .send()
        .await
        .unwrap();
    assert_eq!(delete_active.status(), StatusCode::CONFLICT);
}

#[tokio::test]
async fn settings_and_conversations_endpoints_persist_streamed_and_stopped_replies() {
    let data_dir = tempfile::tempdir().unwrap();
    let captured_params = Arc::new(Mutex::new(None));
    let engine = Arc::new(MockEngine::with_status_and_capture(
        WeightHealthResponse {
            status: EngineStatus::Ready,
            weights_name: "Qwen3.5 0.8B (GGUF)".to_string(),
            error: None,
        },
        Arc::clone(&captured_params),
    ));
    let api_url = spawn_api(
        ApiConfig::new()
            .with_data_dir(data_dir.path().to_path_buf())
            .with_engine(engine),
    )
    .await;

    let client = reqwest::Client::new();

    // Update settings and reject invalid ranges.
    let invalid = client
        .patch(format!("{api_url}/api/settings"))
        .json(&SettingsPatch {
            temperature: Some(3.0),
            ..Default::default()
        })
        .send()
        .await
        .unwrap();
    assert_eq!(invalid.status(), StatusCode::BAD_REQUEST);

    let updated: Settings = client
        .patch(format!("{api_url}/api/settings"))
        .json(&SettingsPatch {
            system_prompt: Some(Some("Answer concisely.".to_string())),
            temperature: Some(0.4),
            top_p: Some(0.85),
            enable_thinking: Some(false),
            ..Default::default()
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(updated.system_prompt.as_deref(), Some("Answer concisely."));
    assert!((updated.temperature - 0.4).abs() < 1e-6);
    assert!((updated.top_p - 0.85).abs() < 1e-6);
    assert!(!updated.enable_thinking);

    // Create conversation, send a streamed turn, and verify persisted history + forwarded params.
    let create_resp = client
        .post(format!("{api_url}/api/conversations"))
        .json(&CreateConversationRequest { title: None })
        .send()
        .await
        .unwrap();
    assert_eq!(create_resp.status(), StatusCode::CREATED);
    let created: Conversation = create_resp.json().await.unwrap();
    assert_eq!(created.title, "New chat");

    let sse_body = client
        .post(format!("{api_url}/api/conversations/{}/messages", created.id))
        .json(&SendConversationMessageRequest {
            content: "Explain SQLite WAL mode".to_string(),
        })
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    let events: Vec<StreamEvent> = sse_body
        .lines()
        .filter_map(|line| decode_sse_data_line(line).unwrap())
        .collect();
    assert_eq!(
        events,
        vec![
            StreamEvent::Token("In-process".to_string()),
            StreamEvent::Token(" reply".to_string()),
            StreamEvent::Done,
        ]
    );
    let forwarded = captured_params.lock().unwrap().clone().unwrap();
    assert_eq!(forwarded.system_prompt.as_deref(), Some("Answer concisely."));
    assert!((forwarded.temperature - 0.4).abs() < 1e-6);
    assert!(!forwarded.enable_thinking);

    let loaded: Conversation = client
        .get(format!("{api_url}/api/conversations/{}", created.id))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(loaded.title, "Explain SQLite WAL mode");
    assert_eq!(loaded.messages.len(), 2);
    assert_eq!(loaded.messages[0].role, Role::User);
    assert_eq!(loaded.messages[0].content, "Explain SQLite WAL mode");
    assert_eq!(loaded.messages[1].role, Role::Assistant);
    assert_eq!(loaded.messages[1].content, "In-process reply");
    assert_eq!(
        loaded.messages[1].weights_name.as_deref(),
        Some("Qwen3.5 0.8B (GGUF)")
    );

    // Rename, list, and delete conversation (blank title rejected by ValidatedJson).
    let blank_rename = client
        .patch(format!("{api_url}/api/conversations/{}", created.id))
        .json(&UpdateConversationRequest {
            title: "   ".to_string(),
        })
        .send()
        .await
        .unwrap();
    assert_eq!(blank_rename.status(), StatusCode::BAD_REQUEST);

    let blank_msg = client
        .post(format!("{api_url}/api/conversations/{}/messages", created.id))
        .json(&SendConversationMessageRequest {
            content: " \t ".to_string(),
        })
        .send()
        .await
        .unwrap();
    assert_eq!(blank_msg.status(), StatusCode::BAD_REQUEST);

    let renamed: Conversation = client
        .patch(format!("{api_url}/api/conversations/{}", created.id))
        .json(&UpdateConversationRequest {
            title: "WAL notes".to_string(),
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(renamed.title, "WAL notes");

    let list: Vec<ConversationSummary> = client
        .get(format!("{api_url}/api/conversations"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].title, "WAL notes");
    assert_eq!(list[0].message_count, 2);

    // Verify early disconnect persists partial assistant tokens.
    let cancelled = Arc::new(AtomicBool::new(false));
    let stream_engine = Arc::new(MockEngine::infinite_stream(Arc::clone(&cancelled)));
    let stream_storage = Arc::new(Storage::in_memory().await.unwrap());
    let stream_url = spawn_api(
        ApiConfig::new()
            .with_storage(Arc::clone(&stream_storage))
            .with_engine(stream_engine),
    )
    .await;
    let partial_conv = stream_storage.create_conversation(None, None).await.unwrap();
    let stream_resp = client
        .post(format!(
            "{stream_url}/api/conversations/{}/messages",
            partial_conv.id
        ))
        .json(&SendConversationMessageRequest {
            content: "Count forever".to_string(),
        })
        .send()
        .await
        .unwrap();
    let mut bytes = stream_resp.bytes_stream();
    let first = bytes.next().await.unwrap().unwrap();
    assert!(!first.is_empty());
    drop(bytes);

    tokio::time::timeout(std::time::Duration::from_secs(2), async {
        loop {
            let conv = stream_storage
                .get_conversation(&partial_conv.id)
                .await
                .unwrap();
            if conv.messages.len() == 2 && conv.messages[1].content.contains("tok0") {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("stopped stream should persist partial assistant reply");

    // Delete original conversation and verify 404 on subsequent read.
    let del_resp = client
        .delete(format!("{api_url}/api/conversations/{}", created.id))
        .send()
        .await
        .unwrap();
    assert_eq!(del_resp.status(), StatusCode::NO_CONTENT);
    let missing_resp = client
        .get(format!("{api_url}/api/conversations/{}", created.id))
        .send()
        .await
        .unwrap();
    assert_eq!(missing_resp.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn startup_restore_auto_loads_saved_cached_weights_and_ignores_missing_cache() {
    let weights_dir = tempfile::tempdir().unwrap();
    let repo_dir = weights_dir.path().join("models--test--restore");
    std::fs::create_dir_all(repo_dir.join("blobs")).unwrap();
    std::fs::create_dir_all(repo_dir.join("snapshots").join(COMMIT_SHA)).unwrap();
    std::fs::create_dir_all(repo_dir.join("refs")).unwrap();
    std::fs::write(repo_dir.join("blobs").join("restore-etag"), b"gguf").unwrap();
    std::fs::write(repo_dir.join("refs").join("main"), COMMIT_SHA).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(
        "../../blobs/restore-etag",
        repo_dir
            .join("snapshots")
            .join(COMMIT_SHA)
            .join("restore.gguf"),
    )
    .unwrap();
    #[cfg(windows)]
    std::fs::copy(
        repo_dir.join("blobs").join("restore-etag"),
        repo_dir
            .join("snapshots")
            .join(COMMIT_SHA)
            .join("restore.gguf"),
    )
    .unwrap();

    let catalog = vec![CatalogWeight {
        id: "restore-weights".to_string(),
        name: "Restore Test (GGUF)".to_string(),
        format: WeightsFormat::Gguf,
        parameters: "0.8B".to_string(),
        quantization: "Q4_K_M".to_string(),
        license: "Apache 2.0".to_string(),
        repo: "test/restore".to_string(),
        files: vec!["restore.gguf".to_string()],
        size_bytes: 4,
    }];

    let storage = Arc::new(Storage::in_memory().await.unwrap());
    storage
        .set_active_weight_id(Some("restore-weights".to_string()))
        .await
        .unwrap();
    let weights = Arc::new(WeightStore::new(weights_dir.path().to_path_buf(), catalog.clone()));
    let engine = Arc::new(MockEngine::unloaded());

    let (_router, restore_task) = ApiServer::build_with_restore(
        ApiConfig::new()
            .with_storage(Arc::clone(&storage))
            .with_weights(weights)
            .with_engine(Arc::clone(&engine) as Arc<dyn InferenceEngine>),
    )
    .await
    .unwrap();
    restore_task.await;
    assert_eq!(engine.status().status, EngineStatus::Ready);
    assert_eq!(engine.status().weights_name, "Restore Test (GGUF)");

    // Missing cached weights must leave the engine unloaded cleanly without failing.
    let empty_weights_dir = tempfile::tempdir().unwrap();
    let empty_weights = Arc::new(WeightStore::new(
        empty_weights_dir.path().to_path_buf(),
        catalog,
    ));
    let fresh_engine = Arc::new(MockEngine::unloaded());
    let (_router2, restore_missing) = ApiServer::build_with_restore(
        ApiConfig::new()
            .with_storage(storage)
            .with_weights(empty_weights)
            .with_engine(Arc::clone(&fresh_engine) as Arc<dyn InferenceEngine>),
    )
    .await
    .unwrap();
    restore_missing.await;
    assert_eq!(fresh_engine.status().status, EngineStatus::Unloaded);

    // A stale removed catalog ID (such as a previously saved MLX ID) must also be ignored cleanly.
    let stale_storage = Arc::new(Storage::in_memory().await.unwrap());
    stale_storage
        .set_active_weight_id(Some("qwen3.5-0.8b-mlx-4bit".to_string()))
        .await
        .unwrap();
    let stale_weights = Arc::new(WeightStore::new(
        weights_dir.path().to_path_buf(),
        CatalogWeight::defaults(),
    ));
    let stale_engine = Arc::new(MockEngine::unloaded());
    let (_router3, restore_stale) = ApiServer::build_with_restore(
        ApiConfig::new()
            .with_storage(stale_storage)
            .with_weights(stale_weights)
            .with_engine(Arc::clone(&stale_engine) as Arc<dyn InferenceEngine>),
    )
    .await
    .unwrap();
    restore_stale.await;
    assert_eq!(stale_engine.status().status, EngineStatus::Unloaded);
}

#[tokio::test]
async fn failed_weight_load_is_not_active_and_can_be_deleted() {
    let weights_dir = tempfile::tempdir().unwrap();
    let repo_dir = weights_dir.path().join("models--test--broken");
    std::fs::create_dir_all(repo_dir.join("blobs")).unwrap();
    std::fs::create_dir_all(repo_dir.join("refs")).unwrap();
    std::fs::create_dir_all(repo_dir.join("snapshots").join(COMMIT_SHA)).unwrap();
    std::fs::write(repo_dir.join("blobs").join("broken-blob"), b"bad").unwrap();
    std::fs::write(repo_dir.join("refs").join("main"), COMMIT_SHA).unwrap();
    std::fs::write(
        repo_dir
            .join("snapshots")
            .join(COMMIT_SHA)
            .join("broken.gguf"),
        b"bad",
    )
    .unwrap();

    let catalog = vec![CatalogWeight {
        id: "broken-weights".to_string(),
        name: "Broken Test (GGUF)".to_string(),
        format: WeightsFormat::Gguf,
        parameters: "0.8B".to_string(),
        quantization: "Q4_K_M".to_string(),
        license: "Apache 2.0".to_string(),
        repo: "test/broken".to_string(),
        files: vec!["broken.gguf".to_string()],
        size_bytes: 3,
    }];

    // A weight in Loading state is not active in chat yet, and delete must still return 409 Conflict.
    let loading_store = Arc::new(WeightStore::new(
        weights_dir.path().to_path_buf(),
        catalog.clone(),
    ));
    let loading_engine = Arc::new(MockEngine::with_status(WeightHealthResponse {
        status: EngineStatus::Loading,
        weights_name: "Broken Test (GGUF)".to_string(),
        error: Some("Loading weights...".to_string()),
    }));
    let loading_url = spawn_api(
        ApiConfig::new()
            .with_weights(loading_store)
            .with_engine(loading_engine),
    )
    .await;

    let client = reqwest::Client::new();
    let loading_snap: WeightsResponse = client
        .get(format!("{loading_url}/api/weights"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(!loading_snap.weights[0].active);
    let delete_loading = client
        .delete(format!("{loading_url}/api/weights/broken-weights"))
        .send()
        .await
        .unwrap();
    assert_eq!(delete_loading.status(), StatusCode::CONFLICT);

    // A weight in Failed state must not show as active and must be deletable.
    let failed_store = Arc::new(WeightStore::new(weights_dir.path().to_path_buf(), catalog));
    let failed_engine = Arc::new(MockEngine::with_status(WeightHealthResponse {
        status: EngineStatus::Failed,
        weights_name: "Broken Test (GGUF)".to_string(),
        error: Some("failed to load GGUF weights".to_string()),
    }));
    let failed_url = spawn_api(
        ApiConfig::new()
            .with_weights(failed_store)
            .with_engine(failed_engine),
    )
    .await;

    let failed_snap: WeightsResponse = client
        .get(format!("{failed_url}/api/weights"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(!failed_snap.weights[0].active);

    let delete_failed = client
        .delete(format!("{failed_url}/api/weights/broken-weights"))
        .send()
        .await
        .unwrap();
    assert_eq!(delete_failed.status(), StatusCode::OK);
    let after_delete: WeightsResponse = delete_failed.json().await.unwrap();
    assert_eq!(
        after_delete.weights[0].download,
        WeightDownloadState::NotDownloaded
    );
}

#[tokio::test]
async fn api_config_last_storage_option_wins() {
    let dir = tempfile::tempdir().unwrap();
    let custom = Arc::new(Storage::in_memory().await.unwrap());
    let created = custom.create_conversation(Some("In Memory"), None).await.unwrap();

    // Calling with_storage after with_data_dir must use the explicit in-memory storage,
    // and calling with_data_dir after with_storage must switch back to disk.
    let mem_url = spawn_api(
        ApiConfig::new()
            .with_data_dir(dir.path().to_path_buf())
            .with_storage(Arc::clone(&custom)),
    )
    .await;
    let client = reqwest::Client::new();
    let mem_convs: Vec<ConversationSummary> = client
        .get(format!("{mem_url}/api/conversations"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(mem_convs.len(), 1);
    assert_eq!(mem_convs[0].id, created.id);

    let disk_url = spawn_api(
        ApiConfig::new()
            .with_storage(custom)
            .with_data_dir(dir.path().to_path_buf()),
    )
    .await;
    let disk_convs: Vec<ConversationSummary> = client
        .get(format!("{disk_url}/api/conversations"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(disk_convs.is_empty());
}

#[tokio::test]
async fn hub_weights_search_files_download_load_and_restore_end_to_end() {
    let payload = b"api-custom-gguf-payload".to_vec();
    let payload_for_get = payload.clone();
    let mock_hf = spawn_router(
        Router::new()
            .route(
                "/api/models",
                get(|| async {
                    axum::Json(serde_json::json!([
                        {
                            "id": "custom/Demo-3B-GGUF",
                            "downloads": 42000,
                            "likes": 120,
                            "gated": false,
                            "private": false,
                            "tags": ["gguf", "base_model:org/Demo-3B", "license:apache-2.0"]
                        }
                    ]))
                }),
            )
            .route(
                "/api/models/custom/Demo-3B-GGUF/tree/main",
                get({
                    let len = payload.len() as u64;
                    move || async move {
                        axum::Json(serde_json::json!([
                            { "type": "file", "path": "mmproj-F16.gguf", "size": 100u64 },
                            { "type": "file", "path": "Demo-3B-Q4_K_M.gguf", "size": len },
                            { "type": "file", "path": "Demo-3B-BF16.gguf", "size": len * 2 }
                        ]))
                    }
                }),
            )
            .route(
                "/api/models/custom/Demo-3B-GGUF",
                get(|| async {
                    axum::Json(serde_json::json!({
                        "id": "custom/Demo-3B-GGUF",
                        "tags": ["gguf", "license:apache-2.0"],
                        "gguf": {
                            "architecture": "llama",
                            "context_length": 32768,
                            "total": 3_000_000_000u64
                        }
                    }))
                }),
            )
            .route(
                "/org/Demo-3B/raw/main/README.md",
                get(|| async { "# Demo 3B\nCompact test model card.\n" }),
            )
            .route(
                "/custom/Demo-3B-GGUF/resolve/main/Demo-3B-Q4_K_M.gguf",
                head({
                    let len = payload.len();
                    move || async move {
                        [
                            (header::CONTENT_LENGTH, len.to_string()),
                            (header::ETAG, "\"api-demo-etag\"".to_string()),
                            (
                                header::HeaderName::from_static("x-repo-commit"),
                                COMMIT_SHA.to_string(),
                            ),
                        ]
                    }
                })
                .get(move || {
                    let body = payload_for_get.clone();
                    async move {
                        (
                            [(header::CONTENT_LENGTH, body.len().to_string())],
                            body,
                        )
                    }
                }),
            ),
    )
    .await;

    let weights_dir = tempfile::tempdir().unwrap();
    let data_dir = tempfile::tempdir().unwrap();
    let store = Arc::new(
        WeightStore::new(weights_dir.path().to_path_buf(), vec![])
            .with_endpoint(Some(mock_hf.clone())),
    );
    let base_url = spawn_api(
        ApiConfig::new()
            .with_data_dir(data_dir.path().to_path_buf())
            .with_weights(store)
            .with_engine(Arc::new(MockEngine::unloaded())),
    )
    .await;
    let client = reqwest::Client::new();

    // Blank search or invalid sort returns 400 Bad Request.
    let bad_search = client
        .get(format!("{base_url}/api/weights/search?q=%20%20"))
        .send()
        .await
        .unwrap();
    assert_eq!(bad_search.status(), StatusCode::BAD_REQUEST);
    let bad_sort = client
        .get(format!("{base_url}/api/weights/search?q=demo&sort=invalid"))
        .send()
        .await
        .unwrap();
    assert_eq!(bad_sort.status(), StatusCode::BAD_REQUEST);

    // Valid search with explicit downloads sort returns grouped clean model name.
    let search: HubWeightSearchResponse = client
        .get(format!("{base_url}/api/weights/search?q=demo&sort=downloads"))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(search.results.len(), 1);
    assert_eq!(search.results[0].display_name, "Demo 3B");
    assert_eq!(search.results[0].sources[0].repo, "custom/Demo-3B-GGUF");

    // Inspecting merged repo files returns all non-aux precisions sorted by size plus model card.
    let files: HubWeightFilesResponse = client
        .get(format!(
            "{base_url}/api/weights/search/files?repos=custom/Demo-3B-GGUF&base_repo=org/Demo-3B"
        ))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let quants: Vec<&str> = files.variants.iter().map(|v| v.quantization.as_str()).collect();
    assert_eq!(quants, vec!["Q4_K_M", "BF16"]);
    assert_eq!(
        files.card.as_ref().and_then(|c| c.architecture.as_deref()),
        Some("llama")
    );
    assert!(
        files
            .card
            .as_ref()
            .is_some_and(|c| c.summary.contains("Compact test model card."))
    );
    let target = &files.variants[0];

    // Path traversal download request is rejected at HTTP boundary with 400 Bad Request.
    let bad_download = client
        .post(format!("{base_url}/api/weights/download"))
        .json(&DownloadHubWeightRequest {
            repo: "custom/Demo-3B-GGUF".to_string(),
            display_name: Some("Demo 3B".to_string()),
            files: vec!["../escape.gguf".to_string()],
            size_bytes: 10,
            quantization: Some("Q4_K_M".to_string()),
            license: None,
        })
        .send()
        .await
        .unwrap();
    assert_eq!(bad_download.status(), StatusCode::BAD_REQUEST);

    // Valid custom download succeeds, finishes, loads into engine, and persists active_weight_id.
    let started: WeightsResponse = client
        .post(format!("{base_url}/api/weights/download"))
        .json(&DownloadHubWeightRequest {
            repo: "custom/Demo-3B-GGUF".to_string(),
            display_name: Some("Demo 3B".to_string()),
            files: target.files.clone(),
            size_bytes: target.size_bytes,
            quantization: Some(target.quantization.clone()),
            license: Some("apache-2.0".to_string()),
        })
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(started.weights.iter().any(|w| w.id == target.weight_id));

    tokio::time::timeout(std::time::Duration::from_secs(3), async {
        loop {
            let snap: WeightsResponse = client
                .get(format!("{base_url}/api/weights"))
                .send()
                .await
                .unwrap()
                .json()
                .await
                .unwrap();
            if snap.weights.iter().any(|w| {
                w.id == target.weight_id
                    && matches!(w.download, WeightDownloadState::Downloaded { .. })
            }) {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("custom API download should finish");

    let loaded: WeightsResponse = client
        .post(format!("{base_url}/api/weights/{}/load", target.weight_id))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(loaded.weights.iter().any(|w| w.id == target.weight_id && w.active));

    // Fresh server restart with empty built-in catalog auto-restores the custom GGUF weight.
    let restored_engine = Arc::new(MockEngine::unloaded());
    let restarted_store = Arc::new(
        WeightStore::new(weights_dir.path().to_path_buf(), vec![]).with_endpoint(Some(mock_hf)),
    );
    let (_router, restore_task) = ApiServer::build_with_restore(
        ApiConfig::new()
            .with_data_dir(data_dir.path().to_path_buf())
            .with_weights(restarted_store)
            .with_engine(Arc::clone(&restored_engine) as Arc<dyn InferenceEngine>),
    )
    .await
    .unwrap();
    restore_task.await;
    assert_eq!(restored_engine.status().status, EngineStatus::Ready);
}
