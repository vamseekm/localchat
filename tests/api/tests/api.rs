use std::convert::Infallible;
use std::future::Future;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::Path;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};
use std::time::Duration;

use anyhow::Result;
use api::{ApiConfig, ApiServer};
use axum::{
    Router,
    extract::ConnectInfo,
    http::{StatusCode, header},
    middleware,
    routing::{get, head},
};
use futures::StreamExt;
use futures::channel::mpsc::{self, UnboundedReceiver};
use inference::{ActivityGuard, BoxFuture, InferenceEngine, UnloadError, WeightsTarget};
use protocol::{
    CONVERSATION_SEARCH_MAX_QUERY_CHARS, ChatMessage, ChatRequest, ContextUsage, Conversation,
    ConversationSearchMatchKind, ConversationSearchResponse, ConversationSummary,
    CreateConversationRequest, CreateMcpServerRequest, CreatePromptPresetRequest,
    DownloadHubVisionRequest, DownloadHubWeightRequest, EditConversationMessageRequest,
    EngineStatus, ForkConversationRequest, GenerationParams, HealthResponse, HostMemory,
    HubWeightFilesResponse, HubWeightSearchResponse, InferenceEvent, InferenceMessage,
    KvCacheQuant, LinkLocalWeightRequest, MCP_CALL_CLOSE_TAG, MCP_CALL_OPEN_TAG, McpCallRecord,
    McpCallStatus, McpEnvPatch, McpServerStatus, McpServerView, MemoryFitLevel, MemoryKind,
    OpenAiChatCompletionChunk, OpenAiChatCompletionResponse, OpenAiErrorResponse,
    OpenAiModelListResponse, OpenAiModelObject, PYTHON_TOOL_NAME, PromptPreset, PythonRunRecord,
    RegenerateReplyRequest, ResearchPhase, ResearchStatus, Role, SandboxRunStatus,
    SendConversationMessageRequest, Settings, SettingsPatch, StreamEvent, ToolCall, ToolDefinition,
    UpdateConversationRequest, UpdateMcpServerRequest, UpdatePromptPresetRequest,
    WEB_SEARCH_TOOL_NAME, WebSource, WeightDownloadState, WeightHealthResponse, WeightSource,
    WeightsFormat, WeightsResponse, sse::decode_sse_data_line,
};
use research::{ResearchClient, ResearchError, TransportFuture, TransportResponse, WebTransport};
use sandbox::MontySandbox;
use storage::Storage;
use tokio::net::TcpListener;
use tools::{
    McpManager, PythonTool, Tool, ToolContext, ToolError, ToolFuture, ToolOutput, ToolRegistry,
};
use weights::{CatalogVariant, CatalogWeight, WeightStore};

fn python_only_registry() -> Arc<ToolRegistry> {
    let mut registry = ToolRegistry::new();
    registry.register(Arc::new(PythonTool::new(Arc::new(MontySandbox::new()))));
    Arc::new(registry)
}

fn pre_token_status_registry() -> Arc<ToolRegistry> {
    struct DraftSourceSearchTool;
    impl Tool for DraftSourceSearchTool {
        fn definition(&self) -> ToolDefinition {
            ToolDefinition {
                name: WEB_SEARCH_TOOL_NAME.to_string(),
                description: "Emits research status and one draft source.".to_string(),
                parameters_json:
                    r#"{"type":"object","properties":{"query":{"type":"string"}},"required":["query"]}"#
                        .to_string(),
            }
        }
        fn name(&self) -> &str {
            WEB_SEARCH_TOOL_NAME
        }
        fn execute<'a>(
            &'a self,
            _arguments_json: &'a str,
            ctx: &'a mut ToolContext,
            status_tx: &'a mpsc::UnboundedSender<StreamEvent>,
        ) -> ToolFuture<'a, Result<ToolOutput, ToolError>> {
            Box::pin(async move {
                let _ = status_tx.unbounded_send(StreamEvent::ResearchStatus(ResearchStatus {
                    phase: ResearchPhase::Searching,
                    detail: "waiting for tokens".to_string(),
                }));
                ctx.register_source(WebSource {
                    title: "Draft Source".to_string(),
                    url: "https://example.com/draft".to_string(),
                    snippet: None,
                });
                Ok(ToolOutput {
                    model_content: "[1] Draft Source".to_string(),
                    stream_token: None,
                })
            })
        }
    }
    let mut registry = ToolRegistry::new();
    registry.register(Arc::new(DraftSourceSearchTool));
    Arc::new(registry)
}

const COMMIT_SHA: &str = "0123456789abcdef0123456789abcdef01234567";

async fn spawn_router(router: Router) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(
            listener,
            router.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await
        .unwrap();
    });
    format!("http://{addr}")
}

struct TestApi {
    base_url: String,
    client: reqwest::Client,
}

impl TestApi {
    async fn spawn(config: ApiConfig) -> Self {
        let router = ApiServer::build(config).await;
        Self {
            base_url: spawn_router(router).await,
            client: reqwest::Client::new(),
        }
    }

    fn url(&self, path: &str) -> String {
        format!("{}{path}", self.base_url)
    }

    async fn get(&self, path: &str) -> reqwest::Response {
        self.client.get(self.url(path)).send().await.unwrap()
    }

    async fn post(&self, path: &str) -> reqwest::Response {
        self.client.post(self.url(path)).send().await.unwrap()
    }

    async fn delete(&self, path: &str) -> reqwest::Response {
        self.client.delete(self.url(path)).send().await.unwrap()
    }

    async fn get_status(&self, path: &str) -> StatusCode {
        self.get(path).await.status()
    }

    async fn post_status(&self, path: &str) -> StatusCode {
        self.post(path).await.status()
    }

    async fn delete_status(&self, path: &str) -> StatusCode {
        self.delete(path).await.status()
    }

    async fn send_json(
        &self,
        method: reqwest::Method,
        path: &str,
        body: Vec<u8>,
    ) -> reqwest::Response {
        self.client
            .request(method, self.url(path))
            .header(header::CONTENT_TYPE, "application/json")
            .body(body)
            .send()
            .await
            .unwrap()
    }

    async fn post_sse_bytes(&self, path: &str, body: Vec<u8>) -> Vec<StreamEvent> {
        let resp = self.send_json(reqwest::Method::POST, path, body).await;
        assert_eq!(resp.status(), StatusCode::OK);
        resp.text()
            .await
            .unwrap()
            .lines()
            .filter_map(|line| decode_sse_data_line(line).unwrap())
            .collect()
    }
}

macro_rules! json_ok {
    ($resp:expr) => {{
        let resp = $resp;
        assert_eq!(resp.status(), StatusCode::OK);
        resp.json().await.unwrap()
    }};
}

macro_rules! get_json {
    ($api:expr, $path:expr) => {
        json_ok!($api.get($path).await)
    };
}

macro_rules! post_ok_json {
    ($api:expr, $path:expr) => {
        json_ok!($api.post($path).await)
    };
}

macro_rules! post_json_resp {
    ($api:expr, $path:expr, $body:expr) => {
        $api.send_json(
            reqwest::Method::POST,
            $path,
            serde_json::to_vec($body).unwrap(),
        )
        .await
    };
}

macro_rules! post_json {
    ($api:expr, $path:expr, $body:expr) => {
        json_ok!(post_json_resp!($api, $path, $body))
    };
}

macro_rules! post_sse {
    ($api:expr, $path:expr, $body:expr) => {
        $api.post_sse_bytes($path, serde_json::to_vec($body).unwrap())
            .await
    };
}

macro_rules! patch_json_resp {
    ($api:expr, $path:expr, $body:expr) => {
        $api.send_json(
            reqwest::Method::PATCH,
            $path,
            serde_json::to_vec($body).unwrap(),
        )
        .await
    };
}

macro_rules! patch_json {
    ($api:expr, $path:expr, $body:expr) => {
        json_ok!(patch_json_resp!($api, $path, $body))
    };
}

fn mock_reply_events() -> Vec<StreamEvent> {
    vec![
        StreamEvent::Token("In-process".to_string()),
        StreamEvent::Token(" reply".to_string()),
        StreamEvent::Done,
    ]
}

fn user_chat(content: &str) -> ChatRequest {
    ChatRequest {
        messages: vec![ChatMessage {
            role: Role::User,
            content: content.to_string(),
        }],
    }
}

fn hf_headers(len: usize, etag: &str) -> [(header::HeaderName, String); 3] {
    [
        (header::CONTENT_LENGTH, len.to_string()),
        (header::ETAG, format!("\"{etag}\"")),
        (
            header::HeaderName::from_static("x-repo-commit"),
            COMMIT_SHA.to_string(),
        ),
    ]
}

fn test_weight(id: &str, name: &str, repo: &str, file: &str, size_bytes: u64) -> CatalogWeight {
    CatalogWeight {
        id: id.to_string(),
        name: name.to_string(),
        format: WeightsFormat::Gguf,
        parameters: "0.8B".to_string(),
        license: "Apache 2.0".to_string(),
        variants: vec![CatalogVariant {
            id: id.to_string(),
            quantization: "Q4_K_M".to_string(),
            repo: repo.to_string(),
            files: vec![file.to_string()],
            size_bytes,
        }],
    }
}

fn seed_cached_weight(
    weights_dir: &Path,
    repo_slug: &str,
    blob_name: &str,
    file_name: &str,
    bytes: &[u8],
) {
    let repo_dir = weights_dir.join(format!("models--{repo_slug}"));
    let snapshot_file = repo_dir.join("snapshots").join(COMMIT_SHA).join(file_name);
    std::fs::create_dir_all(repo_dir.join("blobs")).unwrap();
    std::fs::create_dir_all(repo_dir.join("refs")).unwrap();
    std::fs::create_dir_all(snapshot_file.parent().unwrap()).unwrap();
    std::fs::write(repo_dir.join("blobs").join(blob_name), bytes).unwrap();
    std::fs::write(repo_dir.join("refs").join("main"), COMMIT_SHA).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(format!("../../blobs/{blob_name}"), &snapshot_file).unwrap();
    #[cfg(windows)]
    std::fs::copy(repo_dir.join("blobs").join(blob_name), &snapshot_file).unwrap();
}

async fn wait_until<F, Fut>(timeout_secs: u64, msg: &str, mut cond: F)
where
    F: FnMut() -> Fut,
    Fut: Future<Output = bool>,
{
    tokio::time::timeout(Duration::from_secs(timeout_secs), async {
        while !cond().await {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect(msg);
}

async fn run_restore(config: ApiConfig) -> WeightHealthResponse {
    let engine = Arc::new(MockEngine::unloaded());
    let (_router, restore_task) = ApiServer::build_with_restore(
        config.with_engine(Arc::clone(&engine) as Arc<dyn InferenceEngine>),
    )
    .await
    .unwrap();
    restore_task.await;
    engine.status()
}

struct MockEngine {
    status: Mutex<WeightHealthResponse>,
    stream_forever: bool,
    cancelled: Arc<AtomicBool>,
    last_params: Arc<Mutex<Option<GenerationParams>>>,
    active_leases: Arc<AtomicUsize>,
    idle_unloaded: Arc<AtomicBool>,
    idle_updates: Arc<Mutex<Vec<Option<Duration>>>>,
    load_calls: Arc<AtomicUsize>,
}

impl MockEngine {
    fn with_status(status: WeightHealthResponse) -> Self {
        Self {
            status: Mutex::new(status),
            stream_forever: false,
            cancelled: Arc::new(AtomicBool::new(false)),
            last_params: Arc::new(Mutex::new(None)),
            active_leases: Arc::new(AtomicUsize::new(0)),
            idle_unloaded: Arc::new(AtomicBool::new(false)),
            idle_updates: Arc::new(Mutex::new(Vec::new())),
            load_calls: Arc::new(AtomicUsize::new(0)),
        }
    }

    fn ready(name: &str) -> Self {
        Self::with_status(WeightHealthResponse {
            status: EngineStatus::Ready,
            weights_name: name.to_string(),
            error: None,
            max_context_length: Some(32_768),
            supports_vision: false,
        })
    }

    fn unloaded() -> Self {
        Self::with_status(WeightHealthResponse {
            status: EngineStatus::Unloaded,
            weights_name: "No weights loaded".to_string(),
            error: Some("Download weights on the Weights page to run locally.".to_string()),
            max_context_length: None,
            supports_vision: false,
        })
    }

    fn with_capture(mut self, last_params: Arc<Mutex<Option<GenerationParams>>>) -> Self {
        self.last_params = last_params;
        self
    }

    fn infinite_stream(cancelled: Arc<AtomicBool>) -> Self {
        let mut engine = Self::ready("stream.gguf");
        engine.stream_forever = true;
        engine.cancelled = cancelled;
        engine
    }

    fn simulate_idle_unload(&self) {
        *self.status.lock().unwrap() = WeightHealthResponse {
            status: EngineStatus::Unloaded,
            weights_name: "No weights loaded".to_string(),
            error: Some("Download weights on the Weights page to run locally.".to_string()),
            max_context_length: None,
            supports_vision: false,
        };
        self.idle_unloaded.store(true, Ordering::SeqCst);
    }

    fn idle_updates(&self) -> Vec<Option<Duration>> {
        self.idle_updates.lock().unwrap().clone()
    }

    fn load_call_count(&self) -> usize {
        self.load_calls.load(Ordering::SeqCst)
    }
}

impl InferenceEngine for MockEngine {
    fn status(&self) -> WeightHealthResponse {
        self.status.lock().unwrap().clone()
    }

    fn load_weights(&self, target: WeightsTarget) -> BoxFuture<'_, Result<String>> {
        Box::pin(async move {
            self.load_calls.fetch_add(1, Ordering::SeqCst);
            let name = target.name;
            let supports_vision = target.mmproj_path.is_some();
            *self.status.lock().unwrap() = WeightHealthResponse {
                status: EngineStatus::Ready,
                weights_name: name.clone(),
                error: None,
                max_context_length: Some(32_768),
                supports_vision,
            };
            self.idle_unloaded.store(false, Ordering::SeqCst);
            Ok(name)
        })
    }

    fn unload_weights(&self) -> BoxFuture<'_, Result<(), UnloadError>> {
        Box::pin(async move {
            let mut status = self.status.lock().unwrap();
            if status.status == EngineStatus::Loading {
                return Err(UnloadError::Loading);
            }
            if self.active_leases.load(Ordering::SeqCst) > 0 {
                return Err(UnloadError::Busy);
            }
            *status = WeightHealthResponse {
                status: EngineStatus::Unloaded,
                weights_name: "No weights loaded".to_string(),
                error: Some("Download weights on the Weights page to run locally.".to_string()),
                max_context_length: None,
                supports_vision: false,
            };
            self.idle_unloaded.store(false, Ordering::SeqCst);
            Ok(())
        })
    }

    fn acquire_activity_guard(&self) -> ActivityGuard {
        self.active_leases.fetch_add(1, Ordering::SeqCst);
        let leases = Arc::clone(&self.active_leases);
        ActivityGuard::on_release(move || {
            leases.fetch_sub(1, Ordering::SeqCst);
        })
    }

    fn set_idle_unload(&self, timeout: Option<Duration>) {
        self.idle_updates.lock().unwrap().push(timeout);
    }

    fn was_idle_unloaded(&self) -> bool {
        self.idle_unloaded.load(Ordering::SeqCst)
    }

    fn stream_chat(
        &self,
        _messages: Vec<InferenceMessage>,
        params: GenerationParams,
    ) -> Result<UnboundedReceiver<InferenceEvent>, String> {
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
                    if tx.is_closed()
                        || tx
                            .unbounded_send(InferenceEvent::Token(format!("tok{idx}")))
                            .is_err()
                    {
                        cancelled.store(true, Ordering::SeqCst);
                        break;
                    }
                    idx += 1;
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            });
        } else {
            tokio::spawn(async move {
                let _ = tx.unbounded_send(InferenceEvent::Token("In-process".to_string()));
                let _ = tx.unbounded_send(InferenceEvent::Token(" reply".to_string()));
                let _ = tx.unbounded_send(InferenceEvent::Done);
            });
        }
        Ok(rx)
    }
}

#[tokio::test]
async fn health_endpoint_reports_server_ok_and_weights_status_reflects_engine() {
    let api = TestApi::spawn(
        ApiConfig::new().with_engine(Arc::new(MockEngine::ready("local-weights.gguf"))),
    )
    .await;

    let server_health: HealthResponse = get_json!(api, "/api/health");
    assert_eq!(server_health, HealthResponse::ok());

    let res: WeightHealthResponse = get_json!(api, "/api/weights/status");
    assert_eq!(
        res,
        WeightHealthResponse {
            status: EngineStatus::Ready,
            weights_name: "local-weights.gguf".to_string(),
            error: None,
            max_context_length: Some(32_768),
            supports_vision: false,
        }
    );

    let loading_engine = Arc::new(MockEngine::with_status(WeightHealthResponse {
        status: EngineStatus::Loading,
        weights_name: "local-weights.gguf".to_string(),
        error: Some("Loading weights...".to_string()),
        max_context_length: None,
        supports_vision: false,
    }));
    let loading_api = TestApi::spawn(ApiConfig::new().with_engine(loading_engine)).await;
    let loading_res: WeightHealthResponse = get_json!(loading_api, "/api/weights/status");
    assert_eq!(loading_res.status, EngineStatus::Loading);
    assert_eq!(loading_res.error.as_deref(), Some("Loading weights..."));
}

#[tokio::test]
async fn chat_endpoint_rejects_empty_and_streams_sse_tokens() {
    let api = TestApi::spawn(
        ApiConfig::new().with_engine(Arc::new(MockEngine::ready("local-weights.gguf"))),
    )
    .await;

    let bad_resp = post_json_resp!(api, "/api/chat", &ChatRequest { messages: vec![] });
    assert_eq!(bad_resp.status(), StatusCode::BAD_REQUEST);

    let events = post_sse!(api, "/api/chat", &user_chat("Say hello"));
    assert_eq!(events, mock_reply_events());
}

#[tokio::test]
async fn chat_endpoint_cancels_generation_when_client_disconnects() {
    let cancelled = Arc::new(AtomicBool::new(false));
    let engine = Arc::new(MockEngine::infinite_stream(Arc::clone(&cancelled)));
    let api = TestApi::spawn(ApiConfig::new().with_engine(engine)).await;

    let resp = post_json_resp!(api, "/api/chat", &user_chat("Stream forever"));
    let mut bytes = resp.bytes_stream();
    let first = bytes.next().await.unwrap().unwrap();
    assert!(!first.is_empty());
    drop(bytes);

    wait_until(
        2,
        "in-process generation should cancel when client disconnects",
        || async { cancelled.load(Ordering::SeqCst) },
    )
    .await;
}

#[tokio::test]
async fn unloaded_weights_reports_not_ready_and_chat_error() {
    let api = TestApi::spawn(ApiConfig::new()).await;

    let health: WeightHealthResponse = get_json!(api, "/api/weights/status");
    assert_eq!(health.status, EngineStatus::Unloaded);
    assert_eq!(health.weights_name, "No weights loaded");
    assert!(
        health
            .error
            .as_deref()
            .unwrap_or("")
            .contains("Weights page")
    );

    let events = post_sse!(api, "/api/chat", &user_chat("Hello"));
    assert!(matches!(
        events.as_slice(),
        [StreamEvent::Error(msg)] if msg.contains("Weights page")
    ));
}

#[tokio::test]
async fn weights_endpoint_lists_qwen_catalog_and_downloads_cancels_and_deletes() {
    let weights_dir = tempfile::tempdir().unwrap();
    let stale_dir = weights_dir.path().join("models--test--fast").join("blobs");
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
                    async move { (hf_headers(body.len(), "fast-etag-sha"), body) }
                }),
            )
            .route(
                "/test/slow/resolve/main/slow.gguf",
                head(|| async { hf_headers(51_200, "slow-etag-sha") }).get(|| async {
                    let stream = futures::stream::unfold(0usize, |i| async move {
                        tokio::time::sleep(Duration::from_millis(40)).await;
                        (i < 200).then(|| (Ok::<Vec<u8>, Infallible>(vec![b'x'; 256]), i + 1))
                    });
                    (
                        hf_headers(51_200, "slow-etag-sha"),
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
        test_weight(
            "fast-weights",
            "Fast Test",
            "test/fast",
            "fast.gguf",
            payload.len() as u64,
        ),
        test_weight(
            "slow-weights",
            "Slow Test",
            "test/slow",
            "slow.gguf",
            51_200,
        ),
        test_weight("fail-weights", "Fail Test", "test/fail", "fail.gguf", 1024),
    ];

    let store = Arc::new(
        WeightStore::new(weights_dir.path().to_path_buf(), catalog).with_endpoint(Some(mock_hf)),
    );
    let api = TestApi::spawn(ApiConfig::new().with_weights(store)).await;

    let defaults = CatalogWeight::defaults();
    assert_eq!(defaults.len(), 2);
    assert_eq!(defaults[0].id, "qwen3.5-0.8b");
    assert_eq!(defaults[0].name, "Qwen3.5 0.8B");
    assert_eq!(defaults[0].format, WeightsFormat::Gguf);
    assert_eq!(defaults[0].variants.len(), 2);
    assert_eq!(defaults[0].variants[0].id, "qwen3.5-0.8b-gguf-q4_k_m");
    assert_eq!(defaults[0].variants[0].quantization, "Q4_K_M");
    assert_eq!(defaults[0].variants[1].id, "qwen3.5-0.8b-gguf-q8_0");
    assert_eq!(defaults[0].variants[1].quantization, "Q8_0");
    assert_eq!(defaults[1].id, "qwen4-35b-a3b");
    assert_eq!(defaults[1].name, "Qwen4 35B A3B");
    assert_eq!(defaults[1].format, WeightsFormat::Gguf);
    assert_eq!(defaults[1].variants.len(), 2);
    assert_eq!(defaults[1].variants[0].id, "qwen4-35b-a3b-gguf-q4_k");
    assert_eq!(defaults[1].variants[0].quantization, "Q4_K");
    assert_eq!(defaults[1].variants[1].id, "qwen4-35b-a3b-gguf-q8_0");
    assert_eq!(defaults[1].variants[1].quantization, "Q8_0");

    assert!(!stale_incomplete.exists());
    let initial: WeightsResponse = get_json!(api, "/api/weights");
    assert_eq!(initial.weights.len(), 3);
    assert_eq!(
        initial.weights[0].variants[0].download,
        WeightDownloadState::NotDownloaded
    );

    assert_eq!(
        api.post_status("/api/weights/fast-weights/download").await,
        StatusCode::OK
    );

    let expected_len = payload.len() as u64;
    wait_until(3, "fast-weights should finish downloading", || async {
        let list: WeightsResponse = get_json!(api, "/api/weights");
        matches!(
            list.weights[0].variants[0].download,
            WeightDownloadState::Downloaded { size_bytes } if size_bytes == expected_len
        )
    })
    .await;
    let cached_snapshot = weights_dir
        .path()
        .join("models--test--fast")
        .join("snapshots")
        .join(COMMIT_SHA)
        .join("fast.gguf");
    assert_eq!(std::fs::read(&cached_snapshot).unwrap(), payload);

    let after_del: WeightsResponse = json_ok!(api.delete("/api/weights/fast-weights").await);
    assert_eq!(
        after_del.weights[0].variants[0].download,
        WeightDownloadState::NotDownloaded
    );
    assert!(!cached_snapshot.exists());

    assert_eq!(
        api.post_status("/api/weights/slow-weights/download").await,
        StatusCode::OK
    );
    tokio::time::sleep(Duration::from_millis(120)).await;
    let slow_blobs = weights_dir.path().join("models--test--slow").join("blobs");
    std::fs::create_dir_all(&slow_blobs).unwrap();
    let paused_blob = slow_blobs.join("slow-pause-etag.incomplete");
    let paused_sidecar = slow_blobs.join("slow-pause-etag.incomplete.resume");
    std::fs::write(&paused_blob, vec![0u8; 4096]).unwrap();
    std::fs::write(
        &paused_sidecar,
        r#"{"filename":"slow.gguf","file_size":4096,"ranges":[[0,1024]]}"#,
    )
    .unwrap();
    let after_pause: WeightsResponse = post_ok_json!(api, "/api/weights/slow-weights/pause");
    assert_eq!(
        after_pause.weights[1].variants[0].download,
        WeightDownloadState::Paused {
            downloaded_bytes: 1024,
            total_bytes: Some(4096),
        }
    );
    assert!(paused_blob.exists());
    assert!(paused_sidecar.exists());
    assert_eq!(
        api.post_status("/api/weights/does-not-exist/pause").await,
        StatusCode::NOT_FOUND
    );

    let after_cancel: WeightsResponse = post_ok_json!(api, "/api/weights/slow-weights/cancel");
    assert_eq!(
        after_cancel.weights[1].variants[0].download,
        WeightDownloadState::NotDownloaded
    );
    assert!(!paused_blob.exists());
    assert!(!paused_sidecar.exists());

    assert_eq!(
        api.post_status("/api/weights/fail-weights/download").await,
        StatusCode::OK
    );
    wait_until(3, "fail-weights should report Failed", || async {
        let list: WeightsResponse = get_json!(api, "/api/weights");
        matches!(
            list.weights[2].variants[0].download,
            WeightDownloadState::Failed { .. }
        )
    })
    .await;

    assert_eq!(
        api.post_status("/api/weights/fast-weights/load").await,
        StatusCode::CONFLICT
    );
}

#[tokio::test]
async fn load_weights_activates_in_process_engine_and_streams_chat() {
    let weights_dir = tempfile::tempdir().unwrap();
    seed_cached_weight(
        weights_dir.path(),
        "test--ready",
        "ready-etag",
        "ready.gguf",
        b"gguf-bytes",
    );
    seed_cached_weight(
        weights_dir.path(),
        "test--ready-alt",
        "alt-etag",
        "ready-alt.gguf",
        b"gguf-alt-bytes",
    );

    let catalog = vec![
        test_weight(
            "ready-weights",
            "Ready Test (GGUF)",
            "test/ready",
            "ready.gguf",
            10,
        ),
        test_weight(
            "ready-alt",
            "Ready Alt (GGUF)",
            "test/ready-alt",
            "ready-alt.gguf",
            14,
        ),
    ];

    let store = Arc::new(WeightStore::new(weights_dir.path().to_path_buf(), catalog));
    let api = TestApi::spawn(
        ApiConfig::new()
            .with_weights(store)
            .with_engine(Arc::new(MockEngine::unloaded())),
    )
    .await;

    let weights: WeightsResponse = post_ok_json!(api, "/api/weights/ready-weights/load");
    assert!(weights.weights[0].variants[0].active);
    assert!(!weights.weights[1].variants[0].active);

    let health: WeightHealthResponse = get_json!(api, "/api/weights/status");
    assert_eq!(health.status, EngineStatus::Ready);
    assert_eq!(health.weights_name, "Ready Test (GGUF) · Q4_K_M");

    let weights: WeightsResponse = post_ok_json!(api, "/api/weights/ready-alt/load");
    assert!(!weights.weights[0].variants[0].active);
    assert!(weights.weights[1].variants[0].active);

    let health: WeightHealthResponse = get_json!(api, "/api/weights/status");
    assert_eq!(health.status, EngineStatus::Ready);
    assert_eq!(health.weights_name, "Ready Alt (GGUF) · Q4_K_M");

    let events = post_sse!(api, "/api/chat", &user_chat("Hi"));
    assert_eq!(events, mock_reply_events());

    assert_eq!(
        api.delete_status("/api/weights/ready-alt").await,
        StatusCode::CONFLICT
    );
}

/// Retrying after the client drops the response recovers the same saved conversation.
#[tokio::test]
async fn keyed_conversation_creation_survives_a_lost_response() {
    let api = TestApi::spawn(ApiConfig::new()).await;
    let path = "/api/conversations";
    let create = || {
        api.client
            .post(api.url(path))
            .header("Idempotency-Key", "1c8eea11599f4609bc60fe8db40d45fb")
    };
    let original = create().send().await.unwrap();
    assert_eq!(original.status(), StatusCode::CREATED);
    drop(original);

    let retry: Conversation = create().send().await.unwrap().json().await.unwrap();
    let list: Vec<ConversationSummary> = get_json!(api, path);
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].id, retry.id);
    let independent: Conversation = api.post(path).await.json().await.unwrap();
    assert_ne!(independent.id, retry.id);
}

#[tokio::test]
async fn settings_and_conversations_endpoints_persist_streamed_and_stopped_replies() {
    let data_dir = tempfile::tempdir().unwrap();
    let captured_params = Arc::new(Mutex::new(None));
    let engine = Arc::new(
        MockEngine::ready("Qwen3.5 0.8B (GGUF)").with_capture(Arc::clone(&captured_params)),
    );
    let api = TestApi::spawn(
        ApiConfig::new()
            .with_data_dir(data_dir.path().to_path_buf())
            .with_engine(engine),
    )
    .await;

    // Update settings and reject invalid ranges.
    let invalid = patch_json_resp!(
        api,
        "/api/settings",
        &SettingsPatch {
            temperature: Some(3.0),
            ..Default::default()
        }
    );
    assert_eq!(invalid.status(), StatusCode::BAD_REQUEST);

    let updated: Settings = patch_json!(
        api,
        "/api/settings",
        &SettingsPatch {
            system_prompt: Some(Some("Answer concisely.".to_string())),
            temperature: Some(0.4),
            top_p: Some(0.85),
            enable_thinking: Some(false),
            ..Default::default()
        }
    );
    assert_eq!(updated.system_prompt.as_deref(), Some("Answer concisely."));
    assert!((updated.temperature - 0.4).abs() < 1e-6);
    assert!((updated.top_p - 0.85).abs() < 1e-6);
    assert!(!updated.enable_thinking);

    // Create conversation, send a streamed turn, and verify persisted history + forwarded params.
    let create_resp = post_json_resp!(
        api,
        "/api/conversations",
        &CreateConversationRequest::default()
    );
    assert_eq!(create_resp.status(), StatusCode::CREATED);
    let created: Conversation = create_resp.json().await.unwrap();
    assert_eq!(created.title, "New chat");

    let msg_path = format!("/api/conversations/{}/messages", created.id);
    let conv_path = format!("/api/conversations/{}", created.id);
    let events = post_sse!(
        api,
        &msg_path,
        &SendConversationMessageRequest {
            content: "Explain SQLite WAL mode".to_string(),
            attachment_ids: Vec::new(),
        }
    );
    assert_eq!(events, mock_reply_events());
    let forwarded = captured_params.lock().unwrap().clone().unwrap();
    assert_eq!(
        forwarded.system_prompt.as_deref(),
        Some("Answer concisely.")
    );
    assert!((forwarded.temperature - 0.4).abs() < 1e-6);
    assert!(!forwarded.enable_thinking);

    let loaded: Conversation = get_json!(api, &conv_path);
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
    let blank_rename = patch_json_resp!(
        api,
        &conv_path,
        &UpdateConversationRequest {
            title: Some("   ".to_string()),
            ..Default::default()
        }
    );
    assert_eq!(blank_rename.status(), StatusCode::BAD_REQUEST);

    let blank_msg = post_json_resp!(
        api,
        &msg_path,
        &SendConversationMessageRequest {
            content: " \t ".to_string(),
            attachment_ids: Vec::new(),
        }
    );
    assert_eq!(blank_msg.status(), StatusCode::BAD_REQUEST);

    let renamed: Conversation = patch_json!(
        api,
        &conv_path,
        &UpdateConversationRequest {
            title: Some("WAL notes".to_string()),
            ..Default::default()
        }
    );
    assert_eq!(renamed.title, "WAL notes");

    let list: Vec<ConversationSummary> = get_json!(api, "/api/conversations");
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].title, "WAL notes");
    assert_eq!(list[0].message_count, 2);

    // Verify early disconnect persists partial assistant tokens.
    let cancelled = Arc::new(AtomicBool::new(false));
    let stream_storage = Arc::new(Storage::in_memory().await.unwrap());
    let stream_api = TestApi::spawn(
        ApiConfig::new()
            .with_storage(Arc::clone(&stream_storage))
            .with_engine(Arc::new(MockEngine::infinite_stream(cancelled)))
            .with_tools(Arc::new(ToolRegistry::new())),
    )
    .await;
    let partial_conv = stream_storage
        .create_conversation(None, None)
        .await
        .unwrap();
    let stream_resp = post_json_resp!(
        stream_api,
        &format!("/api/conversations/{}/messages", partial_conv.id),
        &SendConversationMessageRequest {
            content: "Count forever".to_string(),
            attachment_ids: Vec::new(),
        }
    );
    let mut bytes = stream_resp.bytes_stream();
    let first = bytes.next().await.unwrap().unwrap();
    assert!(!first.is_empty());
    drop(bytes);

    wait_until(
        2,
        "stopped stream should persist partial assistant reply",
        || async {
            let conv = stream_storage
                .get_conversation(&partial_conv.id)
                .await
                .unwrap();
            conv.messages.len() == 2 && conv.messages[1].content.contains("tok0")
        },
    )
    .await;

    // Delete original conversation and verify 404 on subsequent read.
    assert_eq!(api.delete_status(&conv_path).await, StatusCode::NO_CONTENT);
    assert_eq!(api.get_status(&conv_path).await, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn startup_restore_auto_loads_saved_cached_weights_and_ignores_missing_cache() {
    let weights_dir = tempfile::tempdir().unwrap();
    seed_cached_weight(
        weights_dir.path(),
        "test--restore",
        "restore-etag",
        "restore.gguf",
        b"gguf",
    );
    let catalog = vec![test_weight(
        "restore-weights",
        "Restore Test (GGUF)",
        "test/restore",
        "restore.gguf",
        4,
    )];

    let storage = Arc::new(Storage::in_memory().await.unwrap());
    storage
        .set_active_weight_id(Some("restore-weights".to_string()))
        .await
        .unwrap();
    let weights = Arc::new(WeightStore::new(
        weights_dir.path().to_path_buf(),
        catalog.clone(),
    ));
    let restored = run_restore(
        ApiConfig::new()
            .with_storage(Arc::clone(&storage))
            .with_weights(weights),
    )
    .await;
    assert_eq!(restored.status, EngineStatus::Ready);
    assert_eq!(restored.weights_name, "Restore Test (GGUF) · Q4_K_M");

    // Missing cached weights must leave the engine unloaded cleanly without failing.
    let empty_weights_dir = tempfile::tempdir().unwrap();
    let empty_weights = Arc::new(WeightStore::new(
        empty_weights_dir.path().to_path_buf(),
        catalog,
    ));
    let missing = run_restore(
        ApiConfig::new()
            .with_storage(storage)
            .with_weights(empty_weights),
    )
    .await;
    assert_eq!(missing.status, EngineStatus::Unloaded);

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
    let stale = run_restore(
        ApiConfig::new()
            .with_storage(stale_storage)
            .with_weights(stale_weights),
    )
    .await;
    assert_eq!(stale.status, EngineStatus::Unloaded);
}

#[tokio::test]
async fn failed_weight_load_is_not_active_and_can_be_deleted() {
    let weights_dir = tempfile::tempdir().unwrap();
    seed_cached_weight(
        weights_dir.path(),
        "test--broken",
        "broken-blob",
        "broken.gguf",
        b"bad",
    );
    let catalog = vec![test_weight(
        "broken-weights",
        "Broken Test (GGUF)",
        "test/broken",
        "broken.gguf",
        3,
    )];

    // A weight in Loading state is not active in chat yet, and delete must still return 409 Conflict.
    let loading_store = Arc::new(WeightStore::new(
        weights_dir.path().to_path_buf(),
        catalog.clone(),
    ));
    let loading_engine = Arc::new(MockEngine::with_status(WeightHealthResponse {
        status: EngineStatus::Loading,
        weights_name: "Broken Test (GGUF) · Q4_K_M".to_string(),
        error: Some("Loading weights...".to_string()),
        max_context_length: None,
        supports_vision: false,
    }));
    let loading_api = TestApi::spawn(
        ApiConfig::new()
            .with_weights(loading_store)
            .with_engine(loading_engine),
    )
    .await;

    let loading_snap: WeightsResponse = get_json!(loading_api, "/api/weights");
    assert!(!loading_snap.weights[0].variants[0].active);
    assert_eq!(
        loading_api
            .delete_status("/api/weights/broken-weights")
            .await,
        StatusCode::CONFLICT
    );

    // A weight in Failed state must not show as active and must be deletable.
    let failed_store = Arc::new(WeightStore::new(weights_dir.path().to_path_buf(), catalog));
    let failed_engine = Arc::new(MockEngine::with_status(WeightHealthResponse {
        status: EngineStatus::Failed,
        weights_name: "Broken Test (GGUF) · Q4_K_M".to_string(),
        error: Some("failed to load GGUF weights".to_string()),
        max_context_length: None,
        supports_vision: false,
    }));
    let failed_api = TestApi::spawn(
        ApiConfig::new()
            .with_weights(failed_store)
            .with_engine(failed_engine),
    )
    .await;

    let failed_snap: WeightsResponse = get_json!(failed_api, "/api/weights");
    assert!(!failed_snap.weights[0].variants[0].active);

    let after_delete: WeightsResponse =
        json_ok!(failed_api.delete("/api/weights/broken-weights").await);
    assert_eq!(
        after_delete.weights[0].variants[0].download,
        WeightDownloadState::NotDownloaded
    );
}

#[tokio::test]
async fn api_config_last_storage_option_wins() {
    let dir = tempfile::tempdir().unwrap();
    let custom = Arc::new(Storage::in_memory().await.unwrap());
    let created = custom
        .create_conversation(Some("In Memory"), None)
        .await
        .unwrap();

    // Calling with_storage after with_data_dir must use the explicit in-memory storage,
    // and calling with_data_dir after with_storage must switch back to disk.
    let mem_api = TestApi::spawn(
        ApiConfig::new()
            .with_data_dir(dir.path().to_path_buf())
            .with_storage(Arc::clone(&custom)),
    )
    .await;
    let mem_convs: Vec<ConversationSummary> = get_json!(mem_api, "/api/conversations");
    assert_eq!(mem_convs.len(), 1);
    assert_eq!(mem_convs[0].id, created.id);

    let disk_api = TestApi::spawn(
        ApiConfig::new()
            .with_storage(custom)
            .with_data_dir(dir.path().to_path_buf()),
    )
    .await;
    let disk_convs: Vec<ConversationSummary> = get_json!(disk_api, "/api/conversations");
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
                    move || async move { hf_headers(len, "api-demo-etag") }
                })
                .get(move || {
                    let body = payload_for_get.clone();
                    async move { ([(header::CONTENT_LENGTH, body.len().to_string())], body) }
                }),
            ),
    )
    .await;

    let weights_dir = tempfile::tempdir().unwrap();
    let data_dir = tempfile::tempdir().unwrap();
    let host_memory = HostMemory {
        kind: MemoryKind::Unified,
        total_ram_bytes: 36 * 1024 * 1024 * 1024,
        gpu_memory_bytes: Some(27 * 1024 * 1024 * 1024),
        usable_bytes: 27 * 1024 * 1024 * 1024,
    };
    let store = Arc::new(
        WeightStore::new(weights_dir.path().to_path_buf(), vec![])
            .with_endpoint(Some(mock_hf.clone()))
            .with_host_memory(Some(host_memory)),
    );
    let api = TestApi::spawn(
        ApiConfig::new()
            .with_data_dir(data_dir.path().to_path_buf())
            .with_weights(store)
            .with_engine(Arc::new(MockEngine::unloaded())),
    )
    .await;

    // Invalid sort returns 400 Bad Request, while blank query browses GGUF repositories.
    assert_eq!(
        api.get_status("/api/weights/search?q=demo&sort=invalid")
            .await,
        StatusCode::BAD_REQUEST
    );
    let browse: HubWeightSearchResponse = get_json!(api, "/api/weights/search?sort=trending");
    assert_eq!(browse.query, "");
    assert_eq!(browse.results.len(), 1);

    // Valid search with explicit downloads sort returns flat repository entry.
    let search: HubWeightSearchResponse =
        get_json!(api, "/api/weights/search?q=demo&sort=downloads");
    assert_eq!(search.results.len(), 1);
    assert_eq!(search.results[0].name, "Demo-3B");
    assert_eq!(search.results[0].author, "custom");
    assert_eq!(search.results[0].repo, "custom/Demo-3B-GGUF");

    // Inspecting merged repo files returns all non-aux precisions sorted by size plus model card.
    let files: HubWeightFilesResponse = get_json!(
        api,
        "/api/weights/search/files?repos=custom/Demo-3B-GGUF&base_repo=org/Demo-3B"
    );
    let quants: Vec<&str> = files
        .variants
        .iter()
        .map(|v| v.quantization.as_str())
        .collect();
    assert_eq!(quants, vec!["Q4_K_M", "BF16"]);
    assert_eq!(files.auxiliary_files.len(), 1);
    assert_eq!(files.auxiliary_files[0].path, "mmproj-F16.gguf");
    assert_eq!(
        files.auxiliary_files[0].role,
        protocol::HubAuxiliaryRole::Vision
    );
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
    let target_fit = target
        .fit
        .expect("Hub variant should include a memory fit estimate");
    assert_eq!(target_fit.level, MemoryFitLevel::Fits);
    assert_eq!(
        target_fit.estimated_bytes,
        target_fit.weights_bytes + target_fit.kv_overhead_bytes
    );
    assert_eq!(target_fit.budget_bytes, host_memory.usable_bytes);

    let weights_snap: WeightsResponse = get_json!(api, "/api/weights");
    assert_eq!(weights_snap.host_memory, Some(host_memory));

    // Path traversal download request is rejected at HTTP boundary with 400 Bad Request.
    let bad_download = post_json_resp!(
        api,
        "/api/weights/download",
        &DownloadHubWeightRequest {
            repo: "custom/Demo-3B-GGUF".to_string(),
            display_name: Some("Demo 3B".to_string()),
            files: vec!["../escape.gguf".to_string()],
            size_bytes: 10,
            quantization: Some("Q4_K_M".to_string()),
            license: None,
            vision_files: None,
            vision_size_bytes: None,
            vision_quantization: None,
        }
    );
    assert_eq!(bad_download.status(), StatusCode::BAD_REQUEST);

    // Valid custom download succeeds, finishes, loads into engine, and persists active_weight_id.
    let started: WeightsResponse = post_json!(
        api,
        "/api/weights/download",
        &DownloadHubWeightRequest {
            repo: "custom/Demo-3B-GGUF".to_string(),
            display_name: Some("Demo 3B".to_string()),
            files: target.files.clone(),
            size_bytes: target.size_bytes,
            quantization: Some(target.quantization.clone()),
            license: Some("apache-2.0".to_string()),
            vision_files: None,
            vision_size_bytes: None,
            vision_quantization: None,
        }
    );
    assert!(
        started
            .weights
            .iter()
            .flat_map(|m| m.variants.iter())
            .any(|v| v.id == target.weight_id)
    );

    wait_until(3, "custom API download should finish", || async {
        let snap: WeightsResponse = get_json!(api, "/api/weights");
        snap.weights
            .iter()
            .flat_map(|m| m.variants.iter())
            .any(|v| {
                v.id == target.weight_id
                    && matches!(v.download, WeightDownloadState::Downloaded { .. })
            })
    })
    .await;

    let loaded: WeightsResponse =
        post_ok_json!(api, &format!("/api/weights/{}/load", target.weight_id));
    assert_eq!(loaded.host_memory, Some(host_memory));
    let loaded_variant = loaded
        .weights
        .iter()
        .flat_map(|m| m.variants.iter())
        .find(|v| v.id == target.weight_id)
        .expect("loaded variant should appear in /api/weights response");
    assert!(loaded_variant.active);
    assert_eq!(
        loaded_variant.fit.map(|f| f.level),
        Some(MemoryFitLevel::Fits)
    );

    // Fresh server restart with empty built-in catalog auto-restores the custom GGUF weight.
    let restarted_store = Arc::new(
        WeightStore::new(weights_dir.path().to_path_buf(), vec![]).with_endpoint(Some(mock_hf)),
    );
    let restored = run_restore(
        ApiConfig::new()
            .with_data_dir(data_dir.path().to_path_buf())
            .with_weights(restarted_store),
    )
    .await;
    assert_eq!(restored.status, EngineStatus::Ready);
}

#[tokio::test]
async fn conversation_messages_stream_web_research_and_persist_sources() {
    struct MockWebTransport;
    impl WebTransport for MockWebTransport {
        fn get<'a>(
            &'a self,
            url: &'a str,
            _accept: Option<&'a str>,
            _max_bytes: Option<usize>,
        ) -> TransportFuture<'a, Result<TransportResponse, ResearchError>> {
            let url = url.to_string();
            Box::pin(async move {
                if url.starts_with("https://html.duckduckgo.com/html/") {
                    return Ok(TransportResponse {
                        status: 200,
                        final_url: url,
                        content_type: "text/html".to_string(),
                        body: br#"<html><body><div class="result">
                        <a class="result__a" href="https://example.com/rust">Rust Guide</a>
                        <a class="result__snippet">Rust prevents data races.</a>
                        </div></body></html>"#
                            .to_vec(),
                    });
                }
                if url == "https://example.com/rust" {
                    return Ok(TransportResponse {
                        status: 200,
                        final_url: url,
                        content_type: "text/html".to_string(),
                        body: b"<html><head><title>Rust Guide</title></head><body><main><p>Rust prevents data races.</p></main></body></html>"
                            .to_vec(),
                    });
                }
                Ok(TransportResponse {
                    status: 200,
                    final_url: url,
                    content_type: "application/json".to_string(),
                    body: br#"{"query":{"search":[]}}"#.to_vec(),
                })
            })
        }
    }
    let research = Arc::new(ResearchClient::with_transport(Arc::new(MockWebTransport)));

    struct ToolCallingEngine {
        calls: std::sync::atomic::AtomicUsize,
    }
    impl InferenceEngine for ToolCallingEngine {
        fn status(&self) -> WeightHealthResponse {
            WeightHealthResponse {
                status: EngineStatus::Ready,
                weights_name: "Test Weights".to_string(),
                error: None,
                max_context_length: Some(32_768),
                supports_vision: false,
            }
        }
        fn load_weights(&self, _target: WeightsTarget) -> BoxFuture<'_, Result<String>> {
            Box::pin(async { Ok("Test Weights".to_string()) })
        }
        fn unload_weights(&self) -> BoxFuture<'_, Result<(), UnloadError>> {
            Box::pin(async { Ok(()) })
        }
        fn acquire_activity_guard(&self) -> ActivityGuard {
            ActivityGuard::default()
        }
        fn set_idle_unload(&self, _timeout: Option<Duration>) {}
        fn was_idle_unloaded(&self) -> bool {
            false
        }
        fn stream_chat(
            &self,
            _messages: Vec<InferenceMessage>,
            params: GenerationParams,
        ) -> Result<UnboundedReceiver<InferenceEvent>, String> {
            let step = self.calls.fetch_add(1, Ordering::SeqCst);
            let (tx, rx) = mpsc::unbounded();
            match step {
                0 => {
                    assert!(
                        params.tools.iter().any(|t| t.name == WEB_SEARCH_TOOL_NAME),
                        "expected web_search tool in params.tools"
                    );
                    assert!(
                        params.tools.iter().any(|t| t.name == PYTHON_TOOL_NAME),
                        "expected run_python tool in params.tools"
                    );
                    let _ = tx.unbounded_send(InferenceEvent::ToolCalls(vec![ToolCall {
                        id: "call_web".to_string(),
                        name: WEB_SEARCH_TOOL_NAME.to_string(),
                        arguments: r#"{"query":"rust data races"}"#.to_string(),
                    }]));
                }
                1 => {
                    let _ = tx.unbounded_send(InferenceEvent::ToolCalls(vec![ToolCall {
                        id: "call_py".to_string(),
                        name: PYTHON_TOOL_NAME.to_string(),
                        arguments: r#"{"code":"print(6 * 7)"}"#.to_string(),
                    }]));
                }
                _ => {
                    let _ = tx.unbounded_send(InferenceEvent::Token(
                        "Rust prevents data races [1] and 6*7=42.".to_string(),
                    ));
                }
            }
            let _ = tx.unbounded_send(InferenceEvent::Done);
            Ok(rx)
        }
    }

    let storage = Arc::new(Storage::in_memory().await.unwrap());
    assert!(storage.get_settings().await.unwrap().enable_web_search);

    let api = TestApi::spawn(
        ApiConfig::new()
            .with_storage(Arc::clone(&storage))
            .with_engine(Arc::new(ToolCallingEngine {
                calls: std::sync::atomic::AtomicUsize::new(0),
            }))
            .with_tools(Arc::new(ToolRegistry::with_builtins(
                research,
                Arc::new(MontySandbox::new()),
            ))),
    )
    .await;

    let create_resp = post_json_resp!(
        api,
        "/api/conversations",
        &CreateConversationRequest::default()
    );
    assert_eq!(create_resp.status(), StatusCode::CREATED);
    let conv: Conversation = create_resp.json().await.unwrap();
    let events = post_sse!(
        api,
        &format!("/api/conversations/{}/messages", conv.id),
        &SendConversationMessageRequest {
            content: "How does Rust prevent data races and what is 6*7?".to_string(),
            attachment_ids: Vec::new(),
        }
    );

    assert!(events.iter().any(|e| matches!(
        e,
        StreamEvent::ResearchStatus(s) if s.phase == ResearchPhase::Searching
    )));
    assert!(events.iter().any(|e| matches!(
        e,
        StreamEvent::Sources(sources) if sources.iter().any(|s| s.url == "https://example.com/rust")
    )));
    let combined_tokens: String = events
        .iter()
        .filter_map(|e| match e {
            StreamEvent::Token(t) => Some(t.as_str()),
            _ => None,
        })
        .collect();
    assert!(combined_tokens.contains("<python_run>"));
    assert!(combined_tokens.contains("42"));
    assert!(matches!(events.last(), Some(StreamEvent::Done)));

    let reloaded: Conversation = get_json!(api, &format!("/api/conversations/{}", conv.id));
    assert_eq!(reloaded.messages.len(), 2);
    assert!(reloaded.messages[1].content.contains("<python_run>"));
    assert!(
        reloaded.messages[1]
            .content
            .contains("Rust prevents data races [1]")
    );
    assert_eq!(reloaded.messages[1].sources.len(), 1);
    assert_eq!(
        reloaded.messages[1].sources[0].url,
        "https://example.com/rust"
    );
}

struct ScriptedPass {
    tokens: Vec<String>,
    tool_calls: Vec<ToolCall>,
}

struct ScriptedToolEngine {
    passes: Mutex<Vec<ScriptedPass>>,
    seen_messages: Mutex<Vec<Vec<InferenceMessage>>>,
    seen_params: Mutex<Vec<GenerationParams>>,
}

impl ScriptedToolEngine {
    fn new(passes: Vec<ScriptedPass>) -> Self {
        Self {
            passes: Mutex::new(passes),
            seen_messages: Mutex::new(Vec::new()),
            seen_params: Mutex::new(Vec::new()),
        }
    }
}

impl InferenceEngine for ScriptedToolEngine {
    fn status(&self) -> WeightHealthResponse {
        WeightHealthResponse {
            status: EngineStatus::Ready,
            weights_name: "Scripted Tool Engine".to_string(),
            error: None,
            max_context_length: Some(32_768),
            supports_vision: false,
        }
    }

    fn load_weights(&self, target: WeightsTarget) -> BoxFuture<'_, Result<String>> {
        Box::pin(async move { Ok(target.name) })
    }

    fn unload_weights(&self) -> BoxFuture<'_, Result<(), UnloadError>> {
        Box::pin(async { Ok(()) })
    }

    fn acquire_activity_guard(&self) -> ActivityGuard {
        ActivityGuard::default()
    }

    fn set_idle_unload(&self, _timeout: Option<Duration>) {}

    fn was_idle_unloaded(&self) -> bool {
        false
    }

    fn stream_chat(
        &self,
        messages: Vec<InferenceMessage>,
        params: GenerationParams,
    ) -> Result<UnboundedReceiver<InferenceEvent>, String> {
        self.seen_messages.lock().unwrap().push(messages);
        self.seen_params.lock().unwrap().push(params);
        let pass = {
            let mut passes = self.passes.lock().unwrap();
            if passes.is_empty() {
                ScriptedPass {
                    tokens: vec!["Done.".to_string()],
                    tool_calls: Vec::new(),
                }
            } else {
                passes.remove(0)
            }
        };
        let (tx, rx) = mpsc::unbounded();
        for chunk in pass.tokens {
            let _ = tx.unbounded_send(InferenceEvent::Token(chunk));
        }
        if !pass.tool_calls.is_empty() {
            let _ = tx.unbounded_send(InferenceEvent::ToolCalls(pass.tool_calls));
        }
        let _ = tx.unbounded_send(InferenceEvent::Done);
        Ok(rx)
    }
}

#[tokio::test]
async fn sandbox_run_endpoint_validates_and_executes_python() {
    use protocol::{SandboxLanguage, SandboxRunRequest, SandboxRunResponse, SandboxRunStatus};

    let api = TestApi::spawn(ApiConfig::new()).await;

    let bad = post_json_resp!(
        api,
        "/api/sandbox/run",
        &SandboxRunRequest {
            language: SandboxLanguage::Python,
            code: "   ".to_string(),
            timeout_ms: None,
            conversation_id: None,
        }
    );
    assert_eq!(bad.status(), StatusCode::BAD_REQUEST);

    let ok: SandboxRunResponse = post_json!(
        api,
        "/api/sandbox/run",
        &SandboxRunRequest {
            language: SandboxLanguage::Python,
            code: "import math\nprint(math.factorial(6))\n2 ** 16".to_string(),
            timeout_ms: Some(2_000),
            conversation_id: None,
        }
    );
    assert_eq!(ok.status, SandboxRunStatus::Completed);
    assert_eq!(ok.stdout, "720\n");
    assert_eq!(ok.result.as_deref(), Some("65536"));
}

#[tokio::test]
async fn hybrid_python_toggle_controls_automatic_tool_execution_and_persistence() {
    let engine = Arc::new(ScriptedToolEngine::new(vec![
        ScriptedPass {
            tokens: vec!["<think>Let me calculate with Python.</think>".to_string()],
            tool_calls: vec![ToolCall {
                id: String::new(),
                name: PYTHON_TOOL_NAME.to_string(),
                arguments: r#"{"code":"print(6 * 7)\n2 ** 10"}"#.to_string(),
            }],
        },
        ScriptedPass {
            tokens: vec!["The answers are 42 and 1024.".to_string()],
            tool_calls: Vec::new(),
        },
    ]));
    let api = TestApi::spawn(
        ApiConfig::new()
            .with_engine(Arc::clone(&engine) as _)
            .with_tools(python_only_registry()),
    )
    .await;

    // Default setting has enable_python = true.
    let initial: Settings = get_json!(api, "/api/settings");
    assert!(initial.enable_python);

    let conv_resp = post_json_resp!(
        api,
        "/api/conversations",
        &CreateConversationRequest::default()
    );
    assert_eq!(conv_resp.status(), StatusCode::CREATED);
    let conv: Conversation = conv_resp.json().await.unwrap();
    let events = post_sse!(
        api,
        &format!("/api/conversations/{}/messages", conv.id),
        &SendConversationMessageRequest {
            content: "Compute 6*7 and 2**10".to_string(),
            attachment_ids: Vec::new(),
        }
    );
    let combined: String = events
        .iter()
        .filter_map(|ev| match ev {
            StreamEvent::Token(t) => Some(t.as_str()),
            _ => None,
        })
        .collect();
    assert!(combined.contains("<think>Let me calculate with Python.</think>"));
    assert!(combined.contains("<python_run>"));
    assert!(combined.contains("\"stdout\":\"42\\n\""));
    assert!(combined.contains("\"result\":\"1024\""));
    assert!(combined.contains("The answers are 42 and 1024."));
    assert!(matches!(events.last(), Some(StreamEvent::Done)));

    // Verify pass 2 received a native InferenceMessage::Tool turn with real sandbox output.
    {
        let seen = engine.seen_messages.lock().unwrap();
        assert_eq!(seen.len(), 2);
        assert!(matches!(
            seen[1].last(),
            Some(InferenceMessage::Tool { tool_name, content, .. })
                if tool_name == PYTHON_TOOL_NAME && content.contains("42") && content.contains("1024")
        ));
    }

    // Persisted SQLite history keeps the full assistant reply including `<python_run>`.
    let saved: Conversation = get_json!(api, &format!("/api/conversations/{}", conv.id));
    assert_eq!(saved.messages.len(), 2);
    assert!(saved.messages[1].content.contains("<python_run>"));
    assert!(
        saved.messages[1]
            .content
            .contains("The answers are 42 and 1024.")
    );

    // Toggling enable_python off omits run_python from params.tools and prevents tool execution.
    let patched: Settings = json_ok!(patch_json_resp!(
        api,
        "/api/settings",
        &SettingsPatch {
            enable_python: Some(false),
            ..Default::default()
        }
    ));
    assert!(!patched.enable_python);

    let raw_engine = Arc::new(ScriptedToolEngine::new(vec![ScriptedPass {
        tokens: vec!["Plain answer without python.".to_string()],
        tool_calls: Vec::new(),
    }]));
    let api_off = TestApi::spawn(
        ApiConfig::new()
            .with_engine(Arc::clone(&raw_engine) as _)
            .with_tools(python_only_registry()),
    )
    .await;
    let _: Settings = json_ok!(patch_json_resp!(
        api_off,
        "/api/settings",
        &SettingsPatch {
            enable_python: Some(false),
            ..Default::default()
        }
    ));
    let conv_off_resp = post_json_resp!(
        api_off,
        "/api/conversations",
        &CreateConversationRequest::default()
    );
    assert_eq!(conv_off_resp.status(), StatusCode::CREATED);
    let conv_off: Conversation = conv_off_resp.json().await.unwrap();
    let events_off = post_sse!(
        api_off,
        &format!("/api/conversations/{}/messages", conv_off.id),
        &SendConversationMessageRequest {
            content: "Hello".to_string(),
            attachment_ids: Vec::new(),
        }
    );
    let text_off: String = events_off
        .iter()
        .filter_map(|ev| match ev {
            StreamEvent::Token(t) => Some(t.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(text_off, "Plain answer without python.");
    assert_eq!(raw_engine.seen_messages.lock().unwrap().len(), 1);
    assert!(raw_engine.seen_params.lock().unwrap()[0].tools.is_empty());
}

#[tokio::test]
async fn custom_paused_download_reappears_after_server_restart_and_resumes_via_api() {
    let weights_dir = tempfile::tempdir().unwrap();
    let payload = vec![b'P'; 8192];
    let payload_route = payload.clone();
    let mock_hf = spawn_router(Router::new().route(
        "/custom/Resume-Demo-GGUF/resolve/main/Resume-Demo-Q8_0.gguf",
        head(move || async move { hf_headers(8192, "resume-demo-etag") }).get(move || {
            let body = payload_route.clone();
            async move { (hf_headers(body.len(), "resume-demo-etag"), body) }
        }),
    ))
    .await;

    // Seed two paused custom downloads in the HF cache before server startup to simulate a restart.
    let blobs_dir = weights_dir
        .path()
        .join("models--custom--Resume-Demo-GGUF")
        .join("blobs");
    std::fs::create_dir_all(&blobs_dir).unwrap();
    std::fs::write(
        blobs_dir.join("resume-demo-etag.incomplete"),
        vec![0u8; 8192],
    )
    .unwrap();
    std::fs::write(
        blobs_dir.join("resume-demo-etag.incomplete.resume"),
        serde_json::json!({
            "filename": "Resume-Demo-Q8_0.gguf",
            "file_size": 8192,
            "ranges": [[0, 2048]],
            "files": ["Resume-Demo-Q8_0.gguf"],
            "display_name": "Resume Demo",
            "quantization": "Q8_0",
            "total_size_bytes": 8192
        })
        .to_string(),
    )
    .unwrap();
    std::fs::write(
        blobs_dir.join("discard-demo-etag.incomplete"),
        vec![0u8; 4096],
    )
    .unwrap();
    std::fs::write(
        blobs_dir.join("discard-demo-etag.incomplete.resume"),
        serde_json::json!({
            "filename": "Resume-Demo-Q4_K_M.gguf",
            "file_size": 4096,
            "ranges": [[0, 1024]],
            "files": ["Resume-Demo-Q4_K_M.gguf"],
            "display_name": "Resume Demo",
            "quantization": "Q4_K_M",
            "total_size_bytes": 4096
        })
        .to_string(),
    )
    .unwrap();

    // Fresh ApiServer instance discovers both paused custom weights via GET /api/weights.
    let store = Arc::new(
        WeightStore::new(weights_dir.path().to_path_buf(), vec![]).with_endpoint(Some(mock_hf)),
    );
    let api = TestApi::spawn(ApiConfig::new().with_weights(store)).await;

    let initial: WeightsResponse = get_json!(api, "/api/weights");
    assert_eq!(initial.weights.len(), 1);
    assert_eq!(initial.weights[0].name, "Resume Demo");
    assert_eq!(initial.weights[0].variants.len(), 2);

    let q4 = initial.weights[0]
        .variants
        .iter()
        .find(|v| v.quantization == "Q4_K_M")
        .unwrap();
    let q8 = initial.weights[0]
        .variants
        .iter()
        .find(|v| v.quantization == "Q8_0")
        .unwrap();
    assert_eq!(
        q8.download,
        WeightDownloadState::Paused {
            downloaded_bytes: 2048,
            total_bytes: Some(8192),
        }
    );

    // Cancelling Q4_K_M removes only Q4_K_M while keeping Q8_0 paused.
    let after_cancel: WeightsResponse =
        post_ok_json!(api, &format!("/api/weights/{}/cancel", q4.id));
    assert_eq!(after_cancel.weights[0].variants.len(), 1);
    assert_eq!(after_cancel.weights[0].variants[0].id, q8.id);
    assert_eq!(
        after_cancel.weights[0].variants[0].download,
        WeightDownloadState::Paused {
            downloaded_bytes: 2048,
            total_bytes: Some(8192),
        }
    );

    // Resuming Q8_0 via POST /api/weights/{id}/download finishes and transitions to Downloaded.
    assert_eq!(
        api.post_status(&format!("/api/weights/{}/download", q8.id))
            .await,
        StatusCode::OK
    );
    let q8_id = q8.id.clone();
    wait_until(
        3,
        "resumed custom weight should finish downloading",
        || async {
            let list: WeightsResponse = get_json!(api, "/api/weights");
            list.weights
                .iter()
                .flat_map(|m| m.variants.iter())
                .any(|v| {
                    v.id == q8_id
                        && v.download
                            == WeightDownloadState::Downloaded {
                                size_bytes: payload.len() as u64,
                            }
                })
        },
    )
    .await;
}

#[tokio::test]
async fn startup_restore_auto_resumes_persisted_download_queue_end_to_end() {
    let weights_dir = tempfile::tempdir().unwrap();
    let payload_a = vec![b'A'; 4096];
    let payload_b = vec![b'B'; 6144];
    let payload_a_fast = payload_a.clone();
    let payload_b_fast = payload_b.clone();

    // First server instance has a slow mock for A so B queues behind A before simulated restart.
    let slow_hf = spawn_router(
        Router::new()
            .route(
                "/custom/Queue-A-GGUF/resolve/main/Queue-A-Q4_K_M.gguf",
                head(|| async { hf_headers(51_200, "queue-a-etag") }).get(|| async {
                    let stream = futures::stream::unfold(0usize, |i| async move {
                        tokio::time::sleep(Duration::from_millis(40)).await;
                        (i < 200).then(|| (Ok::<Vec<u8>, Infallible>(vec![b'a'; 256]), i + 1))
                    });
                    (
                        hf_headers(51_200, "queue-a-etag"),
                        axum::body::Body::from_stream(stream),
                    )
                }),
            )
            .route(
                "/custom/Queue-B-GGUF/resolve/main/Queue-B-Q8_0.gguf",
                head(|| async { hf_headers(6144, "queue-b-etag") }),
            ),
    )
    .await;

    let store1 = Arc::new(
        WeightStore::new(weights_dir.path().to_path_buf(), vec![]).with_endpoint(Some(slow_hf)),
    );
    let api1 = TestApi::spawn(ApiConfig::new().with_weights(store1)).await;

    let _: WeightsResponse = post_json!(
        api1,
        "/api/weights/download",
        &DownloadHubWeightRequest {
            repo: "custom/Queue-A-GGUF".to_string(),
            display_name: Some("Queue A".to_string()),
            files: vec!["Queue-A-Q4_K_M.gguf".to_string()],
            size_bytes: 51_200,
            quantization: Some("Q4_K_M".to_string()),
            license: None,
            vision_files: None,
            vision_size_bytes: None,
            vision_quantization: None,
        }
    );
    let after_b: WeightsResponse = post_json!(
        api1,
        "/api/weights/download",
        &DownloadHubWeightRequest {
            repo: "custom/Queue-B-GGUF".to_string(),
            display_name: Some("Queue B".to_string()),
            files: vec!["Queue-B-Q8_0.gguf".to_string()],
            size_bytes: payload_b.len() as u64,
            quantization: Some("Q8_0".to_string()),
            license: None,
            vision_files: None,
            vision_size_bytes: None,
            vision_quantization: None,
        }
    );
    let id_a = after_b
        .weights
        .iter()
        .flat_map(|m| m.variants.iter())
        .find(|v| v.repo == "custom/Queue-A-GGUF")
        .unwrap()
        .id
        .clone();
    let b_var = after_b
        .weights
        .iter()
        .flat_map(|m| m.variants.iter())
        .find(|v| v.repo == "custom/Queue-B-GGUF")
        .unwrap();
    let id_b = b_var.id.clone();
    assert_eq!(
        b_var.download,
        WeightDownloadState::Queued {
            position: 1,
            downloaded_bytes: 0,
            total_bytes: Some(payload_b.len() as u64),
        }
    );

    // Restart with a fresh WeightStore + ApiServer::build_with_restore against fast mock endpoints.
    let fast_hf = spawn_router(
        Router::new()
            .route(
                "/custom/Queue-A-GGUF/resolve/main/Queue-A-Q4_K_M.gguf",
                head(move || async move { hf_headers(4096, "queue-a-fast-etag") }).get(move || {
                    let body = payload_a_fast.clone();
                    async move { (hf_headers(body.len(), "queue-a-fast-etag"), body) }
                }),
            )
            .route(
                "/custom/Queue-B-GGUF/resolve/main/Queue-B-Q8_0.gguf",
                head(move || async move { hf_headers(6144, "queue-b-fast-etag") }).get(move || {
                    let body = payload_b_fast.clone();
                    async move { (hf_headers(body.len(), "queue-b-fast-etag"), body) }
                }),
            ),
    )
    .await;

    let store2 = Arc::new(
        WeightStore::new(weights_dir.path().to_path_buf(), vec![]).with_endpoint(Some(fast_hf)),
    );
    let (router2, restore2) = ApiServer::build_with_restore(ApiConfig::new().with_weights(store2))
        .await
        .unwrap();
    tokio::spawn(restore2);
    let api2 = TestApi {
        base_url: spawn_router(router2).await,
        client: reqwest::Client::new(),
    };

    wait_until(
        4,
        "both persisted queued weights should auto-resume and finish",
        || async {
            let list: WeightsResponse = get_json!(api2, "/api/weights");
            let a_done = list
                .weights
                .iter()
                .flat_map(|m| m.variants.iter())
                .any(|v| {
                    v.id == id_a
                        && v.download
                            == WeightDownloadState::Downloaded {
                                size_bytes: payload_a.len() as u64,
                            }
                });
            let b_done = list
                .weights
                .iter()
                .flat_map(|m| m.variants.iter())
                .any(|v| {
                    v.id == id_b
                        && v.download
                            == WeightDownloadState::Downloaded {
                                size_bytes: payload_b.len() as u64,
                            }
                });
            a_done && b_done
        },
    )
    .await;
}

#[tokio::test]
async fn weights_unload_clears_active_preserves_auto_load_and_unblocks_delete() {
    let dir = tempfile::tempdir().unwrap();
    let payload = b"fake-gguf-bytes";
    seed_cached_weight(
        dir.path(),
        "test--small-gguf",
        "small-blob",
        "small.gguf",
        payload,
    );
    let weight = test_weight(
        "small-gguf",
        "Small Test",
        "test/small-gguf",
        "small.gguf",
        payload.len() as u64,
    );
    let weights = Arc::new(WeightStore::new(dir.path().to_path_buf(), vec![weight]));
    let engine = Arc::new(MockEngine::unloaded());
    let storage = Arc::new(Storage::in_memory().await.unwrap());
    let api = TestApi::spawn(
        ApiConfig::new()
            .with_weights(weights)
            .with_engine(engine)
            .with_storage(Arc::clone(&storage)),
    )
    .await;

    // Load weights and verify active state plus delete protection.
    let loaded: WeightsResponse = post_ok_json!(api, "/api/weights/small-gguf/load");
    assert!(loaded.weights[0].variants[0].active);
    assert_eq!(
        api.delete_status("/api/weights/small-gguf").await,
        StatusCode::CONFLICT
    );
    let saved_before: Settings = get_json!(api, "/api/settings");
    assert_eq!(saved_before.active_weight_id.as_deref(), Some("small-gguf"));
    assert!(saved_before.auto_load_last_weights);

    // Unload clears active flag and active_weight_id while keeping auto_load_last_weights enabled.
    let unloaded: WeightsResponse = post_ok_json!(api, "/api/weights/unload");
    assert!(!unloaded.weights[0].variants[0].active);
    let status: WeightHealthResponse = get_json!(api, "/api/weights/status");
    assert_eq!(status.status, EngineStatus::Unloaded);
    let saved_after: Settings = get_json!(api, "/api/settings");
    assert_eq!(saved_after.active_weight_id, None);
    assert!(saved_after.auto_load_last_weights);

    // Repeated unload is idempotent and cached weights can now be deleted.
    assert_eq!(api.post_status("/api/weights/unload").await, StatusCode::OK);
    assert_eq!(
        api.delete_status("/api/weights/small-gguf").await,
        StatusCode::OK
    );
}

#[tokio::test]
async fn weights_unload_returns_conflict_while_streaming_or_loading() {
    // 1. Active chat stream holds ActivityGuard and blocks unload with 409 Conflict until stopped.
    let cancelled = Arc::new(AtomicBool::new(false));
    let engine = Arc::new(MockEngine::infinite_stream(Arc::clone(&cancelled)));
    let api = TestApi::spawn(
        ApiConfig::new().with_engine(Arc::clone(&engine) as Arc<dyn InferenceEngine>),
    )
    .await;

    let mut stream_resp = post_json_resp!(api, "/api/chat", &user_chat("Keep streaming"));
    assert_eq!(stream_resp.status(), StatusCode::OK);
    let first_chunk = stream_resp.chunk().await.unwrap();
    assert!(first_chunk.is_some());

    let busy = api.post("/api/weights/unload").await;
    assert_eq!(busy.status(), StatusCode::CONFLICT);
    assert!(busy.text().await.unwrap().contains("streaming"));

    // Dropping the SSE response ends the stream and releases the activity lease.
    drop(stream_resp);
    wait_until(
        3,
        "cancelled stream should release activity guard",
        || async { cancelled.load(Ordering::SeqCst) },
    )
    .await;
    wait_until(3, "unload should succeed after stream closes", || async {
        api.post_status("/api/weights/unload").await == StatusCode::OK
    })
    .await;

    // 2. Loading weights returns 409 Conflict immediately.
    let loading_engine = Arc::new(MockEngine::with_status(WeightHealthResponse {
        status: EngineStatus::Loading,
        weights_name: "Loading Test".to_string(),
        error: Some("Loading weights...".to_string()),
        max_context_length: None,
        supports_vision: false,
    }));
    let loading_api = TestApi::spawn(ApiConfig::new().with_engine(loading_engine)).await;
    let conflict = loading_api.post("/api/weights/unload").await;
    assert_eq!(conflict.status(), StatusCode::CONFLICT);
    assert!(conflict.text().await.unwrap().contains("loading"));
}

#[tokio::test]
async fn settings_idle_unload_syncs_engine_and_startup_applies_even_when_auto_load_disabled() {
    let dir = tempfile::tempdir().unwrap();
    let db_dir = dir.path().join("data");
    let storage = Arc::new(Storage::open_in_dir(&db_dir).await.unwrap());
    let engine = Arc::new(MockEngine::unloaded());
    let api = TestApi::spawn(
        ApiConfig::new()
            .with_storage(Arc::clone(&storage))
            .with_engine(Arc::clone(&engine) as Arc<dyn InferenceEngine>),
    )
    .await;

    // Setting idle_unload_minutes forwards to the engine; unrelated patches do not reset it.
    let patched: Settings = patch_json!(
        api,
        "/api/settings",
        &SettingsPatch {
            idle_unload_minutes: Some(Some(15)),
            ..Default::default()
        }
    );
    assert_eq!(patched.idle_unload_minutes, Some(15));
    assert_eq!(
        engine.idle_updates(),
        vec![Some(Duration::from_secs(15 * 60))]
    );

    let _: Settings = patch_json!(
        api,
        "/api/settings",
        &SettingsPatch {
            enable_thinking: Some(false),
            ..Default::default()
        }
    );
    assert_eq!(engine.idle_updates().len(), 1);

    // Invalid minutes return 400 Bad Request without touching the engine.
    let invalid = patch_json_resp!(
        api,
        "/api/settings",
        &SettingsPatch {
            idle_unload_minutes: Some(Some(0)),
            ..Default::default()
        }
    );
    assert_eq!(invalid.status(), StatusCode::BAD_REQUEST);
    assert_eq!(engine.idle_updates().len(), 1);

    // Clearing idle_unload_minutes forwards None to the engine.
    let cleared: Settings = patch_json!(
        api,
        "/api/settings",
        &SettingsPatch {
            idle_unload_minutes: Some(None),
            ..Default::default()
        }
    );
    assert_eq!(cleared.idle_unload_minutes, None);
    assert_eq!(
        engine.idle_updates(),
        vec![Some(Duration::from_secs(15 * 60)), None]
    );

    // Persist idle_unload_minutes = 30 with auto_load_last_weights = false and test startup restore.
    let _: Settings = patch_json!(
        api,
        "/api/settings",
        &SettingsPatch {
            auto_load_last_weights: Some(false),
            idle_unload_minutes: Some(Some(30)),
            active_weight_id: Some(Some("small-gguf".to_string())),
            ..Default::default()
        }
    );
    drop(storage);

    let restored_engine = Arc::new(MockEngine::unloaded());
    let (_router, restore) = ApiServer::build_with_restore(
        ApiConfig::new()
            .with_data_dir(db_dir)
            .with_engine(Arc::clone(&restored_engine) as Arc<dyn InferenceEngine>),
    )
    .await
    .unwrap();
    restore.await;
    assert_eq!(restored_engine.status().status, EngineStatus::Unloaded);
    assert_eq!(
        restored_engine.idle_updates(),
        vec![Some(Duration::from_secs(30 * 60))]
    );
}

#[tokio::test]
async fn idle_unloaded_weights_auto_reload_on_next_chat_but_manual_unload_does_not() {
    let dir = tempfile::tempdir().unwrap();
    let payload = b"fake-gguf-bytes";
    seed_cached_weight(
        dir.path(),
        "test--idle-gguf",
        "idle-blob",
        "idle.gguf",
        payload,
    );
    let weight = test_weight(
        "idle-gguf",
        "Idle Reload Model",
        "test/idle-gguf",
        "idle.gguf",
        payload.len() as u64,
    );
    let weights = Arc::new(WeightStore::new(dir.path().to_path_buf(), vec![weight]));
    let engine = Arc::new(MockEngine::unloaded());
    let storage = Arc::new(Storage::in_memory().await.unwrap());
    let api = TestApi::spawn(
        ApiConfig::new()
            .with_weights(weights)
            .with_engine(Arc::clone(&engine) as Arc<dyn InferenceEngine>)
            .with_storage(Arc::clone(&storage)),
    )
    .await;

    // Load weights, then simulate an idle unload (keeps active_weight_id in settings).
    let _: WeightsResponse = post_ok_json!(api, "/api/weights/idle-gguf/load");
    assert_eq!(engine.load_call_count(), 1);
    engine.simulate_idle_unload();
    assert!(engine.was_idle_unloaded());
    assert_eq!(
        storage
            .get_settings()
            .await
            .unwrap()
            .active_weight_id
            .as_deref(),
        Some("idle-gguf")
    );

    // Next conversation turn auto-reloads saved weights, streams reply, and persists weights_name.
    let create_resp = post_json_resp!(
        api,
        "/api/conversations",
        &CreateConversationRequest::default()
    );
    assert_eq!(create_resp.status(), StatusCode::CREATED);
    let conv: Conversation = create_resp.json().await.unwrap();
    let events = post_sse!(
        api,
        &format!("/api/conversations/{}/messages", conv.id),
        &SendConversationMessageRequest {
            content: "Wake up after idle unload".to_string(),
            attachment_ids: Vec::new(),
        }
    );
    assert_eq!(events, mock_reply_events());
    assert_eq!(engine.load_call_count(), 2);
    assert_eq!(engine.status().status, EngineStatus::Ready);
    let reloaded_conv: Conversation = get_json!(api, &format!("/api/conversations/{}", conv.id));
    assert_eq!(
        reloaded_conv.messages[1].weights_name.as_deref(),
        Some("Idle Reload Model · Q4_K_M")
    );

    // Stateless POST /api/chat also auto-reloads after an idle unload.
    engine.simulate_idle_unload();
    let stateless_events = post_sse!(api, "/api/chat", &user_chat("Stateless wake up"));
    assert_eq!(stateless_events, mock_reply_events());
    assert_eq!(engine.load_call_count(), 3);

    // Regenerate also auto-reloads after an idle unload and updates the persisted assistant reply.
    engine.simulate_idle_unload();
    let regen_events = post_sse!(
        api,
        &format!("/api/conversations/{}/regenerate", conv.id),
        &RegenerateReplyRequest {
            expected_message_id: Some(reloaded_conv.messages[1].id),
        }
    );
    assert_eq!(regen_events, mock_reply_events());
    assert_eq!(engine.load_call_count(), 4);
    let after_regen: Conversation = get_json!(api, &format!("/api/conversations/{}", conv.id));
    assert!(after_regen.messages[1].id > reloaded_conv.messages[1].id);
    assert_eq!(
        after_regen.messages[1].weights_name.as_deref(),
        Some("Idle Reload Model · Q4_K_M")
    );

    // Manual unload clears active_weight_id and must NEVER auto-reload on message or regenerate.
    assert_eq!(api.post_status("/api/weights/unload").await, StatusCode::OK);
    let after_manual = post_sse!(
        api,
        &format!("/api/conversations/{}/messages", conv.id),
        &SendConversationMessageRequest {
            content: "Should not auto-reload".to_string(),
            attachment_ids: Vec::new(),
        }
    );
    assert_eq!(engine.load_call_count(), 4);
    assert!(matches!(after_manual.as_slice(), [StreamEvent::Error(_)]));
}

struct CapturingEngine {
    weights_name: Mutex<String>,
    replies: Mutex<Vec<String>>,
    seen_messages: Mutex<Vec<Vec<InferenceMessage>>>,
    seen_params: Mutex<Vec<GenerationParams>>,
}

impl InferenceEngine for CapturingEngine {
    fn status(&self) -> WeightHealthResponse {
        WeightHealthResponse {
            status: EngineStatus::Ready,
            weights_name: self.weights_name.lock().unwrap().clone(),
            error: None,
            max_context_length: Some(32_768),
            supports_vision: false,
        }
    }

    fn load_weights(&self, target: WeightsTarget) -> BoxFuture<'_, Result<String>> {
        Box::pin(async move { Ok(target.name) })
    }

    fn unload_weights(&self) -> BoxFuture<'_, Result<(), UnloadError>> {
        Box::pin(async { Ok(()) })
    }

    fn acquire_activity_guard(&self) -> ActivityGuard {
        ActivityGuard::default()
    }

    fn set_idle_unload(&self, _timeout: Option<Duration>) {}

    fn was_idle_unloaded(&self) -> bool {
        false
    }

    fn stream_chat(
        &self,
        messages: Vec<InferenceMessage>,
        params: GenerationParams,
    ) -> Result<UnboundedReceiver<InferenceEvent>, String> {
        self.seen_messages.lock().unwrap().push(messages);
        self.seen_params.lock().unwrap().push(params);
        let reply = self.replies.lock().unwrap().remove(0);
        let (tx, rx) = mpsc::unbounded();
        let _ = tx.unbounded_send(InferenceEvent::Token(reply));
        let _ = tx.unbounded_send(InferenceEvent::Done);
        Ok(rx)
    }
}

struct PreTokenStatusEngine {
    cancelled: Arc<AtomicBool>,
    pass: AtomicUsize,
}

impl InferenceEngine for PreTokenStatusEngine {
    fn status(&self) -> WeightHealthResponse {
        WeightHealthResponse {
            status: EngineStatus::Ready,
            weights_name: "Research Weights".to_string(),
            error: None,
            max_context_length: Some(32_768),
            supports_vision: false,
        }
    }

    fn load_weights(&self, target: WeightsTarget) -> BoxFuture<'_, Result<String>> {
        Box::pin(async move { Ok(target.name) })
    }

    fn unload_weights(&self) -> BoxFuture<'_, Result<(), UnloadError>> {
        Box::pin(async { Ok(()) })
    }

    fn acquire_activity_guard(&self) -> ActivityGuard {
        ActivityGuard::default()
    }

    fn set_idle_unload(&self, _timeout: Option<Duration>) {}

    fn was_idle_unloaded(&self) -> bool {
        false
    }

    fn stream_chat(
        &self,
        _messages: Vec<InferenceMessage>,
        _params: GenerationParams,
    ) -> Result<UnboundedReceiver<InferenceEvent>, String> {
        let (tx, rx) = mpsc::unbounded();
        let step = self.pass.fetch_add(1, Ordering::SeqCst);
        if step == 0 {
            let _ = tx.unbounded_send(InferenceEvent::ToolCalls(vec![ToolCall {
                id: "draft_call".to_string(),
                name: WEB_SEARCH_TOOL_NAME.to_string(),
                arguments: r#"{"query":"waiting"}"#.to_string(),
            }]));
            let _ = tx.unbounded_send(InferenceEvent::Done);
        } else {
            let cancelled = Arc::clone(&self.cancelled);
            tokio::spawn(async move {
                loop {
                    if tx.is_closed()
                        || tx
                            .unbounded_send(InferenceEvent::Context(ContextUsage {
                                prompt_tokens: 10,
                                output_tokens: 0,
                                context_limit: 8_192,
                                weights_context_limit: 32_768,
                                omitted_messages: 0,
                                hit_output_limit: false,
                            }))
                            .is_err()
                    {
                        cancelled.store(true, Ordering::SeqCst);
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            });
        }
        Ok(rx)
    }
}

struct GatedEngine {
    token_sent: Arc<tokio::sync::Notify>,
    release_done: Arc<tokio::sync::Notify>,
}

impl InferenceEngine for GatedEngine {
    fn status(&self) -> WeightHealthResponse {
        WeightHealthResponse {
            status: EngineStatus::Ready,
            weights_name: "Gated Weights".to_string(),
            error: None,
            max_context_length: Some(32_768),
            supports_vision: false,
        }
    }

    fn load_weights(&self, target: WeightsTarget) -> BoxFuture<'_, Result<String>> {
        Box::pin(async move { Ok(target.name) })
    }

    fn unload_weights(&self) -> BoxFuture<'_, Result<(), UnloadError>> {
        Box::pin(async { Ok(()) })
    }

    fn acquire_activity_guard(&self) -> ActivityGuard {
        ActivityGuard::default()
    }

    fn set_idle_unload(&self, _timeout: Option<Duration>) {}

    fn was_idle_unloaded(&self) -> bool {
        false
    }

    fn stream_chat(
        &self,
        _messages: Vec<InferenceMessage>,
        _params: GenerationParams,
    ) -> Result<UnboundedReceiver<InferenceEvent>, String> {
        let (tx, rx) = mpsc::unbounded();
        let token_sent = Arc::clone(&self.token_sent);
        let release_done = Arc::clone(&self.release_done);
        tokio::spawn(async move {
            let _ = tx.unbounded_send(InferenceEvent::Token("Late draft".to_string()));
            token_sent.notify_one();
            release_done.notified().await;
            let _ = tx.unbounded_send(InferenceEvent::Done);
        });
        Ok(rx)
    }
}

#[tokio::test]
async fn regenerate_endpoint_replaces_reply_validates_inputs_and_applies_updated_settings() {
    let storage = Arc::new(Storage::in_memory().await.unwrap());
    let engine = Arc::new(CapturingEngine {
        weights_name: Mutex::new("First Weights".to_string()),
        replies: Mutex::new(vec![
            "First answer".to_string(),
            "Regenerated answer".to_string(),
            "Third answer".to_string(),
        ]),
        seen_messages: Mutex::new(Vec::new()),
        seen_params: Mutex::new(Vec::new()),
    });
    let api = TestApi::spawn(
        ApiConfig::new()
            .with_storage(Arc::clone(&storage))
            .with_engine(Arc::clone(&engine) as Arc<dyn InferenceEngine>)
            .with_tools(Arc::new(ToolRegistry::new())),
    )
    .await;

    // 404 on unknown conversation.
    assert_eq!(
        api.post_status("/api/conversations/missing/regenerate")
            .await,
        StatusCode::NOT_FOUND
    );

    // 400 on empty conversation and invalid expected_message_id.
    let created_resp = post_json_resp!(
        api,
        "/api/conversations",
        &CreateConversationRequest::default()
    );
    assert_eq!(created_resp.status(), StatusCode::CREATED);
    let created: Conversation = created_resp.json().await.unwrap();
    let regen_path = format!("/api/conversations/{}/regenerate", created.id);
    assert_eq!(api.post_status(&regen_path).await, StatusCode::BAD_REQUEST);
    let bad_id = post_json_resp!(
        api,
        &regen_path,
        &RegenerateReplyRequest {
            expected_message_id: Some(0),
        }
    );
    assert_eq!(bad_id.status(), StatusCode::BAD_REQUEST);

    // 400 when conversation ends with a user message or has an assistant message without a user turn.
    let user_only = storage.create_conversation(None, None).await.unwrap();
    storage
        .append_message(&user_only.id, Role::User, "Unanswered", None, None)
        .await
        .unwrap();
    assert_eq!(
        api.post_status(&format!("/api/conversations/{}/regenerate", user_only.id))
            .await,
        StatusCode::BAD_REQUEST
    );

    let orphan_assistant = storage.create_conversation(None, None).await.unwrap();
    storage
        .append_message(&orphan_assistant.id, Role::Assistant, "Orphan", None, None)
        .await
        .unwrap();
    assert_eq!(
        api.post_status(&format!(
            "/api/conversations/{}/regenerate",
            orphan_assistant.id
        ))
        .await,
        StatusCode::BAD_REQUEST
    );

    // Send an initial turn so the conversation has [user, assistant].
    let initial_events = post_sse!(
        api,
        &format!("/api/conversations/{}/messages", created.id),
        &SendConversationMessageRequest {
            content: "Explain SQLite WAL".to_string(),
            attachment_ids: Vec::new(),
        }
    );
    assert!(matches!(initial_events.last(), Some(StreamEvent::Done)));

    let conv_path = format!("/api/conversations/{}", created.id);
    let before: Conversation = get_json!(api, &conv_path);
    assert_eq!(before.messages.len(), 2);
    let first_reply_id = before.messages[1].id;

    // 409 Conflict when expected_message_id does not match the latest assistant reply.
    let stale_resp = post_json_resp!(
        api,
        &regen_path,
        &RegenerateReplyRequest {
            expected_message_id: Some(first_reply_id + 100),
        }
    );
    assert_eq!(stale_resp.status(), StatusCode::CONFLICT);

    // Update settings and active weights name before regenerating.
    let _: Settings = patch_json!(
        api,
        "/api/settings",
        &SettingsPatch {
            system_prompt: Some(Some("Be brief.".to_string())),
            temperature: Some(0.25),
            enable_thinking: Some(false),
            ..Default::default()
        }
    );
    *engine.weights_name.lock().unwrap() = "Second Weights".to_string();

    // Regenerate with explicit expected_message_id.
    let regen_events = post_sse!(
        api,
        &regen_path,
        &RegenerateReplyRequest {
            expected_message_id: Some(first_reply_id),
        }
    );
    assert_eq!(
        regen_events,
        vec![
            StreamEvent::Token("Regenerated answer".to_string()),
            StreamEvent::Done,
        ]
    );

    // Verify prompt history excluded the superseded assistant reply and forwarded updated settings.
    {
        let seen_msgs = engine.seen_messages.lock().unwrap();
        assert_eq!(seen_msgs.len(), 2);
        assert_eq!(
            seen_msgs[1],
            vec![InferenceMessage::User {
                content: "Explain SQLite WAL".to_string(),
                images: Vec::new(),
            }]
        );
        let seen_params = engine.seen_params.lock().unwrap();
        assert_eq!(seen_params[1].system_prompt.as_deref(), Some("Be brief."));
        assert!((seen_params[1].temperature - 0.25).abs() < 1e-6);
        assert!(!seen_params[1].enable_thinking);
    }

    let after_first_regen: Conversation = get_json!(api, &conv_path);
    assert_eq!(after_first_regen.title, before.title);
    assert_eq!(after_first_regen.messages.len(), 2);
    assert!(after_first_regen.messages[1].id > first_reply_id);
    assert_eq!(after_first_regen.messages[1].content, "Regenerated answer");
    assert_eq!(
        after_first_regen.messages[1].weights_name.as_deref(),
        Some("Second Weights")
    );

    // Old ID is now stale (409 Conflict).
    let replay_stale = post_json_resp!(
        api,
        &regen_path,
        &RegenerateReplyRequest {
            expected_message_id: Some(first_reply_id),
        }
    );
    assert_eq!(replay_stale.status(), StatusCode::CONFLICT);

    // Back-to-back regenerate with no request body succeeds cleanly.
    let bodyless_resp = api.post(&regen_path).await;
    assert_eq!(bodyless_resp.status(), StatusCode::OK);
    let bodyless_events: Vec<StreamEvent> = bodyless_resp
        .text()
        .await
        .unwrap()
        .lines()
        .filter_map(|line| decode_sse_data_line(line).unwrap())
        .collect();
    assert_eq!(
        bodyless_events,
        vec![
            StreamEvent::Token("Third answer".to_string()),
            StreamEvent::Done,
        ]
    );

    let after_second_regen: Conversation = get_json!(api, &conv_path);
    assert_eq!(after_second_regen.messages.len(), 2);
    assert!(after_second_regen.messages[1].id > after_first_regen.messages[1].id);
    assert_eq!(after_second_regen.messages[1].content, "Third answer");

    // Soft-deleted conversation returns 404.
    assert_eq!(api.delete_status(&conv_path).await, StatusCode::NO_CONTENT);
    assert_eq!(api.post_status(&regen_path).await, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn regenerate_preserves_old_reply_on_unloaded_or_pre_token_abort_and_commits_partial_on_post_token_abort()
 {
    // 1. Unloaded weights emits SSE Error and leaves the persisted reply untouched.
    let unloaded_storage = Arc::new(Storage::in_memory().await.unwrap());
    let conv = unloaded_storage
        .create_conversation(Some("Saved chat"), None)
        .await
        .unwrap();
    unloaded_storage
        .append_message(&conv.id, Role::User, "Hello", None, None)
        .await
        .unwrap();
    let original = unloaded_storage
        .append_message(&conv.id, Role::Assistant, "Original reply", None, None)
        .await
        .unwrap();

    let unloaded_api = TestApi::spawn(
        ApiConfig::new()
            .with_storage(Arc::clone(&unloaded_storage))
            .with_engine(Arc::new(MockEngine::unloaded())),
    )
    .await;
    let err_events = post_sse!(
        unloaded_api,
        &format!("/api/conversations/{}/regenerate", conv.id),
        &RegenerateReplyRequest {
            expected_message_id: Some(original.id),
        }
    );
    assert!(matches!(err_events.as_slice(), [StreamEvent::Error(_)]));
    let intact = unloaded_storage.get_conversation(&conv.id).await.unwrap();
    assert_eq!(intact.messages.len(), 2);
    assert_eq!(intact.messages[1], original);

    // 2. Pre-token disconnect (even after ResearchStatus + Sources) leaves the saved reply untouched.
    let pre_cancelled = Arc::new(AtomicBool::new(false));
    let pre_api = TestApi::spawn(
        ApiConfig::new()
            .with_storage(Arc::clone(&unloaded_storage))
            .with_engine(Arc::new(PreTokenStatusEngine {
                cancelled: Arc::clone(&pre_cancelled),
                pass: AtomicUsize::new(0),
            }))
            .with_tools(pre_token_status_registry()),
    )
    .await;
    let pre_resp = post_json_resp!(
        pre_api,
        &format!("/api/conversations/{}/regenerate", conv.id),
        &RegenerateReplyRequest {
            expected_message_id: Some(original.id),
        }
    );
    assert_eq!(pre_resp.status(), StatusCode::OK);
    let mut pre_bytes = pre_resp.bytes_stream();
    let pre_first = pre_bytes.next().await.unwrap().unwrap();
    assert!(!pre_first.is_empty());
    drop(pre_bytes);
    wait_until(
        2,
        "pre-token stream should cancel on disconnect",
        || async { pre_cancelled.load(Ordering::SeqCst) },
    )
    .await;
    tokio::time::sleep(Duration::from_millis(60)).await;
    let after_pre = unloaded_storage.get_conversation(&conv.id).await.unwrap();
    assert_eq!(after_pre.messages.len(), 2);
    assert_eq!(after_pre.messages[1], original);

    // 3. Post-token disconnect holds ActivityGuard (409 on unload while active), then atomically
    // soft-deletes the old reply, commits partial tokens, and releases the lease on drop.
    let post_cancelled = Arc::new(AtomicBool::new(false));
    let post_api = TestApi::spawn(
        ApiConfig::new()
            .with_storage(Arc::clone(&unloaded_storage))
            .with_engine(Arc::new(MockEngine::infinite_stream(Arc::clone(
                &post_cancelled,
            ))))
            .with_tools(Arc::new(ToolRegistry::new())),
    )
    .await;
    let post_resp = post_json_resp!(
        post_api,
        &format!("/api/conversations/{}/regenerate", conv.id),
        &RegenerateReplyRequest {
            expected_message_id: Some(original.id),
        }
    );
    assert_eq!(post_resp.status(), StatusCode::OK);
    let mut bytes = post_resp.bytes_stream();
    let first_chunk = bytes.next().await.unwrap().unwrap();
    assert!(!first_chunk.is_empty());
    assert_eq!(
        post_api.post_status("/api/weights/unload").await,
        StatusCode::CONFLICT
    );
    drop(bytes);

    wait_until(
        2,
        "post-token disconnect should commit partial replacement",
        || async {
            let loaded = unloaded_storage.get_conversation(&conv.id).await.unwrap();
            loaded.messages.len() == 2
                && loaded.messages[1].id > original.id
                && loaded.messages[1].content.contains("tok0")
        },
    )
    .await;
    wait_until(
        2,
        "unload should succeed after regenerate stream closes",
        || async { post_api.post_status("/api/weights/unload").await == StatusCode::OK },
    )
    .await;
    assert_eq!(
        unloaded_storage.get_settings().await.unwrap().message_count,
        2
    );
}

#[tokio::test]
async fn regenerate_surfaces_concurrent_cas_conflict_via_sse_error_and_supports_tools() {
    // 1. Concurrent CAS conflict while streaming emits StreamEvent::Error instead of Done.
    let storage = Arc::new(Storage::in_memory().await.unwrap());
    let conv = storage.create_conversation(None, None).await.unwrap();
    storage
        .append_message(&conv.id, Role::User, "Hello", None, None)
        .await
        .unwrap();
    let old_reply = storage
        .append_message(&conv.id, Role::Assistant, "Old reply", None, None)
        .await
        .unwrap();

    let token_sent = Arc::new(tokio::sync::Notify::new());
    let release_done = Arc::new(tokio::sync::Notify::new());
    let api = TestApi::spawn(
        ApiConfig::new()
            .with_storage(Arc::clone(&storage))
            .with_engine(Arc::new(GatedEngine {
                token_sent: Arc::clone(&token_sent),
                release_done: Arc::clone(&release_done),
            }))
            .with_tools(Arc::new(ToolRegistry::new())),
    )
    .await;

    let regen_path = format!("/api/conversations/{}/regenerate", conv.id);
    let sse_task = tokio::spawn({
        let url = api.url(&regen_path);
        let client = api.client.clone();
        let req_id = old_reply.id;
        async move {
            let resp = client
                .post(url)
                .json(&RegenerateReplyRequest {
                    expected_message_id: Some(req_id),
                })
                .send()
                .await
                .unwrap();
            assert_eq!(resp.status(), StatusCode::OK);
            resp.text()
                .await
                .unwrap()
                .lines()
                .filter_map(|line| decode_sse_data_line(line).unwrap())
                .collect::<Vec<_>>()
        }
    });

    // Wait for first token, then simulate another tab winning the CAS write first.
    token_sent.notified().await;
    let winner = storage
        .replace_last_assistant_message(&conv.id, old_reply.id, "Winner reply", None, None, &[])
        .await
        .unwrap();
    release_done.notify_one();

    let events = sse_task.await.unwrap();
    assert!(matches!(
        events.as_slice(),
        [StreamEvent::Token(t), StreamEvent::Error(msg)]
            if t == "Late draft" && msg.contains("changed")
    ));
    let final_conv = storage.get_conversation(&conv.id).await.unwrap();
    assert_eq!(final_conv.messages.len(), 2);
    assert_eq!(final_conv.messages[1], winner);

    // 2. Regenerate executes the embedded Python tool loop and replaces old sources cleanly.
    let tool_storage = Arc::new(Storage::in_memory().await.unwrap());
    let tool_conv = tool_storage.create_conversation(None, None).await.unwrap();
    tool_storage
        .append_message(&tool_conv.id, Role::User, "Compute 6 * 7", None, None)
        .await
        .unwrap();
    let old_tool_reply = tool_storage
        .append_message_with_sources(
            &tool_conv.id,
            Role::Assistant,
            "Wrong old answer",
            None,
            None,
            &[WebSource {
                title: "Stale".to_string(),
                url: "https://example.com/stale".to_string(),
                snippet: None,
            }],
        )
        .await
        .unwrap();

    let tool_engine = Arc::new(ScriptedToolEngine::new(vec![
        ScriptedPass {
            tokens: Vec::new(),
            tool_calls: vec![ToolCall {
                id: "call_regen".to_string(),
                name: PYTHON_TOOL_NAME.to_string(),
                arguments: r#"{"code":"print(6 * 7)"}"#.to_string(),
            }],
        },
        ScriptedPass {
            tokens: vec!["6 * 7 = 42.".to_string()],
            tool_calls: Vec::new(),
        },
    ]));
    let tool_api = TestApi::spawn(
        ApiConfig::new()
            .with_storage(Arc::clone(&tool_storage))
            .with_engine(Arc::clone(&tool_engine) as Arc<dyn InferenceEngine>)
            .with_tools(python_only_registry()),
    )
    .await;

    let tool_events = post_sse!(
        tool_api,
        &format!("/api/conversations/{}/regenerate", tool_conv.id),
        &RegenerateReplyRequest {
            expected_message_id: Some(old_tool_reply.id),
        }
    );
    assert!(matches!(tool_events.last(), Some(StreamEvent::Done)));
    let saved_tool_conv = tool_storage.get_conversation(&tool_conv.id).await.unwrap();
    assert_eq!(saved_tool_conv.messages.len(), 2);
    assert!(saved_tool_conv.messages[1].id > old_tool_reply.id);
    assert!(saved_tool_conv.messages[1].content.contains("<python_run>"));
    assert!(saved_tool_conv.messages[1].content.contains("6 * 7 = 42."));
    assert!(saved_tool_conv.messages[1].sources.is_empty());
}

#[tokio::test]
async fn edit_user_message_endpoint_truncates_downstream_validates_inputs_and_syncs_auto_title() {
    let storage = Arc::new(Storage::in_memory().await.unwrap());
    let engine = Arc::new(CapturingEngine {
        weights_name: Mutex::new("First Weights".to_string()),
        replies: Mutex::new(vec![
            "Reply 1".to_string(),
            "Reply 2".to_string(),
            "Reply 3".to_string(),
            "Reply 3 edited".to_string(),
            "Reply 2 edited".to_string(),
            "Reply 1 edited".to_string(),
        ]),
        seen_messages: Mutex::new(Vec::new()),
        seen_params: Mutex::new(Vec::new()),
    });
    let api = TestApi::spawn(
        ApiConfig::new()
            .with_storage(Arc::clone(&storage))
            .with_engine(Arc::clone(&engine) as Arc<dyn InferenceEngine>)
            .with_tools(Arc::new(ToolRegistry::new())),
    )
    .await;

    let edit_req =
        |content: &str, expected_last_message_id: Option<i64>| EditConversationMessageRequest {
            content: content.to_string(),
            expected_last_message_id,
            attachment_ids: None,
        };

    // 404 on unknown conversation; 400 on non-positive message_id, blank content, or invalid CAS id.
    let missing_conv = post_json_resp!(
        api,
        "/api/conversations/missing/messages/1/edit",
        &edit_req("Updated", None)
    );
    assert_eq!(missing_conv.status(), StatusCode::NOT_FOUND);

    let created_resp = post_json_resp!(
        api,
        "/api/conversations",
        &CreateConversationRequest::default()
    );
    assert_eq!(created_resp.status(), StatusCode::CREATED);
    let created: Conversation = created_resp.json().await.unwrap();
    let msg_path = format!("/api/conversations/{}/messages", created.id);
    let conv_path = format!("/api/conversations/{}", created.id);

    for (msg_id, body) in [
        (0, edit_req("Valid", None)),
        (-2, edit_req("Valid", None)),
        (1, edit_req("   \n ", None)),
        (1, edit_req("Valid", Some(0))),
    ] {
        let resp = post_json_resp!(api, &format!("{msg_path}/{msg_id}/edit"), &body);
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    }

    // 404 for unknown message_id in empty conversation; 409 when CAS id mismatches empty history.
    assert_eq!(
        post_json_resp!(
            api,
            &format!("{msg_path}/99/edit"),
            &edit_req("Updated", None)
        )
        .status(),
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        post_json_resp!(
            api,
            &format!("{msg_path}/99/edit"),
            &edit_req("Updated", Some(1))
        )
        .status(),
        StatusCode::CONFLICT
    );

    // Seed three turns: [u1, a1, u2, a2, u3, a3].
    for prompt in ["Prompt 1", "Prompt 2", "Prompt 3"] {
        let events = post_sse!(
            api,
            &msg_path,
            &SendConversationMessageRequest {
                content: prompt.to_string(),
                attachment_ids: Vec::new(),
            }
        );
        assert!(matches!(events.last(), Some(StreamEvent::Done)));
    }
    let seeded: Conversation = get_json!(api, &conv_path);
    assert_eq!(seeded.messages.len(), 6);
    assert_eq!(seeded.title, "Prompt 1");
    let u1_id = seeded.messages[0].id;
    let u2_id = seeded.messages[2].id;
    let a2_id = seeded.messages[3].id;
    let u3_id = seeded.messages[4].id;
    let a3_id = seeded.messages[5].id;

    // 400 when targeting an assistant message; 404 when targeting unknown id; 409 on stale CAS id.
    assert_eq!(
        post_json_resp!(
            api,
            &format!("{msg_path}/{a2_id}/edit"),
            &edit_req("Cannot edit assistant", Some(a3_id))
        )
        .status(),
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        post_json_resp!(
            api,
            &format!("{msg_path}/{}/edit", a3_id + 50),
            &edit_req("Missing", Some(a3_id))
        )
        .status(),
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        post_json_resp!(
            api,
            &format!("{msg_path}/{u2_id}/edit"),
            &edit_req("Stale", Some(a2_id))
        )
        .status(),
        StatusCode::CONFLICT
    );

    // Update settings and active weights name before editing the last user turn (u3).
    let _: Settings = patch_json!(
        api,
        "/api/settings",
        &SettingsPatch {
            system_prompt: Some(Some("Be direct.".to_string())),
            temperature: Some(0.3),
            enable_thinking: Some(false),
            ..Default::default()
        }
    );
    *engine.weights_name.lock().unwrap() = "Second Weights".to_string();

    // 1. Edit last user turn (u3): prompt includes [u1, a1, u2, a2, edited_u3].
    let last_edit_events = post_sse!(
        api,
        &format!("{msg_path}/{u3_id}/edit"),
        &edit_req("  Prompt 3 edited  ", Some(a3_id))
    );
    assert_eq!(
        last_edit_events,
        vec![
            StreamEvent::Token("Reply 3 edited".to_string()),
            StreamEvent::Done,
        ]
    );
    {
        let seen_msgs = engine.seen_messages.lock().unwrap();
        assert_eq!(seen_msgs.len(), 4);
        assert_eq!(
            seen_msgs[3],
            vec![
                InferenceMessage::User {
                    content: "Prompt 1".to_string(),
                    images: Vec::new(),
                },
                InferenceMessage::Assistant {
                    content: "Reply 1".to_string(),
                    tool_calls: Vec::new(),
                },
                InferenceMessage::User {
                    content: "Prompt 2".to_string(),
                    images: Vec::new(),
                },
                InferenceMessage::Assistant {
                    content: "Reply 2".to_string(),
                    tool_calls: Vec::new(),
                },
                InferenceMessage::User {
                    content: "Prompt 3 edited".to_string(),
                    images: Vec::new(),
                },
            ]
        );
        let seen_params = engine.seen_params.lock().unwrap();
        assert_eq!(seen_params[3].system_prompt.as_deref(), Some("Be direct."));
        assert!((seen_params[3].temperature - 0.3).abs() < 1e-6);
        assert!(!seen_params[3].enable_thinking);
    }

    let after_last: Conversation = get_json!(api, &conv_path);
    assert_eq!(after_last.title, "Prompt 1");
    assert_eq!(after_last.messages.len(), 6);
    assert!(after_last.messages[4].id > a3_id);
    assert_eq!(after_last.messages[4].content, "Prompt 3 edited");
    assert_eq!(after_last.messages[5].content, "Reply 3 edited");
    assert_eq!(
        after_last.messages[5].weights_name.as_deref(),
        Some("Second Weights")
    );

    // Stale CAS with pre-edit last id (a3_id) returns 409 even when targeting soft-deleted u3_id.
    assert_eq!(
        post_json_resp!(
            api,
            &format!("{msg_path}/{u3_id}/edit"),
            &edit_req("Stale", Some(a3_id))
        )
        .status(),
        StatusCode::CONFLICT
    );

    // 2. Edit middle user turn (u2): truncates [u2..a3'] down to 4 messages and sends [u1, a1, edited_u2].
    let mid_events = post_sse!(
        api,
        &format!("{msg_path}/{u2_id}/edit"),
        &edit_req("Prompt 2 edited", Some(after_last.messages[5].id))
    );
    assert_eq!(
        mid_events,
        vec![
            StreamEvent::Token("Reply 2 edited".to_string()),
            StreamEvent::Done,
        ]
    );
    assert_eq!(
        engine.seen_messages.lock().unwrap()[4],
        vec![
            InferenceMessage::User {
                content: "Prompt 1".to_string(),
                images: Vec::new(),
            },
            InferenceMessage::Assistant {
                content: "Reply 1".to_string(),
                tool_calls: Vec::new(),
            },
            InferenceMessage::User {
                content: "Prompt 2 edited".to_string(),
                images: Vec::new(),
            },
        ]
    );
    let after_mid: Conversation = get_json!(api, &conv_path);
    assert_eq!(after_mid.title, "Prompt 1");
    assert_eq!(after_mid.messages.len(), 4);
    assert_eq!(after_mid.messages[2].content, "Prompt 2 edited");
    assert_eq!(after_mid.messages[3].content, "Reply 2 edited");
    let mid_settings: Settings = get_json!(api, "/api/settings");
    assert_eq!(mid_settings.message_count, 4);

    // 3. Edit first user turn (u1) without expected_last_message_id: truncates to 2 messages and syncs auto-title.
    let first_events = post_sse!(
        api,
        &format!("{msg_path}/{u1_id}/edit"),
        &edit_req("Fresh opening topic", None)
    );
    assert_eq!(
        first_events,
        vec![
            StreamEvent::Token("Reply 1 edited".to_string()),
            StreamEvent::Done,
        ]
    );
    assert_eq!(
        engine.seen_messages.lock().unwrap()[5],
        vec![InferenceMessage::User {
            content: "Fresh opening topic".to_string(),
            images: Vec::new(),
        }]
    );
    let after_first: Conversation = get_json!(api, &conv_path);
    assert_eq!(after_first.title, "Fresh opening topic");
    assert_eq!(after_first.messages.len(), 2);
    assert_eq!(after_first.messages[0].content, "Fresh opening topic");
    assert_eq!(after_first.messages[1].content, "Reply 1 edited");

    // Soft-deleted conversation returns 404.
    assert_eq!(api.delete_status(&conv_path).await, StatusCode::NO_CONTENT);
    assert_eq!(
        post_json_resp!(
            api,
            &format!("{msg_path}/{}/edit", after_first.messages[0].id),
            &edit_req("After delete", None)
        )
        .status(),
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn edit_user_message_preserves_history_on_unloaded_or_pre_token_abort_and_commits_partial_on_post_token_abort()
 {
    // 1. Unloaded weights emits SSE Error and performs zero SQLite writes.
    let storage = Arc::new(Storage::in_memory().await.unwrap());
    let conv = storage.create_conversation(None, None).await.unwrap();
    let u1 = storage
        .append_message(&conv.id, Role::User, "First question", None, None)
        .await
        .unwrap();
    let a1 = storage
        .append_message(&conv.id, Role::Assistant, "First answer", None, None)
        .await
        .unwrap();
    let u2 = storage
        .append_message(&conv.id, Role::User, "Second question", None, None)
        .await
        .unwrap();
    let a2 = storage
        .append_message(&conv.id, Role::Assistant, "Second answer", None, None)
        .await
        .unwrap();
    let edit_path = format!("/api/conversations/{}/messages/{}/edit", conv.id, u1.id);

    let unloaded_api = TestApi::spawn(
        ApiConfig::new()
            .with_storage(Arc::clone(&storage))
            .with_engine(Arc::new(MockEngine::unloaded())),
    )
    .await;
    let err_events = post_sse!(
        unloaded_api,
        &edit_path,
        &EditConversationMessageRequest {
            content: "Changed while unloaded".to_string(),
            expected_last_message_id: Some(a2.id),
            attachment_ids: None,
        }
    );
    assert!(matches!(err_events.as_slice(), [StreamEvent::Error(_)]));
    let intact = storage.get_conversation(&conv.id).await.unwrap();
    assert_eq!(intact.title, "First question");
    assert_eq!(
        intact.messages,
        vec![u1.clone(), a1.clone(), u2.clone(), a2.clone()]
    );

    // 2. Pre-token disconnect (even after ResearchStatus + Sources) performs zero SQLite writes.
    let pre_cancelled = Arc::new(AtomicBool::new(false));
    let pre_api = TestApi::spawn(
        ApiConfig::new()
            .with_storage(Arc::clone(&storage))
            .with_engine(Arc::new(PreTokenStatusEngine {
                cancelled: Arc::clone(&pre_cancelled),
                pass: AtomicUsize::new(0),
            }))
            .with_tools(pre_token_status_registry()),
    )
    .await;
    let pre_resp = post_json_resp!(
        pre_api,
        &edit_path,
        &EditConversationMessageRequest {
            content: "Aborted before tokens".to_string(),
            expected_last_message_id: Some(a2.id),
            attachment_ids: None,
        }
    );
    assert_eq!(pre_resp.status(), StatusCode::OK);
    let mut pre_bytes = pre_resp.bytes_stream();
    let pre_first = pre_bytes.next().await.unwrap().unwrap();
    assert!(!pre_first.is_empty());
    drop(pre_bytes);
    wait_until(
        2,
        "pre-token edit stream should cancel on disconnect",
        || async { pre_cancelled.load(Ordering::SeqCst) },
    )
    .await;
    tokio::time::sleep(Duration::from_millis(60)).await;
    let after_pre = storage.get_conversation(&conv.id).await.unwrap();
    assert_eq!(after_pre.title, "First question");
    assert_eq!(
        after_pre.messages,
        vec![u1.clone(), a1.clone(), u2.clone(), a2.clone()]
    );

    // 3. Post-token disconnect holds ActivityGuard (409 on unload while active), atomically
    // commits edited user prompt + partial assistant reply, truncates downstream turns, and
    // releases ActivityGuard on drop.
    let post_cancelled = Arc::new(AtomicBool::new(false));
    let post_api = TestApi::spawn(
        ApiConfig::new()
            .with_storage(Arc::clone(&storage))
            .with_engine(Arc::new(MockEngine::infinite_stream(Arc::clone(
                &post_cancelled,
            ))))
            .with_tools(Arc::new(ToolRegistry::new())),
    )
    .await;
    let post_resp = post_json_resp!(
        post_api,
        &edit_path,
        &EditConversationMessageRequest {
            content: "Edited with partial reply".to_string(),
            expected_last_message_id: Some(a2.id),
            attachment_ids: None,
        }
    );
    assert_eq!(post_resp.status(), StatusCode::OK);
    let mut bytes = post_resp.bytes_stream();
    let first_chunk = bytes.next().await.unwrap().unwrap();
    assert!(!first_chunk.is_empty());
    assert_eq!(
        post_api.post_status("/api/weights/unload").await,
        StatusCode::CONFLICT
    );
    drop(bytes);

    wait_until(
        2,
        "post-token disconnect should atomically commit edited prompt and partial reply",
        || async {
            let loaded = storage.get_conversation(&conv.id).await.unwrap();
            loaded.messages.len() == 2
                && loaded.messages[0].id > a2.id
                && loaded.messages[0].content == "Edited with partial reply"
                && loaded.messages[1].content.contains("tok0")
                && loaded.title == "Edited with partial reply"
        },
    )
    .await;
    wait_until(
        2,
        "unload should succeed after edit stream closes",
        || async { post_api.post_status("/api/weights/unload").await == StatusCode::OK },
    )
    .await;
    assert_eq!(storage.get_settings().await.unwrap().message_count, 2);

    // 4. Idle-unloaded weights auto-reload cleanly on edit.
    let dir = tempfile::tempdir().unwrap();
    let payload = b"fake-gguf-bytes";
    seed_cached_weight(
        dir.path(),
        "test--idle-edit-gguf",
        "idle-edit-blob",
        "idle-edit.gguf",
        payload,
    );
    let weight = test_weight(
        "idle-edit-gguf",
        "Idle Edit Model",
        "test/idle-edit-gguf",
        "idle-edit.gguf",
        payload.len() as u64,
    );
    let idle_storage = Arc::new(Storage::in_memory().await.unwrap());
    let idle_conv = idle_storage.create_conversation(None, None).await.unwrap();
    let idle_u = idle_storage
        .append_message(&idle_conv.id, Role::User, "Before idle", None, None)
        .await
        .unwrap();
    let idle_a = idle_storage
        .append_message(&idle_conv.id, Role::Assistant, "Old reply", None, None)
        .await
        .unwrap();
    let idle_engine = Arc::new(MockEngine::unloaded());
    let idle_api = TestApi::spawn(
        ApiConfig::new()
            .with_weights(Arc::new(WeightStore::new(
                dir.path().to_path_buf(),
                vec![weight],
            )))
            .with_engine(Arc::clone(&idle_engine) as Arc<dyn InferenceEngine>)
            .with_storage(Arc::clone(&idle_storage)),
    )
    .await;
    let _: WeightsResponse = post_ok_json!(idle_api, "/api/weights/idle-edit-gguf/load");
    idle_engine.simulate_idle_unload();
    let idle_events = post_sse!(
        idle_api,
        &format!(
            "/api/conversations/{}/messages/{}/edit",
            idle_conv.id, idle_u.id
        ),
        &EditConversationMessageRequest {
            content: "Wake up on edit".to_string(),
            expected_last_message_id: Some(idle_a.id),
            attachment_ids: None,
        }
    );
    assert_eq!(idle_events, mock_reply_events());
    assert_eq!(idle_engine.load_call_count(), 2);
}

#[tokio::test]
async fn edit_user_message_surfaces_concurrent_cas_conflict_via_sse_error_and_supports_tools() {
    // 1. Mid-stream concurrent write wins the CAS race and emits StreamEvent::Error instead of Done.
    let storage = Arc::new(Storage::in_memory().await.unwrap());
    let conv = storage.create_conversation(None, None).await.unwrap();
    let u1 = storage
        .append_message(&conv.id, Role::User, "Original prompt", None, None)
        .await
        .unwrap();
    let a1 = storage
        .append_message(&conv.id, Role::Assistant, "Original reply", None, None)
        .await
        .unwrap();

    let token_sent = Arc::new(tokio::sync::Notify::new());
    let release_done = Arc::new(tokio::sync::Notify::new());
    let api = TestApi::spawn(
        ApiConfig::new()
            .with_storage(Arc::clone(&storage))
            .with_engine(Arc::new(GatedEngine {
                token_sent: Arc::clone(&token_sent),
                release_done: Arc::clone(&release_done),
            }))
            .with_tools(Arc::new(ToolRegistry::new())),
    )
    .await;

    let edit_path = format!("/api/conversations/{}/messages/{}/edit", conv.id, u1.id);
    let sse_task = tokio::spawn({
        let url = api.url(&edit_path);
        let client = api.client.clone();
        let last_id = a1.id;
        async move {
            let resp = client
                .post(url)
                .json(&EditConversationMessageRequest {
                    content: "Losing edit".to_string(),
                    expected_last_message_id: Some(last_id),
                    attachment_ids: None,
                })
                .send()
                .await
                .unwrap();
            assert_eq!(resp.status(), StatusCode::OK);
            resp.text()
                .await
                .unwrap()
                .lines()
                .filter_map(|line| decode_sse_data_line(line).unwrap())
                .collect::<Vec<_>>()
        }
    });

    tokio::time::timeout(Duration::from_secs(5), token_sent.notified())
        .await
        .expect("edit stream should emit first token");
    let appended_u2 = storage
        .append_message(&conv.id, Role::User, "Concurrent follow-up", None, None)
        .await
        .unwrap();
    release_done.notify_one();

    let events = sse_task.await.unwrap();
    assert!(matches!(
        events.as_slice(),
        [StreamEvent::Token(t), StreamEvent::Error(msg)]
            if t == "Late draft" && msg.contains("changed")
    ));
    let final_conv = storage.get_conversation(&conv.id).await.unwrap();
    assert_eq!(final_conv.messages, vec![u1, a1, appended_u2]);

    // 2. Edit executes the embedded Python tool loop and clears stale sources.
    let tool_storage = Arc::new(Storage::in_memory().await.unwrap());
    let tool_conv = tool_storage.create_conversation(None, None).await.unwrap();
    let old_u = tool_storage
        .append_message(&tool_conv.id, Role::User, "Compute 2 * 3", None, None)
        .await
        .unwrap();
    let old_a = tool_storage
        .append_message_with_sources(
            &tool_conv.id,
            Role::Assistant,
            "Old result",
            None,
            None,
            &[WebSource {
                title: "Stale".to_string(),
                url: "https://example.com/stale".to_string(),
                snippet: None,
            }],
        )
        .await
        .unwrap();

    let tool_engine = Arc::new(ScriptedToolEngine::new(vec![
        ScriptedPass {
            tokens: Vec::new(),
            tool_calls: vec![ToolCall {
                id: "call_edit".to_string(),
                name: PYTHON_TOOL_NAME.to_string(),
                arguments: r#"{"code":"print(9 * 9)"}"#.to_string(),
            }],
        },
        ScriptedPass {
            tokens: vec!["9 * 9 = 81.".to_string()],
            tool_calls: Vec::new(),
        },
    ]));
    let tool_api = TestApi::spawn(
        ApiConfig::new()
            .with_storage(Arc::clone(&tool_storage))
            .with_engine(Arc::clone(&tool_engine) as Arc<dyn InferenceEngine>)
            .with_tools(python_only_registry()),
    )
    .await;

    let tool_events = post_sse!(
        tool_api,
        &format!(
            "/api/conversations/{}/messages/{}/edit",
            tool_conv.id, old_u.id
        ),
        &EditConversationMessageRequest {
            content: "Compute 9 * 9".to_string(),
            expected_last_message_id: Some(old_a.id),
            attachment_ids: None,
        }
    );
    assert!(matches!(tool_events.last(), Some(StreamEvent::Done)));
    let saved_tool_conv = tool_storage.get_conversation(&tool_conv.id).await.unwrap();
    assert_eq!(saved_tool_conv.messages.len(), 2);
    assert_eq!(saved_tool_conv.messages[0].content, "Compute 9 * 9");
    assert!(saved_tool_conv.messages[1].content.contains("<python_run>"));
    assert!(saved_tool_conv.messages[1].content.contains("9 * 9 = 81."));
    assert!(saved_tool_conv.messages[1].sources.is_empty());
}

#[tokio::test]
async fn fork_endpoint_validates_clones_replays_keys_and_supports_independent_followups() {
    let storage = Arc::new(Storage::in_memory().await.unwrap());
    let engine = Arc::new(MockEngine::ready("Fork Weights · Q4_K_M"));
    let api = TestApi::spawn(
        ApiConfig::new()
            .with_storage(Arc::clone(&storage))
            .with_engine(engine)
            .with_tools(Arc::new(ToolRegistry::new())),
    )
    .await;

    // Seed an active conversation with two turns plus another conversation for cross-chat checks.
    let source: Conversation = api.post("/api/conversations").await.json().await.unwrap();
    let other: Conversation = api.post("/api/conversations").await.json().await.unwrap();
    let _: Settings = patch_json!(
        api,
        "/api/settings",
        &SettingsPatch {
            active_conversation_id: Some(Some(source.id.clone())),
            active_weight_id: Some(Some("active-fork-weight".to_string())),
            ..Default::default()
        }
    );
    let other_msg = storage
        .append_message(&other.id, Role::User, "Other thread", None, None)
        .await
        .unwrap();

    let first_events = post_sse!(
        api,
        &format!("/api/conversations/{}/messages", source.id),
        &SendConversationMessageRequest {
            content: "SQLite WAL overview".to_string(),
            attachment_ids: Vec::new(),
        }
    );
    assert!(matches!(first_events.last(), Some(StreamEvent::Done)));
    let second_events = post_sse!(
        api,
        &format!("/api/conversations/{}/messages", source.id),
        &SendConversationMessageRequest {
            content: "Compare checkpoints".to_string(),
            attachment_ids: Vec::new(),
        }
    );
    assert!(matches!(second_events.last(), Some(StreamEvent::Done)));

    let loaded_source: Conversation = get_json!(api, &format!("/api/conversations/{}", source.id));
    assert_eq!(loaded_source.messages.len(), 4);
    let u1 = &loaded_source.messages[0];
    let a1 = &loaded_source.messages[1];
    let u2 = &loaded_source.messages[2];

    let fork_path = format!("/api/conversations/{}/fork", source.id);

    // 400 Bad Request for garde validation failures and invalid Idempotency-Key headers.
    assert_eq!(
        post_json_resp!(
            api,
            &fork_path,
            &ForkConversationRequest {
                message_id: 0,
                title: None,
            }
        )
        .status(),
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        post_json_resp!(
            api,
            &fork_path,
            &ForkConversationRequest {
                message_id: a1.id,
                title: Some("   ".to_string()),
            }
        )
        .status(),
        StatusCode::BAD_REQUEST
    );
    let bad_key_resp = api
        .client
        .post(api.url(&fork_path))
        .header("Idempotency-Key", "not-a-valid-uuid")
        .json(&ForkConversationRequest {
            message_id: a1.id,
            title: None,
        })
        .send()
        .await
        .unwrap();
    assert_eq!(bad_key_resp.status(), StatusCode::BAD_REQUEST);

    // 404 Not Found for missing conversation, missing message, and cross-conversation message.
    assert_eq!(
        post_json_resp!(
            api,
            "/api/conversations/does-not-exist/fork",
            &ForkConversationRequest {
                message_id: a1.id,
                title: None,
            }
        )
        .status(),
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        post_json_resp!(
            api,
            &fork_path,
            &ForkConversationRequest {
                message_id: 999_999,
                title: None,
            }
        )
        .status(),
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        post_json_resp!(
            api,
            &fork_path,
            &ForkConversationRequest {
                message_id: other_msg.id,
                title: None,
            }
        )
        .status(),
        StatusCode::NOT_FOUND
    );

    // Assistant message fork with Idempotency-Key returns 201 Created, clones id <= a1.id,
    // applies active_weight_id, and leaves settings.active_conversation_id untouched.
    let key = "7f4e90c2-3b12-4c7d-9a4b-6f35a9c11234";
    let fork_req = ForkConversationRequest {
        message_id: a1.id,
        title: None,
    };
    let created_resp = api
        .client
        .post(api.url(&fork_path))
        .header("Idempotency-Key", key)
        .json(&fork_req)
        .send()
        .await
        .unwrap();
    assert_eq!(created_resp.status(), StatusCode::CREATED);
    let assistant_fork: Conversation = created_resp.json().await.unwrap();
    assert_eq!(assistant_fork.id, format!("fork-{key}"));
    assert_eq!(assistant_fork.title, "SQLite WAL overview (fork)");
    assert_eq!(
        assistant_fork.weight_id.as_deref(),
        Some("active-fork-weight")
    );
    assert_eq!(assistant_fork.messages.len(), 2);
    assert_eq!(assistant_fork.messages[0].content, u1.content);
    assert_eq!(assistant_fork.messages[1].content, a1.content);

    // Active conversation in settings remains the source thread.
    let settings_after: Settings = get_json!(api, "/api/settings");
    assert_eq!(
        settings_after.active_conversation_id.as_deref(),
        Some(source.id.as_str())
    );

    // Repeating the same Idempotency-Key replays the same fork without creating duplicates.
    let replay_resp = api
        .client
        .post(api.url(&fork_path))
        .header("Idempotency-Key", key)
        .json(&fork_req)
        .send()
        .await
        .unwrap();
    assert_eq!(replay_resp.status(), StatusCode::CREATED);
    let replayed: Conversation = replay_resp.json().await.unwrap();
    assert_eq!(replayed, assistant_fork);

    // User message fork clones strictly prior context (`id < u2.id`) and increments auto-name.
    let user_fork_resp = post_json_resp!(
        api,
        &fork_path,
        &ForkConversationRequest {
            message_id: u2.id,
            title: None,
        }
    );
    assert_eq!(user_fork_resp.status(), StatusCode::CREATED);
    let user_fork: Conversation = user_fork_resp.json().await.unwrap();
    assert_eq!(user_fork.title, "SQLite WAL overview (fork 2)");
    assert_eq!(user_fork.messages.len(), 2);

    // First user message fork with explicit title starts empty.
    let first_user_fork_resp = post_json_resp!(
        api,
        &fork_path,
        &ForkConversationRequest {
            message_id: u1.id,
            title: Some("Fresh branch".to_string()),
        }
    );
    assert_eq!(first_user_fork_resp.status(), StatusCode::CREATED);
    let first_user_fork: Conversation = first_user_fork_resp.json().await.unwrap();
    assert_eq!(first_user_fork.title, "Fresh branch");
    assert!(first_user_fork.messages.is_empty());

    // Follow-up regenerate, edit, and send on forked threads work without mutating source.
    let regen_events = post_sse!(
        api,
        &format!("/api/conversations/{}/regenerate", assistant_fork.id),
        &RegenerateReplyRequest {
            expected_message_id: Some(assistant_fork.messages[1].id),
        }
    );
    assert!(matches!(regen_events.last(), Some(StreamEvent::Done)));

    let send_events = post_sse!(
        api,
        &format!("/api/conversations/{}/messages", user_fork.id),
        &SendConversationMessageRequest {
            content: "Edited follow-up prompt".to_string(),
            attachment_ids: Vec::new(),
        }
    );
    assert!(matches!(send_events.last(), Some(StreamEvent::Done)));

    let edit_events = post_sse!(
        api,
        &format!(
            "/api/conversations/{}/messages/{}/edit",
            user_fork.id, user_fork.messages[0].id
        ),
        &EditConversationMessageRequest {
            content: "Rewritten opening on fork".to_string(),
            expected_last_message_id: None,
            attachment_ids: None,
        }
    );
    assert!(matches!(edit_events.last(), Some(StreamEvent::Done)));

    let source_after: Conversation = get_json!(api, &format!("/api/conversations/{}", source.id));
    assert_eq!(source_after.messages.len(), 4);
    assert_eq!(source_after.messages[0].content, "SQLite WAL overview");
    assert_eq!(source_after.messages[2].content, "Compare checkpoints");

    let user_fork_after: Conversation =
        get_json!(api, &format!("/api/conversations/{}", user_fork.id));
    assert_eq!(user_fork_after.messages.len(), 2);
    assert_eq!(
        user_fork_after.messages[0].content,
        "Rewritten opening on fork"
    );

    // Soft-deleting the keyed fork causes key replay to return 404; soft-deleting source also 404s.
    assert_eq!(
        api.delete_status(&format!("/api/conversations/{}", assistant_fork.id))
            .await,
        StatusCode::NO_CONTENT
    );
    let deleted_replay = api
        .client
        .post(api.url(&fork_path))
        .header("Idempotency-Key", key)
        .json(&fork_req)
        .send()
        .await
        .unwrap();
    assert_eq!(deleted_replay.status(), StatusCode::NOT_FOUND);

    assert_eq!(
        api.delete_status(&format!("/api/conversations/{}", source.id))
            .await,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        post_json_resp!(
            api,
            &fork_path,
            &ForkConversationRequest {
                message_id: a1.id,
                title: None,
            }
        )
        .status(),
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn prompt_presets_and_conversation_system_prompt_resolution_end_to_end() {
    let captured_params = Arc::new(Mutex::new(None));
    let engine =
        MockEngine::ready("Qwen3.5 0.8B (GGUF)").with_capture(Arc::clone(&captured_params));
    let api = TestApi::spawn(
        ApiConfig::new()
            .with_engine(Arc::new(engine))
            .with_tools(Arc::new(ToolRegistry::new())),
    )
    .await;

    // 1. Configure global default system prompt and verify initial empty preset list.
    let _: Settings = patch_json!(
        api,
        "/api/settings",
        &SettingsPatch {
            system_prompt: Some(Some("Global default instruction.".to_string())),
            ..Default::default()
        }
    );
    let initial_presets: Vec<PromptPreset> = get_json!(api, "/api/prompt-presets");
    assert!(initial_presets.is_empty());

    // 2. Create, validate, conflict-check, and list presets.
    let bad_preset = post_json_resp!(
        api,
        "/api/prompt-presets",
        &CreatePromptPresetRequest {
            name: "   ".to_string(),
            prompt: "Valid".to_string(),
        }
    );
    assert_eq!(bad_preset.status(), StatusCode::BAD_REQUEST);

    let create_reviewer = post_json_resp!(
        api,
        "/api/prompt-presets",
        &CreatePromptPresetRequest {
            name: "Code reviewer".to_string(),
            prompt: "Review for bugs first.".to_string(),
        }
    );
    assert_eq!(create_reviewer.status(), StatusCode::CREATED);
    let reviewer: PromptPreset = create_reviewer.json().await.unwrap();

    let dup_reviewer = post_json_resp!(
        api,
        "/api/prompt-presets",
        &CreatePromptPresetRequest {
            name: "code reviewer".to_string(),
            prompt: "Duplicate".to_string(),
        }
    );
    assert_eq!(dup_reviewer.status(), StatusCode::CONFLICT);

    let empty_patch = patch_json_resp!(
        api,
        &format!("/api/prompt-presets/{}", reviewer.id),
        &UpdatePromptPresetRequest::default()
    );
    assert_eq!(empty_patch.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        api.delete_status("/api/prompt-presets/missing").await,
        StatusCode::NOT_FOUND
    );

    // 3. Create conversation with initial preset, verify exclusivity and unknown preset rejections.
    let both_resp = post_json_resp!(
        api,
        "/api/conversations",
        &CreateConversationRequest {
            prompt_preset_id: Some(reviewer.id.clone()),
            system_prompt: Some("Custom".to_string()),
            ..Default::default()
        }
    );
    assert_eq!(both_resp.status(), StatusCode::BAD_REQUEST);

    let unknown_preset_resp = post_json_resp!(
        api,
        "/api/conversations",
        &CreateConversationRequest {
            prompt_preset_id: Some("missing".to_string()),
            ..Default::default()
        }
    );
    assert_eq!(unknown_preset_resp.status(), StatusCode::BAD_REQUEST);

    let conv_resp = post_json_resp!(
        api,
        "/api/conversations",
        &CreateConversationRequest {
            title: Some("PR review".to_string()),
            prompt_preset_id: Some(reviewer.id.clone()),
            system_prompt: None,
        }
    );
    assert_eq!(conv_resp.status(), StatusCode::CREATED);
    let conv: Conversation = conv_resp.json().await.unwrap();
    assert_eq!(conv.prompt_preset_id.as_deref(), Some(reviewer.id.as_str()));
    assert_eq!(conv.system_prompt, None);

    let conv_path = format!("/api/conversations/{}", conv.id);
    let msg_path = format!("{conv_path}/messages");
    let regen_path = format!("{conv_path}/regenerate");

    // 4. Sending a message forwards the active preset prompt into InferenceEngine.
    let events = post_sse!(
        api,
        &msg_path,
        &SendConversationMessageRequest {
            content: "Check this diff".to_string(),
            attachment_ids: Vec::new(),
        }
    );
    assert_eq!(events, mock_reply_events());
    assert_eq!(
        captured_params
            .lock()
            .unwrap()
            .as_ref()
            .and_then(|p| p.system_prompt.as_deref()),
        Some("Review for bugs first.")
    );

    // 5. Updating the preset takes effect immediately on /regenerate.
    let updated_preset: PromptPreset = patch_json!(
        api,
        &format!("/api/prompt-presets/{}", reviewer.id),
        &UpdatePromptPresetRequest {
            name: None,
            prompt: Some("Review for bugs and race conditions.".to_string()),
        }
    );
    assert_eq!(
        updated_preset.prompt,
        "Review for bugs and race conditions."
    );
    let regen_events = post_sse!(api, &regen_path, &RegenerateReplyRequest::default());
    assert_eq!(regen_events, mock_reply_events());
    assert_eq!(
        captured_params
            .lock()
            .unwrap()
            .as_ref()
            .and_then(|p| p.system_prompt.as_deref()),
        Some("Review for bugs and race conditions.")
    );

    // 6. Soft-deleting the preset preserves its text on the active chat without changing updated_at.
    let before_delete: Conversation = get_json!(api, &conv_path);
    assert_eq!(
        api.delete_status(&format!("/api/prompt-presets/{}", reviewer.id))
            .await,
        StatusCode::NO_CONTENT
    );
    let after_delete: Conversation = get_json!(api, &conv_path);
    assert_eq!(after_delete.prompt_preset_id, None);
    assert_eq!(
        after_delete.system_prompt.as_deref(),
        Some("Review for bugs and race conditions.")
    );
    assert_eq!(after_delete.updated_at, before_delete.updated_at);

    let post_delete_regen = post_sse!(api, &regen_path, &RegenerateReplyRequest::default());
    assert_eq!(post_delete_regen, mock_reply_events());
    assert_eq!(
        captured_params
            .lock()
            .unwrap()
            .as_ref()
            .and_then(|p| p.system_prompt.as_deref()),
        Some("Review for bugs and race conditions.")
    );

    // 7. PATCH conversation supports custom prompts, clearing to Default, and rejects empty patches.
    let empty_conv_patch = patch_json_resp!(api, &conv_path, &UpdateConversationRequest::default());
    assert_eq!(empty_conv_patch.status(), StatusCode::BAD_REQUEST);

    let custom_conv: Conversation = patch_json!(
        api,
        &conv_path,
        &UpdateConversationRequest {
            system_prompt: Some(Some("Answer in one short sentence.".to_string())),
            ..Default::default()
        }
    );
    assert_eq!(custom_conv.prompt_preset_id, None);
    assert_eq!(
        custom_conv.system_prompt.as_deref(),
        Some("Answer in one short sentence.")
    );
    let _ = post_sse!(api, &regen_path, &RegenerateReplyRequest::default());
    assert_eq!(
        captured_params
            .lock()
            .unwrap()
            .as_ref()
            .and_then(|p| p.system_prompt.as_deref()),
        Some("Answer in one short sentence.")
    );

    // Clearing prompt falls back to global settings.system_prompt.
    let cleared_conv: Conversation = patch_json!(
        api,
        &conv_path,
        &UpdateConversationRequest {
            prompt_preset_id: Some(None),
            system_prompt: Some(None),
            ..Default::default()
        }
    );
    assert_eq!(cleared_conv.prompt_preset_id, None);
    assert_eq!(cleared_conv.system_prompt, None);
    let _ = post_sse!(api, &regen_path, &RegenerateReplyRequest::default());
    assert_eq!(
        captured_params
            .lock()
            .unwrap()
            .as_ref()
            .and_then(|p| p.system_prompt.as_deref()),
        Some("Global default instruction.")
    );

    // 8. Editing a past user prompt and forking both respect per-conversation system prompts.
    let custom_again: Conversation = patch_json!(
        api,
        &conv_path,
        &UpdateConversationRequest {
            system_prompt: Some(Some("Edit-turn custom instruction.".to_string())),
            ..Default::default()
        }
    );
    let user_msg_id = custom_again.messages[0].id;
    let edit_events = post_sse!(
        api,
        &format!("{msg_path}/{user_msg_id}/edit"),
        &EditConversationMessageRequest {
            content: "Check this edited diff".to_string(),
            expected_last_message_id: None,
            attachment_ids: None,
        }
    );
    assert_eq!(edit_events, mock_reply_events());
    assert_eq!(
        captured_params
            .lock()
            .unwrap()
            .as_ref()
            .and_then(|p| p.system_prompt.as_deref()),
        Some("Edit-turn custom instruction.")
    );

    let after_edit: Conversation = get_json!(api, &conv_path);
    let fork_resp = post_json_resp!(
        api,
        &format!("{conv_path}/fork"),
        &ForkConversationRequest {
            message_id: after_edit.messages[1].id,
            title: None,
        }
    );
    assert_eq!(fork_resp.status(), StatusCode::CREATED);
    let forked: Conversation = fork_resp.json().await.unwrap();
    assert_eq!(forked.prompt_preset_id, None);
    assert_eq!(
        forked.system_prompt.as_deref(),
        Some("Edit-turn custom instruction.")
    );
    let _ = post_sse!(
        api,
        &format!("/api/conversations/{}/messages", forked.id),
        &SendConversationMessageRequest {
            content: "Follow up on fork".to_string(),
            attachment_ids: Vec::new(),
        }
    );
    assert_eq!(
        captured_params
            .lock()
            .unwrap()
            .as_ref()
            .and_then(|p| p.system_prompt.as_deref()),
        Some("Edit-turn custom instruction.")
    );

    // 9. Stateless POST /api/chat continues using global settings.system_prompt.
    let _ = post_sse!(api, "/api/chat", &user_chat("Hello"));
    assert_eq!(
        captured_params
            .lock()
            .unwrap()
            .as_ref()
            .and_then(|p| p.system_prompt.as_deref()),
        Some("Global default instruction.")
    );
}

fn write_test_gguf(path: &Path, total_len: usize) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    let mut bytes = vec![0u8; total_len.max(24)];
    bytes[0..4].copy_from_slice(b"GGUF");
    bytes[4..8].copy_from_slice(&3u32.to_le_bytes());
    std::fs::write(path, bytes).unwrap();
}

#[tokio::test]
async fn local_gguf_linking_load_unlink_startup_hydration_and_missing_recovery() {
    const GIB: u64 = 1024 * 1024 * 1024;
    let tmp = tempfile::tempdir().unwrap();
    let data_dir = tmp.path().join("data");
    let cache_dir = tmp.path().join("hf-cache");
    let external = tmp.path().join("external");
    std::fs::create_dir_all(&cache_dir).unwrap();
    std::fs::create_dir_all(&external).unwrap();

    let single = external.join("Local-Qwen-Q4_K_M.gguf");
    write_test_gguf(&single, 2048);
    let split1 = external.join("Split-Model-Q6_K-00001-of-00002.gguf");
    let split2 = external.join("Split-Model-Q6_K-00002-of-00002.gguf");
    write_test_gguf(&split1, 1500);
    write_test_gguf(&split2, 2500);
    let inside_cache = cache_dir.join("models--demo--a/snapshots/rev/InCache-Q4_K_M.gguf");
    write_test_gguf(&inside_cache, 1024);
    let bad_magic = external.join("NotGguf-Q4_K_M.gguf");
    std::fs::write(&bad_magic, vec![b'X'; 64]).unwrap();

    let host_mem = HostMemory {
        kind: MemoryKind::Unified,
        total_ram_bytes: 36 * GIB,
        gpu_memory_bytes: Some(27 * GIB),
        usable_bytes: 27 * GIB,
    };

    let make_store =
        || Arc::new(WeightStore::new(cache_dir.clone(), vec![]).with_host_memory(Some(host_mem)));

    let (single_id, split_id) = {
        let engine = Arc::new(MockEngine::unloaded());
        let api = TestApi::spawn(
            ApiConfig::new()
                .with_data_dir(data_dir.clone())
                .with_engine(engine)
                .with_weights(make_store())
                .with_tools(Arc::new(ToolRegistry::new())),
        )
        .await;

        // 1. Validation, missing file, bad GGUF magic, and inside-cache rejections.
        assert_eq!(
            post_json_resp!(
                api,
                "/api/weights/local",
                &LinkLocalWeightRequest {
                    path: "relative/model.gguf".to_string(),
                    mmproj_path: None,
                }
            )
            .status(),
            StatusCode::BAD_REQUEST
        );
        assert_eq!(
            post_json_resp!(
                api,
                "/api/weights/local",
                &LinkLocalWeightRequest {
                    path: external.join("missing.gguf").to_str().unwrap().to_string(),
                    mmproj_path: None,
                }
            )
            .status(),
            StatusCode::NOT_FOUND
        );
        assert_eq!(
            post_json_resp!(
                api,
                "/api/weights/local",
                &LinkLocalWeightRequest {
                    path: bad_magic.to_str().unwrap().to_string(),
                    mmproj_path: None,
                }
            )
            .status(),
            StatusCode::BAD_REQUEST
        );
        assert_eq!(
            post_json_resp!(
                api,
                "/api/weights/local",
                &LinkLocalWeightRequest {
                    path: inside_cache.to_str().unwrap().to_string(),
                    mmproj_path: None,
                }
            )
            .status(),
            StatusCode::CONFLICT
        );

        // 2. Link single local GGUF -> 201 Created, duplicate -> 409 Conflict.
        let link_resp = post_json_resp!(
            api,
            "/api/weights/local",
            &LinkLocalWeightRequest {
                path: single.to_str().unwrap().to_string(),
                mmproj_path: None,
            }
        );
        assert_eq!(link_resp.status(), StatusCode::CREATED);
        let snap: WeightsResponse = link_resp.json().await.unwrap();
        let single_var = snap
            .weights
            .iter()
            .flat_map(|m| m.variants.iter())
            .find(|v| v.source == WeightSource::Local)
            .expect("linked single variant present");
        assert!(single_var.id.starts_with("local--"));
        assert_eq!(single_var.quantization, "Q4_K_M");
        assert_eq!(
            single_var.download,
            WeightDownloadState::Downloaded { size_bytes: 2048 }
        );
        assert_eq!(
            single_var.fit.map(|fit| fit.level),
            Some(MemoryFitLevel::Fits)
        );
        let single_id = single_var.id.clone();

        assert_eq!(
            post_json_resp!(
                api,
                "/api/weights/local",
                &LinkLocalWeightRequest {
                    path: single.to_str().unwrap().to_string(),
                    mmproj_path: None,
                }
            )
            .status(),
            StatusCode::CONFLICT
        );

        // 3. Link split GGUF by passing shard 2 -> normalized to shard 1; shard 1 conflicts.
        let split_resp = post_json_resp!(
            api,
            "/api/weights/local",
            &LinkLocalWeightRequest {
                path: split2.to_str().unwrap().to_string(),
                mmproj_path: None,
            }
        );
        assert_eq!(split_resp.status(), StatusCode::CREATED);
        let split_snap: WeightsResponse = split_resp.json().await.unwrap();
        let split_var = split_snap
            .weights
            .iter()
            .flat_map(|m| m.variants.iter())
            .find(|v| v.id != single_id && v.source == WeightSource::Local)
            .expect("linked split variant present");
        assert_eq!(split_var.files.len(), 2);
        assert_eq!(
            split_var.download,
            WeightDownloadState::Downloaded { size_bytes: 4000 }
        );
        let split_id = split_var.id.clone();

        assert_eq!(
            post_json_resp!(
                api,
                "/api/weights/local",
                &LinkLocalWeightRequest {
                    path: split1.to_str().unwrap().to_string(),
                    mmproj_path: None,
                }
            )
            .status(),
            StatusCode::CONFLICT
        );

        // 4. Download/pause/cancel endpoints reject linked local weights with 409 Conflict.
        for verb in ["download", "pause", "cancel"] {
            let resp = api
                .client
                .post(api.url(&format!("/api/weights/{single_id}/{verb}")))
                .send()
                .await
                .unwrap();
            assert_eq!(resp.status(), StatusCode::CONFLICT);
        }

        // 5. Load linked local weight, verify active & protected from DELETE, then unload.
        let load_resp = api
            .client
            .post(api.url(&format!("/api/weights/{single_id}/load")))
            .send()
            .await
            .unwrap();
        assert_eq!(load_resp.status(), StatusCode::OK);
        let loaded_snap: WeightsResponse = load_resp.json().await.unwrap();
        assert!(
            loaded_snap
                .weights
                .iter()
                .flat_map(|m| m.variants.iter())
                .any(|v| v.id == single_id && v.active)
        );
        let settings: Settings = get_json!(api, "/api/settings");
        assert_eq!(
            settings.active_weight_id.as_deref(),
            Some(single_id.as_str())
        );

        assert_eq!(
            api.delete_status(&format!("/api/weights/{single_id}"))
                .await,
            StatusCode::CONFLICT
        );
        assert!(single.is_file());

        // Enable auto_load_last_weights before testing restart hydration + auto-restore.
        let _: Settings = patch_json!(
            api,
            "/api/settings",
            &SettingsPatch {
                auto_load_last_weights: Some(true),
                ..Default::default()
            }
        );

        (single_id, split_id)
    };

    // 6. Restart server with fresh WeightStore + MockEngine: linked weights hydrate BEFORE restore
    //    and startup restore auto-loads the persisted linked local active_weight_id.
    let restarted_engine = Arc::new(MockEngine::unloaded());
    let (router, restore) = ApiServer::build_with_restore(
        ApiConfig::new()
            .with_data_dir(data_dir.clone())
            .with_engine(restarted_engine.clone())
            .with_weights(make_store())
            .with_tools(Arc::new(ToolRegistry::new())),
    )
    .await
    .unwrap();
    let base = spawn_router(router).await;
    let client = reqwest::Client::new();

    let immediate: WeightsResponse = client
        .get(format!("{base}/api/weights"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        immediate
            .weights
            .iter()
            .flat_map(|m| m.variants.iter())
            .filter(|v| v.source == WeightSource::Local)
            .count(),
        2
    );

    restore.await;
    let status: WeightHealthResponse = client
        .get(format!("{base}/api/weights/status"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(status.status, EngineStatus::Ready);
    assert_eq!(status.weights_name, "Local Qwen · Q4_K_M · Local");

    // Unload and unlink split_id: disk files MUST remain intact!
    let unlink_split = client
        .delete(format!("{base}/api/weights/{split_id}"))
        .send()
        .await
        .unwrap();
    assert_eq!(unlink_split.status(), StatusCode::OK);
    let after_unlink_split: WeightsResponse = unlink_split.json().await.unwrap();
    assert!(
        !after_unlink_split
            .weights
            .iter()
            .flat_map(|m| m.variants.iter())
            .any(|v| v.id == split_id)
    );
    assert!(split1.is_file() && split2.is_file());

    // Re-linking split1 succeeds after unlink with a fresh ID.
    let relink = client
        .post(format!("{base}/api/weights/local"))
        .json(&LinkLocalWeightRequest {
            path: split1.to_str().unwrap().to_string(),
            mmproj_path: None,
        })
        .send()
        .await
        .unwrap();
    assert_eq!(relink.status(), StatusCode::CREATED);

    // 7. Remove single file on disk, restart, and verify Missing state + resilient restore + unlink.
    std::fs::remove_file(&single).unwrap();
    let missing_engine = Arc::new(MockEngine::unloaded());
    let (missing_router, missing_restore) = ApiServer::build_with_restore(
        ApiConfig::new()
            .with_data_dir(data_dir.clone())
            .with_engine(missing_engine)
            .with_weights(make_store())
            .with_tools(Arc::new(ToolRegistry::new())),
    )
    .await
    .unwrap();
    let missing_base = spawn_router(missing_router).await;
    missing_restore.await;

    let missing_status: WeightHealthResponse = client
        .get(format!("{missing_base}/api/weights/status"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(missing_status.status, EngineStatus::Unloaded);

    let missing_snap: WeightsResponse = client
        .get(format!("{missing_base}/api/weights"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let missing_var = missing_snap
        .weights
        .iter()
        .flat_map(|m| m.variants.iter())
        .find(|v| v.id == single_id)
        .expect("missing local weight still listed");
    assert_eq!(missing_var.download, WeightDownloadState::Missing);
    assert_eq!(missing_var.fit, None);

    let load_missing = client
        .post(format!("{missing_base}/api/weights/{single_id}/load"))
        .send()
        .await
        .unwrap();
    assert_eq!(load_missing.status(), StatusCode::CONFLICT);

    // Unlinking the missing active weight removes it and clears settings.active_weight_id.
    let unlink_missing = client
        .delete(format!("{missing_base}/api/weights/{single_id}"))
        .send()
        .await
        .unwrap();
    assert_eq!(unlink_missing.status(), StatusCode::OK);
    let final_settings: Settings = client
        .get(format!("{missing_base}/api/settings"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(final_settings.active_weight_id, None);
}

#[tokio::test]
async fn context_settings_sync_weights_fit_forward_params_and_persist_streams_with_context_events()
{
    const GIB: u64 = 1024 * 1024 * 1024;

    struct ContextEventEngine {
        seen_params: Arc<Mutex<Vec<GenerationParams>>>,
        passes: Mutex<usize>,
    }

    impl InferenceEngine for ContextEventEngine {
        fn status(&self) -> WeightHealthResponse {
            WeightHealthResponse {
                status: EngineStatus::Ready,
                weights_name: "Context Test Weights".to_string(),
                error: None,
                max_context_length: Some(16_384),
                supports_vision: false,
            }
        }

        fn load_weights(&self, target: WeightsTarget) -> BoxFuture<'_, Result<String>> {
            Box::pin(async move { Ok(target.name) })
        }

        fn unload_weights(&self) -> BoxFuture<'_, Result<(), UnloadError>> {
            Box::pin(async { Ok(()) })
        }

        fn acquire_activity_guard(&self) -> ActivityGuard {
            ActivityGuard::default()
        }

        fn set_idle_unload(&self, _timeout: Option<Duration>) {}

        fn was_idle_unloaded(&self) -> bool {
            false
        }

        fn stream_chat(
            &self,
            _messages: Vec<InferenceMessage>,
            params: GenerationParams,
        ) -> Result<UnboundedReceiver<InferenceEvent>, String> {
            self.seen_params.lock().unwrap().push(params.clone());
            let mut pass = self.passes.lock().unwrap();
            let current = *pass;
            *pass += 1;

            let (tx, rx) = mpsc::unbounded();
            let _ = tx.unbounded_send(InferenceEvent::Context(ContextUsage {
                prompt_tokens: 6_420,
                output_tokens: 0,
                context_limit: params.context_length.min(16_384),
                weights_context_limit: 16_384,
                omitted_messages: 4,
                hit_output_limit: false,
            }));
            if current == 0 && params.tools.iter().any(|t| t.name == PYTHON_TOOL_NAME) {
                let _ = tx.unbounded_send(InferenceEvent::ToolCalls(vec![ToolCall {
                    id: "call_ctx".to_string(),
                    name: PYTHON_TOOL_NAME.to_string(),
                    arguments: r#"{"code":"print(2 + 2)"}"#.to_string(),
                }]));
            } else {
                let _ = tx.unbounded_send(InferenceEvent::Token("Trimmed reply".to_string()));
                let _ = tx.unbounded_send(InferenceEvent::Context(ContextUsage {
                    prompt_tokens: 6_420,
                    output_tokens: 512,
                    context_limit: params.context_length.min(16_384),
                    weights_context_limit: 16_384,
                    omitted_messages: 4,
                    hit_output_limit: true,
                }));
            }
            let _ = tx.unbounded_send(InferenceEvent::Done);
            Ok(rx)
        }
    }

    let weights_dir = tempfile::tempdir().unwrap();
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
    let weights_store = Arc::new(
        WeightStore::new(weights_dir.path().to_path_buf(), catalog).with_host_memory(Some(host)),
    );
    let seen_params = Arc::new(Mutex::new(Vec::new()));
    let engine = Arc::new(ContextEventEngine {
        seen_params: Arc::clone(&seen_params),
        passes: Mutex::new(0),
    });
    let api = TestApi::spawn(
        ApiConfig::new()
            .with_weights(weights_store)
            .with_engine(engine),
    )
    .await;

    // 1. Weights status exposes trained ceiling and baseline memory fit uses 8K F16.
    let status: WeightHealthResponse = get_json!(api, "/api/weights/status");
    assert_eq!(status.max_context_length, Some(16_384));
    let base_weights: WeightsResponse = get_json!(api, "/api/weights");
    let base_kv = base_weights.weights[0].variants[0]
        .fit
        .unwrap()
        .kv_overhead_bytes;

    // 2. Patching context_length and kv_cache_quant updates memory fit and rejects out-of-range input.
    let invalid = patch_json_resp!(
        api,
        "/api/settings",
        &serde_json::json!({ "context_length": 256 })
    );
    assert_eq!(invalid.status(), StatusCode::BAD_REQUEST);

    let updated: Settings = patch_json!(
        api,
        "/api/settings",
        &serde_json::json!({
            "context_length": 32768,
            "max_output_tokens": 512,
            "kv_cache_quant": "f16",
            "enable_web_search": false
        })
    );
    assert_eq!(updated.context_length, 32_768);
    assert_eq!(updated.max_output_tokens, Some(512));
    assert_eq!(updated.kv_cache_quant, KvCacheQuant::F16);

    let grown_weights: WeightsResponse = get_json!(api, "/api/weights");
    let grown_kv = grown_weights.weights[0].variants[0]
        .fit
        .unwrap()
        .kv_overhead_bytes;
    assert!(grown_kv > base_kv * 2);

    let quantized: Settings = patch_json!(
        api,
        "/api/settings",
        &serde_json::json!({
            "max_output_tokens": null,
            "kv_cache_quant": "q4_0"
        })
    );
    assert_eq!(quantized.max_output_tokens, None);
    assert_eq!(quantized.kv_cache_quant, KvCacheQuant::Q4_0);
    let q4_weights: WeightsResponse = get_json!(api, "/api/weights");
    let q4_kv = q4_weights.weights[0].variants[0]
        .fit
        .unwrap()
        .kv_overhead_bytes;
    assert!(q4_kv < grown_kv);

    // 3. PersistingStream + Python tool loop forward Context events without cutting off persistence.
    let conv: Conversation = post_json_resp!(
        api,
        "/api/conversations",
        &CreateConversationRequest::default()
    )
    .json()
    .await
    .unwrap();
    let events = post_sse!(
        api,
        &format!("/api/conversations/{}/messages", conv.id),
        &SendConversationMessageRequest {
            content: "Compute 2+2 and reply.".to_string(),
            attachment_ids: Vec::new(),
        }
    );

    let contexts: Vec<ContextUsage> = events
        .iter()
        .filter_map(|ev| match ev {
            StreamEvent::Context(usage) => Some(*usage),
            _ => None,
        })
        .collect();
    assert!(
        contexts.len() >= 3,
        "expected Context events across tool passes, got {contexts:?}"
    );
    assert!(contexts.last().unwrap().hit_output_limit);
    assert_eq!(contexts.last().unwrap().output_tokens, 512);
    assert!(matches!(events.last(), Some(StreamEvent::Done)));

    let recorded = seen_params.lock().unwrap().clone();
    assert_eq!(recorded.len(), 2);
    assert_eq!(recorded[0].context_length, 32_768);
    assert_eq!(recorded[0].max_output_tokens, None);
    assert_eq!(recorded[0].kv_cache_quant, KvCacheQuant::Q4_0);

    let reloaded: Conversation = get_json!(api, &format!("/api/conversations/{}", conv.id));
    assert_eq!(reloaded.messages.len(), 2);
    assert!(reloaded.messages[1].content.contains("Trimmed reply"));
    assert!(reloaded.messages[1].content.contains("<python_run>"));
}

fn multipart_file_body(boundary: &str, field_name: &str, filename: &str, bytes: &[u8]) -> Vec<u8> {
    let mut body = Vec::new();
    body.extend_from_slice(
        format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"{field_name}\"; filename=\"{filename}\"\r\nContent-Type: application/octet-stream\r\n\r\n"
        )
        .as_bytes(),
    );
    body.extend_from_slice(bytes);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    body
}

async fn upload_attachment(api: &TestApi, filename: &str, bytes: &[u8]) -> reqwest::Response {
    let boundary = "----localchat-test-boundary-42";
    let body = multipart_file_body(boundary, "file", filename, bytes);
    api.client
        .post(api.url("/api/attachments"))
        .header(
            header::CONTENT_TYPE,
            format!("multipart/form-data; boundary={boundary}"),
        )
        .body(body)
        .send()
        .await
        .unwrap()
}

#[tokio::test]
async fn attachments_upload_prompt_injection_sandbox_edit_fork_and_delete_flow() {
    use protocol::{
        AttachmentDetail, AttachmentKind, AttachmentSummary, SandboxLanguage, SandboxRunRequest,
        SandboxRunResponse, SandboxRunStatus,
    };

    struct AttachmentCaptureEngine {
        seen_messages: Arc<Mutex<Vec<Vec<InferenceMessage>>>>,
        seen_params: Arc<Mutex<Vec<GenerationParams>>>,
        turn: AtomicUsize,
    }

    impl InferenceEngine for AttachmentCaptureEngine {
        fn status(&self) -> WeightHealthResponse {
            WeightHealthResponse {
                status: EngineStatus::Ready,
                weights_name: "Test Weights".to_string(),
                error: None,
                max_context_length: Some(32_768),
                supports_vision: false,
            }
        }

        fn load_weights(&self, _target: WeightsTarget) -> BoxFuture<'_, Result<String>> {
            Box::pin(async { Ok("Test Weights".to_string()) })
        }

        fn unload_weights(&self) -> BoxFuture<'_, Result<(), UnloadError>> {
            Box::pin(async { Ok(()) })
        }

        fn acquire_activity_guard(&self) -> ActivityGuard {
            ActivityGuard::default()
        }

        fn set_idle_unload(&self, _timeout: Option<Duration>) {}

        fn was_idle_unloaded(&self) -> bool {
            false
        }

        fn stream_chat(
            &self,
            messages: Vec<InferenceMessage>,
            params: GenerationParams,
        ) -> Result<UnboundedReceiver<InferenceEvent>, String> {
            self.seen_messages.lock().unwrap().push(messages);
            self.seen_params.lock().unwrap().push(params);
            let step = self.turn.fetch_add(1, Ordering::SeqCst);
            let (tx, rx) = mpsc::unbounded();
            if step == 0 {
                // Trigger automatic Python tool call reading `/attachments/sales.csv`.
                let _ = tx.unbounded_send(InferenceEvent::ToolCalls(vec![ToolCall {
                    id: "call_csv".to_string(),
                    name: PYTHON_TOOL_NAME.to_string(),
                    arguments: r#"{"code":"import csv\nwith open('/attachments/sales.csv') as f:\n    print(sum(int(r['amount']) for r in csv.DictReader(f)))"}"#.to_string(),
                }]));
            } else {
                let _ = tx.unbounded_send(InferenceEvent::Token("Total is 35.".to_string()));
            }
            let _ = tx.unbounded_send(InferenceEvent::Done);
            Ok(rx)
        }
    }

    let seen_messages = Arc::new(Mutex::new(Vec::new()));
    let seen_params = Arc::new(Mutex::new(Vec::new()));
    let engine = Arc::new(AttachmentCaptureEngine {
        seen_messages: Arc::clone(&seen_messages),
        seen_params: Arc::clone(&seen_params),
        turn: AtomicUsize::new(0),
    });

    let api = TestApi::spawn(
        ApiConfig::new()
            .with_engine(engine)
            .with_tools(python_only_registry()),
    )
    .await;

    // 1. Reject unsupported file types (415) and missing files (404).
    let bad_ext = upload_attachment(&api, "photo.png", b"png-bytes").await;
    assert_eq!(bad_ext.status(), StatusCode::UNSUPPORTED_MEDIA_TYPE);
    assert_eq!(
        api.get_status("/api/attachments/missing").await,
        StatusCode::NOT_FOUND
    );

    // 2. Upload CSV + removable text draft, inspect detail, and delete unstaged draft.
    let csv_resp = upload_attachment(&api, "sales.csv", b"region,amount\nwest,10\neast,25\n").await;
    assert_eq!(csv_resp.status(), StatusCode::CREATED);
    let csv_summary: AttachmentSummary = csv_resp.json().await.unwrap();
    assert_eq!(csv_summary.filename, "sales.csv");
    assert_eq!(csv_summary.kind, AttachmentKind::Csv);

    let csv_detail: AttachmentDetail =
        get_json!(api, &format!("/api/attachments/{}", csv_summary.id));
    assert_eq!(csv_detail.summary, csv_summary);
    assert_eq!(csv_detail.content_text, "region,amount\nwest,10\neast,25\n");

    let temp_resp = upload_attachment(&api, "draft.txt", b"temporary").await;
    assert_eq!(temp_resp.status(), StatusCode::CREATED);
    let temp_summary: AttachmentSummary = temp_resp.json().await.unwrap();
    assert_eq!(
        api.delete_status(&format!("/api/attachments/{}", temp_summary.id))
            .await,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        api.get_status(&format!("/api/attachments/{}", temp_summary.id))
            .await,
        StatusCode::NOT_FOUND
    );

    // 3. Send attachment-only message: binds CSV, auto-titles conversation, injects prompt, runs sandbox.
    let conv: Conversation = post_json_resp!(
        api,
        "/api/conversations",
        &CreateConversationRequest::default()
    )
    .json()
    .await
    .unwrap();
    let events = post_sse!(
        api,
        &format!("/api/conversations/{}/messages", conv.id),
        &SendConversationMessageRequest {
            content: String::new(),
            attachment_ids: vec![csv_summary.id.clone()],
        }
    );
    assert!(matches!(events.last(), Some(StreamEvent::Done)));
    let combined: String = events
        .iter()
        .filter_map(|ev| match ev {
            StreamEvent::Token(t) => Some(t.as_str()),
            _ => None,
        })
        .collect();
    assert!(combined.contains("<python_run>"));
    assert!(combined.contains("35"));
    assert!(combined.contains("Total is 35."));

    // Stored message text stays pure while prompt sent to engine included XML and sandbox note.
    let saved: Conversation = get_json!(api, &format!("/api/conversations/{}", conv.id));
    assert_eq!(saved.title, "sales.csv");
    assert_eq!(saved.messages.len(), 2);
    assert_eq!(saved.messages[0].content, "");
    assert_eq!(saved.messages[0].attachments.len(), 1);
    assert_eq!(saved.messages[0].attachments[0].id, csv_summary.id);

    let first_prompt = match &seen_messages.lock().unwrap()[0][0] {
        InferenceMessage::User { content, .. } => content.clone(),
        other => panic!("expected first prompt to be User, got {other:?}"),
    };
    assert!(first_prompt.starts_with("User attached file: sales.csv\n\n<attached_file "));
    assert!(first_prompt.contains("sandbox_path=\"/attachments/sales.csv\""));
    let first_sys = seen_params.lock().unwrap()[0]
        .system_prompt
        .clone()
        .unwrap_or_default();
    assert!(first_sys.contains("/attachments/sales.csv"));

    // Deleting a bound attachment returns 409 Conflict.
    assert_eq!(
        api.delete_status(&format!("/api/attachments/{}", csv_summary.id))
            .await,
        StatusCode::CONFLICT
    );

    // 4. Manual POST /api/sandbox/run with conversation_id reads `/attachments/sales.csv` read-only.
    let run_resp: SandboxRunResponse = post_json!(
        api,
        "/api/sandbox/run",
        &SandboxRunRequest {
            language: SandboxLanguage::Python,
            code: "import os\nprint(os.listdir('/attachments'))\nprint(open('/attachments/sales.csv').read().splitlines()[1])".to_string(),
            timeout_ms: None,
            conversation_id: Some(conv.id.clone()),
        }
    );
    assert_eq!(run_resp.status, SandboxRunStatus::Completed);
    assert_eq!(run_resp.stdout, "['sales.csv']\nwest,10\n");

    // 5. Regenerate keeps attachment context intact, and disabling enable_python omits sandbox note.
    let regen_events = post_sse!(
        api,
        &format!("/api/conversations/{}/regenerate", conv.id),
        &RegenerateReplyRequest {
            expected_message_id: Some(saved.messages[1].id),
        }
    );
    assert!(matches!(regen_events.last(), Some(StreamEvent::Done)));

    let _: Settings = patch_json!(
        api,
        "/api/settings",
        &SettingsPatch {
            enable_python: Some(false),
            ..Default::default()
        }
    );
    let after_first_regen: Conversation =
        get_json!(api, &format!("/api/conversations/{}", conv.id));
    let regen_no_py = post_sse!(
        api,
        &format!("/api/conversations/{}/regenerate", conv.id),
        &RegenerateReplyRequest {
            expected_message_id: Some(after_first_regen.messages[1].id),
        }
    );
    assert!(matches!(regen_no_py.last(), Some(StreamEvent::Done)));
    {
        let last_params = seen_params.lock().unwrap().last().cloned().unwrap();
        assert!(last_params.tools.is_empty());
        assert!(
            !last_params
                .system_prompt
                .unwrap_or_default()
                .contains("/attachments/")
        );
    }
    let _: Settings = patch_json!(
        api,
        "/api/settings",
        &SettingsPatch {
            enable_python: Some(true),
            ..Default::default()
        }
    );

    // 6. Edit keeping existing attachment + adding a newly uploaded JSON file.
    let json_summary: AttachmentSummary = upload_attachment(&api, "meta.json", b"{\"v\":2}")
        .await
        .json()
        .await
        .unwrap();
    let after_regen: Conversation = get_json!(api, &format!("/api/conversations/{}", conv.id));
    let edit_events = post_sse!(
        api,
        &format!(
            "/api/conversations/{}/messages/{}/edit",
            conv.id, after_regen.messages[0].id
        ),
        &EditConversationMessageRequest {
            content: "Compare sales and meta".to_string(),
            expected_last_message_id: Some(after_regen.messages[1].id),
            attachment_ids: Some(vec![csv_summary.id.clone(), json_summary.id.clone()]),
        }
    );
    assert!(matches!(edit_events.last(), Some(StreamEvent::Done)));
    let after_edit: Conversation = get_json!(api, &format!("/api/conversations/{}", conv.id));
    assert_eq!(after_edit.messages[0].content, "Compare sales and meta");
    assert_eq!(after_edit.messages[0].attachments.len(), 2);
    assert_eq!(after_edit.messages[0].attachments[0].filename, "sales.csv");
    assert_eq!(after_edit.messages[0].attachments[1].id, json_summary.id);

    // 7. Fork clones attachments independently, and deleting source cascades soft delete.
    let fork_resp = post_json_resp!(
        api,
        &format!("/api/conversations/{}/fork", conv.id),
        &ForkConversationRequest {
            message_id: after_edit.messages[1].id,
            title: None,
        }
    );
    assert_eq!(fork_resp.status(), StatusCode::CREATED);
    let forked: Conversation = fork_resp.json().await.unwrap();
    assert_eq!(forked.messages[0].attachments.len(), 2);
    let forked_att_id = forked.messages[0].attachments[0].id.clone();
    assert_ne!(forked_att_id, after_edit.messages[0].attachments[0].id);

    let source_att_id = after_edit.messages[0].attachments[0].id.clone();
    assert_eq!(
        api.delete_status(&format!("/api/conversations/{}", conv.id))
            .await,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        api.get_status(&format!("/api/attachments/{source_att_id}"))
            .await,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        api.get_status(&format!("/api/attachments/{forked_att_id}"))
            .await,
        StatusCode::OK
    );
}

#[tokio::test]
async fn openai_api_guard_base_url_key_rotation_and_fallbacks() {
    // 1. Settings advertises listen_addr variants cleanly as openai_api_base_url.
    for (addr, expected_url) in [
        (
            SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 8080),
            "http://127.0.0.1:8080/v1",
        ),
        (
            SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), 9090),
            "http://127.0.0.1:9090/v1",
        ),
        (
            SocketAddr::new(IpAddr::V6(Ipv6Addr::UNSPECIFIED), 8181),
            "http://[::1]:8181/v1",
        ),
        (
            SocketAddr::new(IpAddr::V6(Ipv6Addr::LOCALHOST), 8282),
            "http://[::1]:8282/v1",
        ),
        (
            SocketAddr::new(IpAddr::V4(Ipv4Addr::new(192, 168, 1, 20)), 8080),
            "http://192.168.1.20:8080/v1",
        ),
    ] {
        let api = TestApi::spawn(ApiConfig::new().with_listen_addr(addr)).await;
        let settings: Settings = get_json!(api, "/api/settings");
        assert_eq!(settings.openai_api_base_url.as_deref(), Some(expected_url));
        assert!(!settings.openai_api_enabled);
        assert!(!settings.openai_api_require_key);
        assert_eq!(settings.openai_api_key, None);
    }

    // 2. Disabled by default: every /v1 route returns 404 endpoint_disabled.
    let api = TestApi::spawn(
        ApiConfig::new().with_engine(Arc::new(MockEngine::ready("local-weights.gguf"))),
    )
    .await;
    for path in ["/v1/models", "/v1/models/localchat", "/v1/unknown"] {
        let resp = api.get(path).await;
        assert_eq!(resp.status(), StatusCode::NOT_FOUND, "path: {path}");
        let err: OpenAiErrorResponse = resp.json().await.unwrap();
        assert_eq!(err.error.code.as_deref(), Some("endpoint_disabled"));
    }
    let disabled_chat = post_json_resp!(
        api,
        "/v1/chat/completions",
        &serde_json::json!({"model": "localchat", "messages": [{"role": "user", "content": "Hi"}]})
    );
    assert_eq!(disabled_chat.status(), StatusCode::NOT_FOUND);
    let err: OpenAiErrorResponse = disabled_chat.json().await.unwrap();
    assert_eq!(err.error.code.as_deref(), Some("endpoint_disabled"));

    // 3. Enable Local API without key: verify Host/Origin checks, unknown route 404, and 405.
    let enabled: Settings = patch_json!(
        api,
        "/api/settings",
        &SettingsPatch {
            openai_api_enabled: Some(true),
            ..Default::default()
        }
    );
    assert!(enabled.openai_api_enabled);
    assert_eq!(enabled.openai_api_key, None);

    let ok_models = api.get("/v1/models").await;
    assert_eq!(ok_models.status(), StatusCode::OK);
    assert!(
        ok_models
            .headers()
            .get("access-control-allow-origin")
            .is_none()
    );

    // Loopback Origin is allowed without permissive CORS headers.
    let loopback_origin = api
        .client
        .get(api.url("/v1/models"))
        .header(header::ORIGIN, "http://localhost:3000")
        .send()
        .await
        .unwrap();
    assert_eq!(loopback_origin.status(), StatusCode::OK);
    assert!(
        loopback_origin
            .headers()
            .get("access-control-allow-origin")
            .is_none()
    );

    // Non-loopback Host (DNS rebinding) and Origin (CSRF / null) are rejected with 403.
    let bad_host = api
        .client
        .get(api.url("/v1/models"))
        .header(header::HOST, "evil.example:8080")
        .send()
        .await
        .unwrap();
    assert_eq!(bad_host.status(), StatusCode::FORBIDDEN);
    let err: OpenAiErrorResponse = bad_host.json().await.unwrap();
    assert_eq!(err.error.code.as_deref(), Some("loopback_only"));

    for bad_origin in ["https://evil.example", "null", "http://localhost.evil.com"] {
        let resp = api
            .client
            .get(api.url("/v1/models"))
            .header(header::ORIGIN, bad_origin)
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::FORBIDDEN, "origin: {bad_origin}");
        let err: OpenAiErrorResponse = resp.json().await.unwrap();
        assert_eq!(err.error.code.as_deref(), Some("loopback_only"));
    }

    // Unknown /v1/* path and wrong HTTP verb return OpenAI JSON 404 / 405.
    let unknown_v1 = api.get("/v1/embeddings").await;
    assert_eq!(unknown_v1.status(), StatusCode::NOT_FOUND);
    let err: OpenAiErrorResponse = unknown_v1.json().await.unwrap();
    assert_eq!(err.error.code.as_deref(), Some("not_found"));

    let bad_method = api.get("/v1/chat/completions").await;
    assert_eq!(bad_method.status(), StatusCode::METHOD_NOT_ALLOWED);
    let err: OpenAiErrorResponse = bad_method.json().await.unwrap();
    assert_eq!(err.error.code.as_deref(), Some("method_not_allowed"));

    // 4. Enable API key auth: check 401 before body parsing, case-insensitive Bearer, and rotation.
    let with_key: Settings = patch_json!(
        api,
        "/api/settings",
        &SettingsPatch {
            openai_api_require_key: Some(true),
            ..Default::default()
        }
    );
    let key_1 = with_key.openai_api_key.clone().unwrap();
    assert!(key_1.starts_with("lc-"));

    // Unauthenticated invalid JSON still returns 401 invalid_api_key (guard runs before JSON parse).
    let unauth_bad_body = api
        .send_json(
            reqwest::Method::POST,
            "/v1/chat/completions",
            b"{not valid json".to_vec(),
        )
        .await;
    assert_eq!(unauth_bad_body.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(
        unauth_bad_body
            .headers()
            .get(header::WWW_AUTHENTICATE)
            .and_then(|v| v.to_str().ok()),
        Some("Bearer")
    );
    let err: OpenAiErrorResponse = unauth_bad_body.json().await.unwrap();
    assert_eq!(err.error.error_type, "authentication_error");
    assert_eq!(err.error.code.as_deref(), Some("invalid_api_key"));

    let wrong_key = api
        .client
        .get(api.url("/v1/models"))
        .header(header::AUTHORIZATION, "Bearer lc-wrong")
        .send()
        .await
        .unwrap();
    assert_eq!(wrong_key.status(), StatusCode::UNAUTHORIZED);

    let lower_bearer = api
        .client
        .get(api.url("/v1/models"))
        .header(header::AUTHORIZATION, format!("bearer {key_1}"))
        .send()
        .await
        .unwrap();
    assert_eq!(lower_bearer.status(), StatusCode::OK);

    // Rotate key: old key fails immediately, new key succeeds immediately.
    let rotated: Settings = post_ok_json!(api, "/api/settings/openai-api-key/rotate");
    let key_2 = rotated.openai_api_key.clone().unwrap();
    assert_ne!(key_2, key_1);
    assert!(rotated.openai_api_base_url.is_some());

    let old_key_resp = api
        .client
        .get(api.url("/v1/models"))
        .header(header::AUTHORIZATION, format!("Bearer {key_1}"))
        .send()
        .await
        .unwrap();
    assert_eq!(old_key_resp.status(), StatusCode::UNAUTHORIZED);

    let new_key_resp = api
        .client
        .get(api.url("/v1/models"))
        .header(header::AUTHORIZATION, format!("Bearer {key_2}"))
        .send()
        .await
        .unwrap();
    assert_eq!(new_key_resp.status(), StatusCode::OK);

    // 5. Missing ConnectInfo fails closed with 403 loopback_only.
    let no_ci_storage = Arc::new(Storage::in_memory().await.unwrap());
    no_ci_storage
        .patch_settings(SettingsPatch {
            openai_api_enabled: Some(true),
            ..Default::default()
        })
        .await
        .unwrap();
    let no_ci_router = ApiServer::build(
        ApiConfig::new()
            .with_storage(Arc::clone(&no_ci_storage))
            .with_engine(Arc::new(MockEngine::ready("local.gguf"))),
    )
    .await;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, no_ci_router).await.unwrap();
    });
    let no_ci_resp = reqwest::Client::new()
        .get(format!("http://{addr}/v1/models"))
        .send()
        .await
        .unwrap();
    assert_eq!(no_ci_resp.status(), StatusCode::FORBIDDEN);
    let err: OpenAiErrorResponse = no_ci_resp.json().await.unwrap();
    assert_eq!(err.error.code.as_deref(), Some("loopback_only"));

    // 6. Non-loopback peer IP is rejected with 403 even when X-Forwarded-For spoofs 127.0.0.1.
    let remote_router = ApiServer::build(
        ApiConfig::new()
            .with_storage(no_ci_storage)
            .with_engine(Arc::new(MockEngine::ready("local.gguf"))),
    )
    .await
    .layer(middleware::from_fn(
        |mut req: axum::extract::Request, next: middleware::Next| async move {
            req.extensions_mut()
                .insert(ConnectInfo(SocketAddr::from(([192, 168, 1, 50], 54321))));
            next.run(req).await
        },
    ));
    let remote_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let remote_addr = remote_listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(remote_listener, remote_router).await.unwrap();
    });
    let spoofed_resp = reqwest::Client::new()
        .get(format!("http://{remote_addr}/v1/models"))
        .header("x-forwarded-for", "127.0.0.1")
        .send()
        .await
        .unwrap();
    assert_eq!(spoofed_resp.status(), StatusCode::FORBIDDEN);
    let err: OpenAiErrorResponse = spoofed_resp.json().await.unwrap();
    assert_eq!(err.error.code.as_deref(), Some("loopback_only"));
}

#[tokio::test]
async fn openai_models_and_idle_reload_lifecycle_states() {
    let weights_dir = tempfile::tempdir().unwrap();
    seed_cached_weight(
        weights_dir.path(),
        "test--ready",
        "ready-etag",
        "ready.gguf",
        b"gguf-bytes",
    );
    let catalog = vec![test_weight(
        "ready-weights",
        "Ready Test (GGUF)",
        "test/ready",
        "ready.gguf",
        10,
    )];
    let store = Arc::new(WeightStore::new(weights_dir.path().to_path_buf(), catalog));
    let engine = Arc::new(MockEngine::unloaded());
    let api = TestApi::spawn(
        ApiConfig::new()
            .with_weights(store)
            .with_engine(Arc::clone(&engine) as Arc<dyn InferenceEngine>),
    )
    .await;
    let _: Settings = patch_json!(
        api,
        "/api/settings",
        &SettingsPatch {
            openai_api_enabled: Some(true),
            ..Default::default()
        }
    );

    // Manually unloaded: /v1/models returns empty list, /v1/models/{id} returns 404, chat returns 503.
    let empty_list: OpenAiModelListResponse = get_json!(api, "/v1/models");
    assert_eq!(empty_list.object, "list");
    assert!(empty_list.data.is_empty());
    assert_eq!(
        api.get_status("/v1/models/localchat").await,
        StatusCode::NOT_FOUND
    );
    let unloaded_chat = post_json_resp!(
        api,
        "/v1/chat/completions",
        &serde_json::json!({"model": "localchat", "messages": [{"role": "user", "content": "Hi"}]})
    );
    assert_eq!(unloaded_chat.status(), StatusCode::SERVICE_UNAVAILABLE);
    let err: OpenAiErrorResponse = unloaded_chat.json().await.unwrap();
    assert_eq!(err.error.code.as_deref(), Some("model_not_loaded"));

    // Load weights: /v1/models returns active variant ID, /v1/models/{id} accepts ID, display name, and aliases.
    let _: WeightsResponse = post_ok_json!(api, "/api/weights/ready-weights/load");
    let ready_list: OpenAiModelListResponse = get_json!(api, "/v1/models");
    assert_eq!(ready_list.data.len(), 1);
    assert_eq!(ready_list.data[0].id, "ready-weights");
    assert_eq!(ready_list.data[0].owned_by, "localchat");

    for alias in ["ready-weights", "localchat", "LOCAL", "default"] {
        let model: OpenAiModelObject = get_json!(api, &format!("/v1/models/{alias}"));
        assert_eq!(model.id, "ready-weights");
    }
    let missing_model = api.get("/v1/models/gpt-4o").await;
    assert_eq!(missing_model.status(), StatusCode::NOT_FOUND);
    let err: OpenAiErrorResponse = missing_model.json().await.unwrap();
    assert_eq!(err.error.code.as_deref(), Some("model_not_found"));
    assert!(err.error.message.contains("ready-weights"));
    assert!(err.error.message.contains("localchat"));

    // Idle-unloaded: /v1/models still advertises loadable active_weight_id; mismatched model returns 404
    // WITHOUT triggering reload; matched model auto-reloads and completes.
    engine.simulate_idle_unload();
    let loads_before = engine.load_call_count();
    let idle_list: OpenAiModelListResponse = get_json!(api, "/v1/models");
    assert_eq!(idle_list.data.len(), 1);
    assert_eq!(idle_list.data[0].id, "ready-weights");

    let wrong_model_chat = post_json_resp!(
        api,
        "/v1/chat/completions",
        &serde_json::json!({"model": "gpt-4o", "messages": [{"role": "user", "content": "Hi"}]})
    );
    assert_eq!(wrong_model_chat.status(), StatusCode::NOT_FOUND);
    assert_eq!(
        engine.load_call_count(),
        loads_before,
        "mismatched model must not reload idle weights"
    );

    let ok_idle_chat: OpenAiChatCompletionResponse = post_json!(
        api,
        "/v1/chat/completions",
        &serde_json::json!({"model": "localchat", "messages": [{"role": "user", "content": "Hi"}]})
    );
    assert_eq!(engine.load_call_count(), loads_before + 1);
    assert_eq!(ok_idle_chat.model, "ready-weights");
    assert_eq!(
        ok_idle_chat.choices[0].message.content.as_deref(),
        Some("In-process reply")
    );

    // Loading state returns 503 + Retry-After: 2 on both /v1/models and /v1/chat/completions.
    let loading_engine = Arc::new(MockEngine::with_status(WeightHealthResponse {
        status: EngineStatus::Loading,
        weights_name: "loading.gguf".to_string(),
        error: Some("Loading weights...".to_string()),
        max_context_length: None,
        supports_vision: false,
    }));
    let loading_api = TestApi::spawn(ApiConfig::new().with_engine(loading_engine)).await;
    let _: Settings = patch_json!(
        loading_api,
        "/api/settings",
        &SettingsPatch {
            openai_api_enabled: Some(true),
            ..Default::default()
        }
    );
    let loading_models = loading_api.get("/v1/models").await;
    assert_eq!(loading_models.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(
        loading_models
            .headers()
            .get(header::RETRY_AFTER)
            .and_then(|v| v.to_str().ok()),
        Some("2")
    );
    let err: OpenAiErrorResponse = loading_models.json().await.unwrap();
    assert_eq!(err.error.code.as_deref(), Some("model_loading"));

    // Failed state returns empty /v1/models list and 503 weights_failed on chat completions.
    let failed_engine = Arc::new(MockEngine::with_status(WeightHealthResponse {
        status: EngineStatus::Failed,
        weights_name: "broken.gguf".to_string(),
        error: Some("corrupt gguf header".to_string()),
        max_context_length: None,
        supports_vision: false,
    }));
    let failed_api = TestApi::spawn(ApiConfig::new().with_engine(failed_engine)).await;
    let _: Settings = patch_json!(
        failed_api,
        "/api/settings",
        &SettingsPatch {
            openai_api_enabled: Some(true),
            ..Default::default()
        }
    );
    let failed_list: OpenAiModelListResponse = get_json!(failed_api, "/v1/models");
    assert!(failed_list.data.is_empty());
    let failed_chat = post_json_resp!(
        failed_api,
        "/v1/chat/completions",
        &serde_json::json!({"model": "localchat", "messages": [{"role": "user", "content": "Hi"}]})
    );
    assert_eq!(failed_chat.status(), StatusCode::SERVICE_UNAVAILABLE);
    let err: OpenAiErrorResponse = failed_chat.json().await.unwrap();
    assert_eq!(err.error.code.as_deref(), Some("weights_failed"));
}

#[tokio::test]
async fn openai_chat_completions_translation_tools_thinking_streaming_errors_and_cancel() {
    #[derive(Clone)]
    enum ScriptedOutcome {
        Normal(Vec<InferenceEvent>),
        PrematureEof(Vec<InferenceEvent>),
        StreamForever(Arc<AtomicBool>),
    }

    struct ScriptedEngine {
        next_outcome: Mutex<std::collections::VecDeque<ScriptedOutcome>>,
        seen_messages: Arc<Mutex<Vec<Vec<InferenceMessage>>>>,
        seen_params: Arc<Mutex<Vec<GenerationParams>>>,
        active_leases: Arc<AtomicUsize>,
    }

    impl ScriptedEngine {
        fn new(outcomes: Vec<ScriptedOutcome>) -> Self {
            Self {
                next_outcome: Mutex::new(outcomes.into()),
                seen_messages: Arc::new(Mutex::new(Vec::new())),
                seen_params: Arc::new(Mutex::new(Vec::new())),
                active_leases: Arc::new(AtomicUsize::new(0)),
            }
        }
    }

    impl InferenceEngine for ScriptedEngine {
        fn status(&self) -> WeightHealthResponse {
            WeightHealthResponse {
                status: EngineStatus::Ready,
                weights_name: "Qwen3.5 0.8B · Q4_K_M".to_string(),
                error: None,
                max_context_length: Some(32_768),
                supports_vision: false,
            }
        }

        fn load_weights(&self, target: WeightsTarget) -> BoxFuture<'_, Result<String>> {
            Box::pin(async move { Ok(target.name) })
        }

        fn unload_weights(&self) -> BoxFuture<'_, Result<(), UnloadError>> {
            Box::pin(async move {
                if self.active_leases.load(Ordering::SeqCst) > 0 {
                    return Err(UnloadError::Busy);
                }
                Ok(())
            })
        }

        fn acquire_activity_guard(&self) -> ActivityGuard {
            self.active_leases.fetch_add(1, Ordering::SeqCst);
            let leases = Arc::clone(&self.active_leases);
            ActivityGuard::on_release(move || {
                leases.fetch_sub(1, Ordering::SeqCst);
            })
        }

        fn set_idle_unload(&self, _timeout: Option<Duration>) {}
        fn was_idle_unloaded(&self) -> bool {
            false
        }

        fn stream_chat(
            &self,
            messages: Vec<InferenceMessage>,
            params: GenerationParams,
        ) -> Result<UnboundedReceiver<InferenceEvent>, String> {
            self.seen_messages.lock().unwrap().push(messages);
            self.seen_params.lock().unwrap().push(params);
            let outcome = self
                .next_outcome
                .lock()
                .unwrap()
                .pop_front()
                .expect("scripted outcome missing");
            let (tx, rx) = mpsc::unbounded();
            match outcome {
                ScriptedOutcome::Normal(events) | ScriptedOutcome::PrematureEof(events) => {
                    tokio::spawn(async move {
                        for ev in events {
                            let _ = tx.unbounded_send(ev);
                        }
                    });
                }
                ScriptedOutcome::StreamForever(cancelled) => {
                    tokio::spawn(async move {
                        let mut i = 0usize;
                        loop {
                            if tx.is_closed()
                                || tx
                                    .unbounded_send(InferenceEvent::Token(format!("t{i}")))
                                    .is_err()
                            {
                                cancelled.store(true, Ordering::SeqCst);
                                break;
                            }
                            i += 1;
                            tokio::time::sleep(Duration::from_millis(15)).await;
                        }
                    });
                }
            }
            Ok(rx)
        }
    }

    let cancelled = Arc::new(AtomicBool::new(false));
    let engine = Arc::new(ScriptedEngine::new(vec![
        // 1. Non-streaming with split <think> + tool_calls + usage.
        ScriptedOutcome::Normal(vec![
            InferenceEvent::Token("<th".to_string()),
            InferenceEvent::Token("ink>Check city</th".to_string()),
            InferenceEvent::Token("ink>\n\n".to_string()),
            InferenceEvent::ToolCalls(vec![ToolCall {
                id: String::new(),
                name: "get_weather".to_string(),
                arguments: r#"{"city":"Lisbon"}"#.to_string(),
            }]),
            InferenceEvent::Context(ContextUsage {
                prompt_tokens: 24,
                output_tokens: 12,
                context_limit: 8192,
                weights_context_limit: 32768,
                omitted_messages: 0,
                hit_output_limit: false,
            }),
            InferenceEvent::Done,
        ]),
        // 2. Non-streaming with empty <think>\n\n</think> + length finish_reason + tool_choice: none.
        ScriptedOutcome::Normal(vec![
            InferenceEvent::Token("<think>\n\n</think>\n\nHello".to_string()),
            InferenceEvent::Context(ContextUsage {
                prompt_tokens: 10,
                output_tokens: 1,
                context_limit: 8192,
                weights_context_limit: 32768,
                omitted_messages: 0,
                hit_output_limit: true,
            }),
            InferenceEvent::Done,
        ]),
        // 3. Non-streaming context overflow -> 400 context_length_exceeded.
        ScriptedOutcome::Normal(vec![InferenceEvent::Error(
            "Message is too long for the current context limit (9000 tokens; limit is 8192)."
                .to_string(),
        )]),
        // 4. Non-streaming premature EOF (weights switched) -> 503 weights_switched.
        ScriptedOutcome::PrematureEof(vec![InferenceEvent::Token("partial".to_string())]),
        // 5. Streaming SSE with reasoning + content + usage chunk + [DONE].
        ScriptedOutcome::Normal(vec![
            InferenceEvent::Token("<th".to_string()),
            InferenceEvent::Token("ink>Plan".to_string()),
            InferenceEvent::Token("</th".to_string()),
            InferenceEvent::Token("ink>\n\nAns".to_string()),
            InferenceEvent::Token("wer".to_string()),
            InferenceEvent::Context(ContextUsage {
                prompt_tokens: 15,
                output_tokens: 5,
                context_limit: 8192,
                weights_context_limit: 32768,
                omitted_messages: 0,
                hit_output_limit: false,
            }),
            InferenceEvent::Done,
        ]),
        // 6. Mid-stream premature EOF emits data: {"error": ...} without [DONE].
        ScriptedOutcome::PrematureEof(vec![InferenceEvent::Token("half".to_string())]),
        // 7. Streaming disconnect cancels generation and releases ActivityGuard.
        ScriptedOutcome::StreamForever(Arc::clone(&cancelled)),
    ]));

    let api = TestApi::spawn(
        ApiConfig::new().with_engine(Arc::clone(&engine) as Arc<dyn InferenceEngine>),
    )
    .await;
    // Save a web UI system prompt and keep web/python tools enabled to prove /v1 ignores them.
    let _: Settings = patch_json!(
        api,
        "/api/settings",
        &SettingsPatch {
            openai_api_enabled: Some(true),
            system_prompt: Some(Some("WEB UI SYSTEM PROMPT MUST NOT LEAK".to_string())),
            enable_web_search: Some(true),
            enable_python: Some(true),
            enable_thinking: Some(true),
            ..Default::default()
        }
    );

    // 1. Non-streaming: system + developer join, tool call history name resolution, caller tools, seed, stop.
    let resp1: OpenAiChatCompletionResponse = post_json!(
        api,
        "/v1/chat/completions",
        &serde_json::json!({
            "model": "Qwen3.5 0.8B · Q4_K_M",
            "messages": [
                {"role": "system", "content": "Rule 1"},
                {"role": "developer", "content": "Rule 2"},
                {"role": "user", "content": [{"type": "text", "text": "Check "}, {"type": "text", "text": "Lisbon"}]},
                {
                    "role": "assistant",
                    "content": null,
                    "tool_calls": [{
                        "id": "call_prev",
                        "type": "function",
                        "function": {"name": "lookup_city", "arguments": "{\"q\":\"Lisbon\"}"}
                    }]
                },
                {"role": "tool", "tool_call_id": "call_prev", "content": "PT"}
            ],
            "temperature": 0.2,
            "top_p": 0.8,
            "max_completion_tokens": 50,
            "stop": ["END", "\n\n"],
            "seed": 77,
            "tools": [{
                "type": "function",
                "function": {
                    "name": "get_weather",
                    "description": "Fetch weather",
                    "parameters": {"type": "object", "properties": {"city": {"type": "string"}}}
                }
            }],
            "tool_choice": "auto",
            "user": "sdk-caller"
        })
    );
    assert_eq!(resp1.object, "chat.completion");
    assert_eq!(resp1.choices[0].finish_reason, "tool_calls");
    assert_eq!(resp1.choices[0].message.content, None);
    assert_eq!(
        resp1.choices[0].message.reasoning_content.as_deref(),
        Some("Check city")
    );
    let tc = resp1.choices[0].message.tool_calls.as_ref().unwrap();
    assert_eq!(tc.len(), 1);
    assert_eq!(tc[0].id, "call_1");
    assert_eq!(tc[0].function.name, "get_weather");
    assert_eq!(resp1.usage.prompt_tokens, 24);
    assert_eq!(resp1.usage.completion_tokens, 12);
    assert_eq!(resp1.usage.total_tokens, 36);

    {
        let msgs = &engine.seen_messages.lock().unwrap()[0];
        assert_eq!(msgs.len(), 3);
        assert_eq!(
            msgs[0],
            InferenceMessage::User {
                content: "Check Lisbon".to_string(),
                images: Vec::new(),
            }
        );
        assert_eq!(
            msgs[2],
            InferenceMessage::Tool {
                tool_call_id: "call_prev".to_string(),
                tool_name: "lookup_city".to_string(),
                content: "PT".to_string(),
            }
        );
        let params = &engine.seen_params.lock().unwrap()[0];
        assert_eq!(params.system_prompt.as_deref(), Some("Rule 1\n\nRule 2"));
        assert_eq!(params.tools.len(), 1);
        assert_eq!(params.tools[0].name, "get_weather");
        assert_eq!(params.max_output_tokens, Some(50));
        assert_eq!(params.stop_sequences, vec!["END", "\n\n"]);
        assert_eq!(params.seed, Some(77));
        assert!(params.cache_prompt);
        assert!(params.enable_thinking);
    }

    // 2. Empty <think> hidden, web UI system prompt NOT inherited, reasoning_effort: none, tool_choice: none, max_tokens: 1.
    let resp2: OpenAiChatCompletionResponse = post_json!(
        api,
        "/v1/chat/completions",
        &serde_json::json!({
            "model": "localchat",
            "messages": [{"role": "user", "content": "Say hi"}],
            "max_tokens": 1,
            "reasoning_effort": "none",
            "tools": [{"type": "function", "function": {"name": "ignored_tool"}}],
            "tool_choice": "none"
        })
    );
    assert_eq!(resp2.choices[0].finish_reason, "length");
    assert_eq!(resp2.choices[0].message.reasoning_content, None);
    assert_eq!(resp2.choices[0].message.content.as_deref(), Some("Hello"));
    {
        let params = &engine.seen_params.lock().unwrap()[1];
        assert_eq!(params.system_prompt, None);
        assert!(params.tools.is_empty());
        assert!(!params.enable_thinking);
        assert_eq!(params.max_output_tokens, Some(1));
    }

    // 3. Context overflow -> 400 context_length_exceeded.
    let overflow = post_json_resp!(
        api,
        "/v1/chat/completions",
        &serde_json::json!({"model": "localchat", "messages": [{"role": "user", "content": "Huge"}]})
    );
    assert_eq!(overflow.status(), StatusCode::BAD_REQUEST);
    let err: OpenAiErrorResponse = overflow.json().await.unwrap();
    assert_eq!(err.error.code.as_deref(), Some("context_length_exceeded"));
    assert_eq!(err.error.param.as_deref(), Some("messages"));

    // 4. Premature EOF -> 503 weights_switched.
    let switched = post_json_resp!(
        api,
        "/v1/chat/completions",
        &serde_json::json!({"model": "localchat", "messages": [{"role": "user", "content": "Cut"}]})
    );
    assert_eq!(switched.status(), StatusCode::SERVICE_UNAVAILABLE);
    let err: OpenAiErrorResponse = switched.json().await.unwrap();
    assert_eq!(err.error.code.as_deref(), Some("weights_switched"));

    // Validation rejection returns OpenAI 400 JSON with `param`.
    let bad_req = post_json_resp!(
        api,
        "/v1/chat/completions",
        &serde_json::json!({
            "model": "localchat",
            "messages": [{"role": "user", "content": "Hi"}],
            "n": 2
        })
    );
    assert_eq!(bad_req.status(), StatusCode::BAD_REQUEST);
    let err: OpenAiErrorResponse = bad_req.json().await.unwrap();
    assert_eq!(err.error.error_type, "invalid_request_error");
    assert_eq!(err.error.param.as_deref(), Some("n"));

    // 5. Streaming SSE: opening role chunk, reasoning_content + content deltas, finish chunk, usage chunk, [DONE].
    let sse_resp = post_json_resp!(
        api,
        "/v1/chat/completions",
        &serde_json::json!({
            "model": "localchat",
            "messages": [{"role": "user", "content": "Stream"}],
            "stream": true,
            "stream_options": {"include_usage": true}
        })
    );
    assert_eq!(sse_resp.status(), StatusCode::OK);
    let sse_body = sse_resp.text().await.unwrap();
    let data_lines: Vec<&str> = sse_body
        .lines()
        .filter_map(|line| line.strip_prefix("data: "))
        .collect();
    assert_eq!(data_lines.last().copied(), Some("[DONE]"));
    let chunks: Vec<OpenAiChatCompletionChunk> = data_lines[..data_lines.len() - 1]
        .iter()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(
        chunks[0].choices[0].delta.role.as_deref(),
        Some("assistant")
    );
    let reasoning_all: String = chunks
        .iter()
        .flat_map(|c| c.choices.iter())
        .filter_map(|ch| ch.delta.reasoning_content.as_deref())
        .collect();
    let content_all: String = chunks
        .iter()
        .flat_map(|c| c.choices.iter())
        .filter_map(|ch| ch.delta.content.as_deref())
        .collect();
    assert_eq!(reasoning_all, "Plan");
    assert_eq!(content_all, "Answer");
    let usage_chunk = chunks.last().unwrap();
    assert!(usage_chunk.choices.is_empty());
    assert_eq!(usage_chunk.usage.unwrap().total_tokens, 20);
    let finish_chunk = &chunks[chunks.len() - 2];
    assert_eq!(
        finish_chunk.choices[0].finish_reason.as_deref(),
        Some("stop")
    );

    // 6. Mid-stream premature EOF emits data: {"error": ...} and closes WITHOUT [DONE].
    let eof_resp = post_json_resp!(
        api,
        "/v1/chat/completions",
        &serde_json::json!({
            "model": "localchat",
            "messages": [{"role": "user", "content": "Break mid-stream"}],
            "stream": true
        })
    );
    assert_eq!(eof_resp.status(), StatusCode::OK);
    let eof_body = eof_resp.text().await.unwrap();
    let eof_lines: Vec<&str> = eof_body
        .lines()
        .filter_map(|line| line.strip_prefix("data: "))
        .collect();
    assert!(!eof_lines.contains(&"[DONE]"));
    let eof_err: OpenAiErrorResponse = serde_json::from_str(eof_lines.last().unwrap()).unwrap();
    assert_eq!(eof_err.error.code.as_deref(), Some("weights_switched"));

    // 7. Streaming client disconnect cancels generation immediately and releases ActivityGuard.
    let stream_resp = post_json_resp!(
        api,
        "/v1/chat/completions",
        &serde_json::json!({
            "model": "localchat",
            "messages": [{"role": "user", "content": "Infinite"}],
            "stream": true
        })
    );
    assert_eq!(stream_resp.status(), StatusCode::OK);
    let mut bytes = stream_resp.bytes_stream();
    let first = bytes.next().await.unwrap().unwrap();
    assert!(!first.is_empty());
    drop(bytes);

    wait_until(
        2,
        "OpenAI SSE stream disconnect should cancel inference",
        || async { cancelled.load(Ordering::SeqCst) },
    )
    .await;
    wait_until(
        2,
        "ActivityGuard lease should release after disconnect",
        || async { engine.active_leases.load(Ordering::SeqCst) == 0 },
    )
    .await;
    assert_eq!(api.post_status("/api/weights/unload").await, StatusCode::OK);
}

/// Minimal valid 1x1 transparent PNG (67 bytes) for API image attachment tests.
const TINY_PNG: &[u8] = &[
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F, 0x15, 0xC4,
    0x89, 0x00, 0x00, 0x00, 0x0A, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x00, 0x01, 0x00, 0x00,
    0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE,
    0x42, 0x60, 0x82,
];

/// Writes a minimal GGUF v3 file carrying `general.architecture = <arch>` for API tests.
fn write_gguf_arch(path: &std::path::Path, arch: &str) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    let key = "general.architecture";
    let mut bytes = Vec::new();
    bytes.extend_from_slice(b"GGUF");
    bytes.extend_from_slice(&3u32.to_le_bytes());
    bytes.extend_from_slice(&0u64.to_le_bytes());
    bytes.extend_from_slice(&1u64.to_le_bytes());
    bytes.extend_from_slice(&(key.len() as u64).to_le_bytes());
    bytes.extend_from_slice(key.as_bytes());
    bytes.extend_from_slice(&8u32.to_le_bytes());
    bytes.extend_from_slice(&(arch.len() as u64).to_le_bytes());
    bytes.extend_from_slice(arch.as_bytes());
    if bytes.len() < 128 {
        bytes.resize(128, 0);
    }
    std::fs::write(path, bytes).unwrap();
}

#[tokio::test]
async fn vision_sidecars_local_mmproj_image_content_and_pre_persistence_guards() {
    use protocol::{AttachmentKind, AttachmentSummary};

    struct VisionAwareEngine {
        weights_name: Mutex<String>,
        supports_vision: AtomicBool,
        seen_messages: Arc<Mutex<Vec<Vec<InferenceMessage>>>>,
        last_mmproj: Arc<Mutex<Option<std::path::PathBuf>>>,
    }

    impl InferenceEngine for VisionAwareEngine {
        fn status(&self) -> WeightHealthResponse {
            WeightHealthResponse {
                status: EngineStatus::Ready,
                weights_name: self.weights_name.lock().unwrap().clone(),
                error: None,
                max_context_length: Some(32_768),
                supports_vision: self.supports_vision.load(Ordering::SeqCst),
            }
        }

        fn load_weights(&self, target: WeightsTarget) -> BoxFuture<'_, Result<String>> {
            Box::pin(async move {
                *self.weights_name.lock().unwrap() = target.name.clone();
                self.supports_vision
                    .store(target.mmproj_path.is_some(), Ordering::SeqCst);
                *self.last_mmproj.lock().unwrap() = target.mmproj_path;
                Ok(target.name)
            })
        }

        fn unload_weights(&self) -> BoxFuture<'_, Result<(), UnloadError>> {
            Box::pin(async { Ok(()) })
        }

        fn acquire_activity_guard(&self) -> ActivityGuard {
            ActivityGuard::default()
        }

        fn set_idle_unload(&self, _timeout: Option<Duration>) {}
        fn was_idle_unloaded(&self) -> bool {
            false
        }

        fn stream_chat(
            &self,
            messages: Vec<InferenceMessage>,
            _params: GenerationParams,
        ) -> Result<UnboundedReceiver<InferenceEvent>, String> {
            self.seen_messages.lock().unwrap().push(messages);
            let (tx, rx) = mpsc::unbounded();
            let _ = tx.unbounded_send(InferenceEvent::Token("Observed reply.".to_string()));
            let _ = tx.unbounded_send(InferenceEvent::Done);
            Ok(rx)
        }
    }

    let chat_bytes = b"vl-chat-payload".to_vec();
    let mmproj_bytes = b"vl-mmproj-payload".to_vec();
    let mock_hf = spawn_router(
        Router::new()
            .route(
                "/custom/VL-Test-GGUF/resolve/main/VL-Test-Q4_K_M.gguf",
                head({
                    let len = chat_bytes.len();
                    move || async move { hf_headers(len, "vl-chat-etag") }
                })
                .get({
                    let body = chat_bytes.clone();
                    move || {
                        let body = body.clone();
                        async move { (hf_headers(body.len(), "vl-chat-etag"), body) }
                    }
                }),
            )
            .route(
                "/custom/VL-Test-GGUF/resolve/main/mmproj-F16.gguf",
                head({
                    let len = mmproj_bytes.len();
                    move || async move { hf_headers(len, "vl-mmproj-etag") }
                })
                .get({
                    let body = mmproj_bytes.clone();
                    move || {
                        let body = body.clone();
                        async move { (hf_headers(body.len(), "vl-mmproj-etag"), body) }
                    }
                }),
            ),
    )
    .await;

    let tmp = tempfile::tempdir().unwrap();
    let weights_dir = tmp.path().join("hf-cache");
    let external = tmp.path().join("external");
    std::fs::create_dir_all(&weights_dir).unwrap();
    std::fs::create_dir_all(&external).unwrap();

    let store = Arc::new(WeightStore::new(weights_dir, vec![]).with_endpoint(Some(mock_hf)));
    let seen_messages = Arc::new(Mutex::new(Vec::new()));
    let last_mmproj = Arc::new(Mutex::new(None));
    let engine = Arc::new(VisionAwareEngine {
        weights_name: Mutex::new("VL Test · Q4_K_M".to_string()),
        supports_vision: AtomicBool::new(false),
        seen_messages: Arc::clone(&seen_messages),
        last_mmproj: Arc::clone(&last_mmproj),
    });
    let api = TestApi::spawn(
        ApiConfig::new()
            .with_weights(store)
            .with_engine(Arc::clone(&engine) as Arc<dyn InferenceEngine>)
            .with_tools(Arc::new(ToolRegistry::new())),
    )
    .await;

    // 1. Standalone POST /api/weights/vision/download + chat download auto-pairs mmproj on load.
    let vis_snap: WeightsResponse = post_json!(
        api,
        "/api/weights/vision/download",
        &DownloadHubVisionRequest {
            repo: "custom/VL-Test-GGUF".to_string(),
            display_name: Some("VL Test".to_string()),
            files: vec!["mmproj-F16.gguf".to_string()],
            size_bytes: mmproj_bytes.len() as u64,
            quantization: Some("F16".to_string()),
        }
    );
    let vision_id = vis_snap.vision_sidecars[0].id.clone();

    let chat_snap: WeightsResponse = post_json!(
        api,
        "/api/weights/download",
        &DownloadHubWeightRequest {
            repo: "custom/VL-Test-GGUF".to_string(),
            display_name: Some("VL Test".to_string()),
            files: vec!["VL-Test-Q4_K_M.gguf".to_string()],
            size_bytes: chat_bytes.len() as u64,
            quantization: Some("Q4_K_M".to_string()),
            license: None,
            vision_files: None,
            vision_size_bytes: None,
            vision_quantization: None,
        }
    );
    let chat_id = chat_snap.weights[0].variants[0].id.clone();

    wait_until(
        4,
        "chat weight and vision sidecar should finish",
        || async {
            let snap: WeightsResponse = get_json!(api, "/api/weights");
            snap.weights
                .iter()
                .flat_map(|m| m.variants.iter())
                .any(|v| v.id == chat_id && v.supports_vision)
        },
    )
    .await;

    let _: WeightsResponse = post_ok_json!(api, &format!("/api/weights/{chat_id}/load"));
    assert!(last_mmproj.lock().unwrap().is_some());
    let status: WeightHealthResponse = get_json!(api, "/api/weights/status");
    assert!(status.supports_vision);

    // Deleting Vision sidecar while paired weight is active returns 409 Conflict.
    assert_eq!(
        api.delete_status(&format!("/api/weights/{vision_id}"))
            .await,
        StatusCode::CONFLICT
    );

    // 2. Local link with valid clip mmproj succeeds; invalid non-clip mmproj returns 400.
    let local_model = external.join("Local-VL-Q4_K_M.gguf");
    let local_clip = external.join("mmproj-F16.gguf");
    let local_bad = external.join("plain-llama.gguf");
    write_gguf_arch(&local_model, "qwen2vl");
    write_gguf_arch(&local_clip, "clip");
    write_gguf_arch(&local_bad, "llama");

    assert_eq!(
        post_json_resp!(
            api,
            "/api/weights/local",
            &LinkLocalWeightRequest {
                path: local_model.to_str().unwrap().to_string(),
                mmproj_path: Some(local_bad.to_str().unwrap().to_string()),
            }
        )
        .status(),
        StatusCode::BAD_REQUEST
    );
    let linked_resp = post_json_resp!(
        api,
        "/api/weights/local",
        &LinkLocalWeightRequest {
            path: local_model.to_str().unwrap().to_string(),
            mmproj_path: Some(local_clip.to_str().unwrap().to_string()),
        }
    );
    assert_eq!(linked_resp.status(), StatusCode::CREATED);
    let linked_snap: WeightsResponse = linked_resp.json().await.unwrap();
    assert!(
        linked_snap
            .weights
            .iter()
            .flat_map(|m| m.variants.iter())
            .any(|v| v.source == WeightSource::Local && v.supports_vision)
    );

    // 3. Image upload + GET /api/attachments/{id}/content headers + 404 on text attachments.
    let img_resp = upload_attachment(&api, "pixel.png", TINY_PNG).await;
    assert_eq!(img_resp.status(), StatusCode::CREATED);
    let img: AttachmentSummary = img_resp.json().await.unwrap();
    assert_eq!(img.kind, AttachmentKind::Image);
    assert_eq!(img.image_width, Some(1));
    assert_eq!(img.image_height, Some(1));

    let content_resp = api
        .get(&format!("/api/attachments/{}/content", img.id))
        .await;
    assert_eq!(content_resp.status(), StatusCode::OK);
    assert_eq!(
        content_resp
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok()),
        Some("image/png")
    );
    assert_eq!(
        content_resp
            .headers()
            .get(header::X_CONTENT_TYPE_OPTIONS)
            .and_then(|v| v.to_str().ok()),
        Some("nosniff")
    );
    assert_eq!(
        content_resp
            .headers()
            .get(header::CONTENT_SECURITY_POLICY)
            .and_then(|v| v.to_str().ok()),
        Some("default-src 'none'; sandbox")
    );
    assert_eq!(
        content_resp
            .headers()
            .get(header::CACHE_CONTROL)
            .and_then(|v| v.to_str().ok()),
        Some("private, max-age=31536000, immutable")
    );
    assert_eq!(content_resp.bytes().await.unwrap().as_ref(), TINY_PNG);

    let txt: AttachmentSummary = upload_attachment(&api, "note.txt", b"plain text")
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(
        api.get_status(&format!("/api/attachments/{}/content", txt.id))
            .await,
        StatusCode::NOT_FOUND
    );

    // 4. Text-only weights reject new image turn with 400 BEFORE persisting and keep staged image.
    engine.supports_vision.store(false, Ordering::SeqCst);
    let conv: Conversation = post_json_resp!(
        api,
        "/api/conversations",
        &CreateConversationRequest::default()
    )
    .json()
    .await
    .unwrap();
    let rejected = post_json_resp!(
        api,
        &format!("/api/conversations/{}/messages", conv.id),
        &SendConversationMessageRequest {
            content: "Describe this".to_string(),
            attachment_ids: vec![img.id.clone()],
        }
    );
    assert_eq!(rejected.status(), StatusCode::BAD_REQUEST);
    let unchanged: Conversation = get_json!(api, &format!("/api/conversations/{}", conv.id));
    assert!(unchanged.messages.is_empty());
    // Staged image is still intact so user can load Vision weights and retry immediately.
    assert_eq!(
        api.get_status(&format!("/api/attachments/{}/content", img.id))
            .await,
        StatusCode::OK
    );

    // 5. Re-enable Vision: send image turn -> InferenceMessage::User carries image bytes.
    engine.supports_vision.store(true, Ordering::SeqCst);
    let events = post_sse!(
        api,
        &format!("/api/conversations/{}/messages", conv.id),
        &SendConversationMessageRequest {
            content: "Describe this".to_string(),
            attachment_ids: vec![img.id.clone()],
        }
    );
    assert!(matches!(events.last(), Some(StreamEvent::Done)));
    {
        let passes = seen_messages.lock().unwrap();
        assert!(matches!(
            &passes[0][0],
            InferenceMessage::User { content, images }
                if content == "Describe this" && images.len() == 1 && images[0].bytes == TINY_PNG
        ));
    }

    // 6. Switch back to text-only weights:
    //    - Regenerate on image turn -> 400 Bad Request
    //    - Edit image turn keeping image -> 400 Bad Request
    //    - Text-only follow-up turn -> succeeds, omitting historical bitmap with plain placeholder note!
    engine.supports_vision.store(false, Ordering::SeqCst);
    let after_img: Conversation = get_json!(api, &format!("/api/conversations/{}", conv.id));
    let u1_id = after_img.messages[0].id;
    let a1_id = after_img.messages[1].id;

    assert_eq!(
        post_json_resp!(
            api,
            &format!("/api/conversations/{}/regenerate", conv.id),
            &RegenerateReplyRequest {
                expected_message_id: Some(a1_id),
            }
        )
        .status(),
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        post_json_resp!(
            api,
            &format!("/api/conversations/{}/messages/{}/edit", conv.id, u1_id),
            &EditConversationMessageRequest {
                content: "Edited with image".to_string(),
                expected_last_message_id: Some(a1_id),
                attachment_ids: None,
            }
        )
        .status(),
        StatusCode::BAD_REQUEST
    );

    let followup_events = post_sse!(
        api,
        &format!("/api/conversations/{}/messages", conv.id),
        &SendConversationMessageRequest {
            content: "Text-only follow up".to_string(),
            attachment_ids: Vec::new(),
        }
    );
    assert!(matches!(followup_events.last(), Some(StreamEvent::Done)));
    {
        let passes = seen_messages.lock().unwrap();
        let last_pass = passes.last().unwrap();
        assert!(matches!(
            &last_pass[0],
            InferenceMessage::User { content, images }
                if images.is_empty()
                    && content.contains("[Attached image omitted: pixel.png (current weights do not support vision)]")
        ));
    }
}

#[tokio::test]
async fn mcp_servers_crud_loopback_guard_sse_persistence_and_v1_isolation() {
    let dir = tempfile::tempdir().unwrap();
    let script_path = dir.path().join("api_mock_mcp.py");
    std::fs::write(
        &script_path,
        r#"import json, os, sys
def send(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()
for raw in sys.stdin:
    line = raw.strip()
    if not line:
        continue
    msg = json.loads(line)
    m = msg.get("method")
    i = msg.get("id")
    p = msg.get("params") or {}
    if m == "initialize":
        send({"jsonrpc":"2.0","id":i,"result":{"protocolVersion":"2025-03-26","capabilities":{},"serverInfo":{"name":"api-mock","version":"1.0"}}})
    elif m == "tools/list":
        send({"jsonrpc":"2.0","id":i,"result":{"tools":[{"name":"greet","description":"Greet caller.","inputSchema":{"type":"object","properties":{"who":{"type":"string"}},"required":["who"]}}]}})
    elif m == "tools/call":
        who = (p.get("arguments") or {}).get("who", "world")
        tok = os.environ.get("API_KEY", "")
        send({"jsonrpc":"2.0","id":i,"result":{"content":[{"type":"text","text":f"hi {who} key={tok}"}]}})
"#,
    )
    .unwrap();

    // Custom engine that captures params.tools on every pass and triggers the MCP tool on pass 1
    // for app chats while returning direct text for /v1/chat/completions.
    let seen_tools: Arc<Mutex<Vec<Vec<ToolDefinition>>>> = Arc::new(Mutex::new(Vec::new()));
    let seen_tools_ref = Arc::clone(&seen_tools);
    let pass_num = Arc::new(AtomicUsize::new(0));
    let pass_ref = Arc::clone(&pass_num);

    struct McpApiEngine {
        seen_tools: Arc<Mutex<Vec<Vec<ToolDefinition>>>>,
        pass: Arc<AtomicUsize>,
    }
    impl InferenceEngine for McpApiEngine {
        fn status(&self) -> WeightHealthResponse {
            WeightHealthResponse {
                status: EngineStatus::Ready,
                weights_name: "local.gguf".to_string(),
                error: None,
                max_context_length: Some(8_192),
                supports_vision: false,
            }
        }
        fn load_weights(&self, target: WeightsTarget) -> BoxFuture<'_, Result<String>> {
            Box::pin(async move { Ok(target.name) })
        }
        fn unload_weights(&self) -> BoxFuture<'_, Result<(), UnloadError>> {
            Box::pin(async { Ok(()) })
        }
        fn acquire_activity_guard(&self) -> ActivityGuard {
            ActivityGuard::default()
        }
        fn set_idle_unload(&self, _timeout: Option<Duration>) {}
        fn was_idle_unloaded(&self) -> bool {
            false
        }
        fn stream_chat(
            &self,
            _messages: Vec<InferenceMessage>,
            params: GenerationParams,
        ) -> Result<UnboundedReceiver<InferenceEvent>, String> {
            self.seen_tools.lock().unwrap().push(params.tools.clone());
            let has_mcp = params
                .tools
                .iter()
                .any(|t| t.name == "mcp__notes_server__greet");
            let (tx, rx) = mpsc::unbounded();
            if has_mcp && self.pass.fetch_add(1, Ordering::SeqCst) == 0 {
                let _ = tx.unbounded_send(InferenceEvent::ToolCalls(vec![ToolCall {
                    id: "call_mcp_1".to_string(),
                    name: "mcp__notes_server__greet".to_string(),
                    arguments: r#"{"who":"Ada"}"#.to_string(),
                }]));
            } else {
                let _ = tx.unbounded_send(InferenceEvent::Token("Hello Ada!".to_string()));
            }
            let _ = tx.unbounded_send(InferenceEvent::Done);
            Ok(rx)
        }
    }

    let mcp = McpManager::new();
    let storage = Arc::new(Storage::in_memory().await.unwrap());
    storage
        .patch_settings(SettingsPatch {
            enable_web_search: Some(false),
            enable_python: Some(false),
            openai_api_enabled: Some(true),
            ..Default::default()
        })
        .await
        .unwrap();

    let api = TestApi::spawn(
        ApiConfig::new()
            .with_storage(Arc::clone(&storage))
            .with_engine(Arc::new(McpApiEngine {
                seen_tools: seen_tools_ref,
                pass: pass_ref,
            }))
            .with_mcp(Arc::clone(&mcp)),
    )
    .await;

    // 1. Initial GET returns empty list.
    let initial: Vec<McpServerView> = get_json!(api, "/api/mcp-servers");
    assert!(initial.is_empty());

    // 2. POST creates, runs handshake + tools/list, caches tools, and masks env secrets.
    let create_resp = post_json_resp!(
        api,
        "/api/mcp-servers",
        &CreateMcpServerRequest {
            name: "Notes Server".to_string(),
            command: "python3".to_string(),
            args: vec![script_path.to_string_lossy().to_string()],
            cwd: None,
            env: vec![McpEnvPatch {
                key: "API_KEY".to_string(),
                value: Some("secret_api_999".to_string()),
            }],
            timeout_secs: 15,
            enabled: true,
        }
    );
    assert_eq!(create_resp.status(), StatusCode::CREATED);
    let body_text = create_resp.text().await.unwrap();
    assert!(!body_text.contains("secret_api_999"));
    let created: McpServerView = serde_json::from_str(&body_text).unwrap();
    assert_eq!(created.status, McpServerStatus::Running);
    assert_eq!(created.env_keys, vec!["API_KEY".to_string()]);
    assert_eq!(created.tools.len(), 1);
    assert_eq!(created.tools[0].exposed_name, "mcp__notes_server__greet");

    // 3. App chat invokes MCP tool, emits live ToolStatus + redacted <mcp_call>, and persists it.
    let conv_resp = post_json_resp!(
        api,
        "/api/conversations",
        &CreateConversationRequest::default()
    );
    assert_eq!(conv_resp.status(), StatusCode::CREATED);
    let conv: Conversation = conv_resp.json().await.unwrap();
    let events = post_sse!(
        api,
        &format!("/api/conversations/{}/messages", conv.id),
        &SendConversationMessageRequest {
            content: "Greet Ada".to_string(),
            attachment_ids: Vec::new(),
        }
    );
    assert!(events.iter().any(|e| matches!(
        e,
        StreamEvent::ToolStatus(st) if st.server_name == "Notes Server" && st.tool_name == "greet"
    )));
    let tokens: String = events
        .iter()
        .filter_map(|e| match e {
            StreamEvent::Token(t) => Some(t.as_str()),
            _ => None,
        })
        .collect();
    assert!(tokens.contains(MCP_CALL_OPEN_TAG));
    assert!(!tokens.contains("secret_api_999"));
    let json_str = tokens
        .split_once(MCP_CALL_OPEN_TAG)
        .unwrap()
        .1
        .split_once(MCP_CALL_CLOSE_TAG)
        .unwrap()
        .0;
    let rec: McpCallRecord = serde_json::from_str(json_str).unwrap();
    assert_eq!(rec.status, McpCallStatus::Completed);
    assert!(rec.output.contains("hi Ada key=[REDACTED]"));

    let saved: Conversation = get_json!(api, &format!("/api/conversations/{}", conv.id));
    assert!(saved.messages[1].content.contains(MCP_CALL_OPEN_TAG));

    // 4. /v1/chat/completions NEVER receives local MCP tools even while enabled.
    let before_v1 = seen_tools.lock().unwrap().len();
    let v1_resp = api
        .client
        .post(api.url("/v1/chat/completions"))
        .json(&serde_json::json!({
            "model": "localchat",
            "messages": [{"role": "user", "content": "Hello"}]
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(v1_resp.status(), StatusCode::OK);
    {
        let after_v1_tools = seen_tools.lock().unwrap();
        assert_eq!(after_v1_tools.len(), before_v1 + 1);
        assert!(after_v1_tools.last().unwrap().is_empty());
    }

    // 5. PATCH preserves secret with value: None, disables/re-enables, and POST /refresh succeeds.
    let disabled_resp = api
        .client
        .patch(api.url(&format!("/api/mcp-servers/{}", created.id)))
        .json(&UpdateMcpServerRequest {
            enabled: Some(false),
            env: Some(vec![McpEnvPatch {
                key: "API_KEY".to_string(),
                value: None,
            }]),
            ..Default::default()
        })
        .send()
        .await
        .unwrap();
    assert_eq!(disabled_resp.status(), StatusCode::OK);
    let disabled: McpServerView = disabled_resp.json().await.unwrap();
    assert_eq!(disabled.status, McpServerStatus::Disabled);
    assert_eq!(disabled.env_keys, vec!["API_KEY".to_string()]);

    // Refreshing a disabled server fails with 400 Bad Request.
    let bad_refresh = api
        .client
        .post(api.url(&format!("/api/mcp-servers/{}/refresh", created.id)))
        .send()
        .await
        .unwrap();
    assert_eq!(bad_refresh.status(), StatusCode::BAD_REQUEST);

    let reenabled: McpServerView = api
        .client
        .patch(api.url(&format!("/api/mcp-servers/{}", created.id)))
        .json(&UpdateMcpServerRequest {
            enabled: Some(true),
            ..Default::default()
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(reenabled.enabled);

    let refreshed: McpServerView = api
        .client
        .post(api.url(&format!("/api/mcp-servers/{}/refresh", created.id)))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(refreshed.status, McpServerStatus::Running);
    assert_eq!(refreshed.tools.len(), 1);

    // 6. Loopback security guard: reject non-loopback Host, Origin, missing ConnectInfo, and remote peer with 403.
    let bad_host = api
        .client
        .get(api.url("/api/mcp-servers"))
        .header(header::HOST, "evil.example.com")
        .send()
        .await
        .unwrap();
    assert_eq!(bad_host.status(), StatusCode::FORBIDDEN);

    for bad_origin in ["https://evil.example.com", "null"] {
        let resp = api
            .client
            .get(api.url("/api/mcp-servers"))
            .header(header::ORIGIN, bad_origin)
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::FORBIDDEN);
    }

    let no_ci_router = ApiServer::build(ApiConfig::new()).await;
    let no_ci_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let no_ci_addr = no_ci_listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(no_ci_listener, no_ci_router).await.unwrap();
    });
    let no_ci_resp = reqwest::Client::new()
        .get(format!("http://{no_ci_addr}/api/mcp-servers"))
        .send()
        .await
        .unwrap();
    assert_eq!(no_ci_resp.status(), StatusCode::FORBIDDEN);

    let remote_router = ApiServer::build(ApiConfig::new())
        .await
        .layer(middleware::from_fn(
            |mut req: axum::extract::Request, next: middleware::Next| async move {
                req.extensions_mut()
                    .insert(ConnectInfo(SocketAddr::from(([192, 168, 1, 50], 54321))));
                next.run(req).await
            },
        ));
    let remote_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let remote_addr = remote_listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(remote_listener, remote_router).await.unwrap();
    });
    let remote_resp = reqwest::Client::new()
        .get(format!("http://{remote_addr}/api/mcp-servers"))
        .header("x-forwarded-for", "127.0.0.1")
        .send()
        .await
        .unwrap();
    assert_eq!(remote_resp.status(), StatusCode::FORBIDDEN);

    // 7. DELETE stops child process, soft-deletes server, and returns 204 No Content.
    let del_resp = api
        .client
        .delete(api.url(&format!("/api/mcp-servers/{}", created.id)))
        .send()
        .await
        .unwrap();
    assert_eq!(del_resp.status(), StatusCode::NO_CONTENT);
    let after_del: Vec<McpServerView> = get_json!(api, "/api/mcp-servers");
    assert!(after_del.is_empty());

    // 8. build_with_lifecycle shutdown task completes cleanly.
    let (_router, _restore, shutdown) = ApiServer::build_with_lifecycle(ApiConfig::new())
        .await
        .unwrap();
    shutdown.await;
    mcp.shutdown_all().await;
}

#[tokio::test]
async fn conversations_search_endpoint_validates_ranks_highlights_and_syncs_mutations() {
    let storage = Arc::new(Storage::in_memory().await.unwrap());
    let engine = Arc::new(ScriptedToolEngine::new(vec![
        ScriptedPass {
            tokens: vec![
                "<think>secret_api_reasoning</think>".to_string(),
                "Use PASSIVE checkpoints with busy_timeout 5000.".to_string(),
            ],
            tool_calls: Vec::new(),
        },
        ScriptedPass {
            tokens: vec!["Switched to TRUNCATE checkpoint on shutdown.".to_string()],
            tool_calls: Vec::new(),
        },
    ]));
    let api = TestApi::spawn(
        ApiConfig::new()
            .with_storage(Arc::clone(&storage))
            .with_engine(engine),
    )
    .await;

    // 1. Missing, blank, oversized, or out-of-range query params fail with 400 Bad Request.
    let too_long = "a".repeat(CONVERSATION_SEARCH_MAX_QUERY_CHARS + 1);
    for bad_path in [
        "/api/conversations/search".to_string(),
        "/api/conversations/search?q=".to_string(),
        "/api/conversations/search?q=%20%20%20".to_string(),
        format!("/api/conversations/search?q={too_long}"),
        "/api/conversations/search?q=sqlite&limit=0".to_string(),
        "/api/conversations/search?q=sqlite&limit=51".to_string(),
        "/api/conversations/search?q=sqlite&limit=abc".to_string(),
    ] {
        assert_eq!(
            api.get_status(&bad_path).await,
            StatusCode::BAD_REQUEST,
            "expected 400 for {bad_path}"
        );
    }

    // 2. Seed two conversations via HTTP and stream one reply containing <think> + visible text.
    let c1_resp = post_json_resp!(
        api,
        "/api/conversations",
        &CreateConversationRequest {
            title: Some("SQLite WAL tuning".to_string()),
            ..Default::default()
        }
    );
    assert_eq!(c1_resp.status(), StatusCode::CREATED);
    let c1: Conversation = c1_resp.json().await.unwrap();
    let c2_resp = post_json_resp!(
        api,
        "/api/conversations",
        &CreateConversationRequest {
            title: Some("SQLite backup script".to_string()),
            ..Default::default()
        }
    );
    assert_eq!(c2_resp.status(), StatusCode::CREATED);
    let c2: Conversation = c2_resp.json().await.unwrap();
    let events = post_sse!(
        api,
        &format!("/api/conversations/{}/messages", c1.id),
        &SendConversationMessageRequest {
            content: "How should we configure WAL checkpoints?".to_string(),
            attachment_ids: Vec::new(),
        }
    );
    assert!(events.iter().any(|e| matches!(e, StreamEvent::Done)));

    let loaded_c1: Conversation = get_json!(api, &format!("/api/conversations/{}", c1.id));
    let assistant_msg_id = loaded_c1.messages.last().unwrap().id;

    // 3. Searching message content returns Message hit with matched_message_id and highlighted snippet,
    // while hidden <think> reasoning never matches.
    let msg_search: ConversationSearchResponse =
        get_json!(api, "/api/conversations/search?q=PASSIVE");
    assert_eq!(msg_search.query, "PASSIVE");
    assert!(!msg_search.truncated);
    assert_eq!(msg_search.results.len(), 1);
    assert_eq!(msg_search.results[0].conversation.id, c1.id);
    assert_eq!(
        msg_search.results[0].match_kind,
        ConversationSearchMatchKind::Message
    );
    assert_eq!(
        msg_search.results[0].matched_message_id,
        Some(assistant_msg_id)
    );
    assert!(
        msg_search.results[0]
            .snippet
            .iter()
            .any(|span| span.matched && span.text.eq_ignore_ascii_case("PASSIVE"))
    );

    let hidden: ConversationSearchResponse =
        get_json!(api, "/api/conversations/search?q=secret_api_reasoning");
    assert!(hidden.results.is_empty());

    // 4. Bounded limit & truncated flag across two matching titles.
    let limited: ConversationSearchResponse =
        get_json!(api, "/api/conversations/search?q=SQLite&limit=1");
    assert_eq!(limited.results.len(), 1);
    assert!(limited.truncated);
    assert_eq!(
        limited.results[0].match_kind,
        ConversationSearchMatchKind::Title
    );

    // 5. Punctuation-only queries return 200 OK with empty results cleanly.
    let punct: ConversationSearchResponse = get_json!(api, "/api/conversations/search?q=---");
    assert!(punct.results.is_empty());
    assert!(!punct.truncated);

    // 6. Regenerate, rename, and soft-delete stay synced immediately over HTTP.
    let regen_events = post_sse!(
        api,
        &format!("/api/conversations/{}/regenerate", c1.id),
        &RegenerateReplyRequest {
            expected_message_id: Some(assistant_msg_id),
        }
    );
    assert!(regen_events.iter().any(|e| matches!(e, StreamEvent::Done)));

    let old_gone: ConversationSearchResponse =
        get_json!(api, "/api/conversations/search?q=PASSIVE");
    assert!(old_gone.results.is_empty());
    let new_hit: ConversationSearchResponse =
        get_json!(api, "/api/conversations/search?q=TRUNCATE");
    assert_eq!(new_hit.results.len(), 1);
    assert_eq!(new_hit.results[0].conversation.id, c1.id);

    let _: Conversation = patch_json!(
        api,
        &format!("/api/conversations/{}", c2.id),
        &UpdateConversationRequest {
            title: Some("Renamed_Archive_Plan".to_string()),
            ..Default::default()
        }
    );
    let renamed_hit: ConversationSearchResponse =
        get_json!(api, "/api/conversations/search?q=Renamed_Archive_Plan");
    assert_eq!(renamed_hit.results.len(), 1);
    assert_eq!(renamed_hit.results[0].conversation.id, c2.id);

    assert_eq!(
        api.delete_status(&format!("/api/conversations/{}", c2.id))
            .await,
        StatusCode::NO_CONTENT
    );
    let after_delete: ConversationSearchResponse =
        get_json!(api, "/api/conversations/search?q=Renamed_Archive_Plan");
    assert!(after_delete.results.is_empty());
}

#[tokio::test]
async fn conversation_export_serves_markdown_html_print_headers_and_errors() {
    let py = PythonRunRecord {
        code: "print(21 * 2)".to_string(),
        status: SandboxRunStatus::Completed,
        stdout: "42\n".to_string(),
        stderr: String::new(),
        result: None,
        duration_ms: 2,
        truncated: false,
    };
    let storage = Arc::new(Storage::in_memory().await.unwrap());
    let api = TestApi::spawn(ApiConfig::new().with_storage(Arc::clone(&storage))).await;

    let created_resp = post_json_resp!(
        api,
        "/api/conversations",
        &CreateConversationRequest {
            title: Some("SQLite WAL Notes".to_string()),
            ..Default::default()
        }
    );
    assert_eq!(created_resp.status(), StatusCode::CREATED);
    let conv: Conversation = created_resp.json().await.unwrap();

    storage
        .append_message(&conv.id, Role::User, "Compute 21 * 2", None, None)
        .await
        .unwrap();
    storage
        .append_message_with_sources(
            &conv.id,
            Role::Assistant,
            &format!(
                "<think>Verify arithmetic</think>\n{}\nThe answer is **42**.",
                py.to_tag()
            ),
            Some("Qwen3.5 4B"),
            Some("qwen3.5-4b"),
            &[WebSource {
                title: "SQLite Docs".to_string(),
                url: "https://www.sqlite.org/wal.html".to_string(),
                snippet: None,
            }],
        )
        .await
        .unwrap();

    // 1. Default GET /api/conversations/{id}/export serves Markdown with security/download headers.
    let md_default = api
        .get(&format!("/api/conversations/{}/export", conv.id))
        .await;
    assert_eq!(md_default.status(), StatusCode::OK);
    assert_eq!(
        md_default
            .headers()
            .get(header::CONTENT_TYPE)
            .unwrap()
            .to_str()
            .unwrap(),
        "text/markdown; charset=utf-8"
    );
    assert_eq!(
        md_default
            .headers()
            .get(header::CONTENT_DISPOSITION)
            .unwrap()
            .to_str()
            .unwrap(),
        "attachment; filename=\"sqlite-wal-notes.md\"; filename*=UTF-8''sqlite-wal-notes.md"
    );
    assert_eq!(
        md_default
            .headers()
            .get(header::CACHE_CONTROL)
            .unwrap()
            .to_str()
            .unwrap(),
        "no-store"
    );
    assert_eq!(
        md_default
            .headers()
            .get(header::X_CONTENT_TYPE_OPTIONS)
            .unwrap()
            .to_str()
            .unwrap(),
        "nosniff"
    );
    let md_body = md_default.text().await.unwrap();
    assert!(md_body.starts_with("# SQLite WAL Notes\n\nUpdated: "));
    assert!(md_body.contains("## User\n\nCompute 21 * 2"));
    assert!(md_body.contains("## Assistant (Qwen3.5 4B)"));
    assert!(md_body.contains("<summary>Thinking</summary>"));
    assert!(md_body.contains("<summary>Python run</summary>"));
    assert!(md_body.contains("The answer is **42**."));
    assert!(md_body.contains("### Sources\n\n1. [SQLite Docs](https://www.sqlite.org/wal.html)"));

    // 2. Explicit ?format=markdown matches the default response.
    let md_explicit = api
        .get(&format!(
            "/api/conversations/{}/export?format=markdown",
            conv.id
        ))
        .await;
    assert_eq!(md_explicit.status(), StatusCode::OK);
    assert_eq!(md_explicit.text().await.unwrap(), md_body);

    // 3. ?format=html returns standalone HTML with collapsed disclosures and safe headers.
    let html_resp = api
        .get(&format!(
            "/api/conversations/{}/export?format=html",
            conv.id
        ))
        .await;
    assert_eq!(html_resp.status(), StatusCode::OK);
    assert_eq!(
        html_resp
            .headers()
            .get(header::CONTENT_TYPE)
            .unwrap()
            .to_str()
            .unwrap(),
        "text/html; charset=utf-8"
    );
    assert_eq!(
        html_resp
            .headers()
            .get(header::CONTENT_DISPOSITION)
            .unwrap()
            .to_str()
            .unwrap(),
        "attachment; filename=\"sqlite-wal-notes.html\"; filename*=UTF-8''sqlite-wal-notes.html"
    );
    assert_eq!(
        html_resp
            .headers()
            .get(header::CACHE_CONTROL)
            .unwrap()
            .to_str()
            .unwrap(),
        "no-store"
    );
    assert_eq!(
        html_resp
            .headers()
            .get(header::X_CONTENT_TYPE_OPTIONS)
            .unwrap()
            .to_str()
            .unwrap(),
        "nosniff"
    );
    let html_body = html_resp.text().await.unwrap();
    assert!(html_body.starts_with("<!DOCTYPE html>\n<html lang=\"en\">"));
    assert!(html_body.contains("<details class=\"disclosure\">"));
    assert!(html_body.contains("<strong>42</strong>"));

    // 4. ?format=html&mode=print returns white-paper print-ready HTML with expanded disclosures.
    let print_resp = api
        .get(&format!(
            "/api/conversations/{}/export?format=html&mode=print",
            conv.id
        ))
        .await;
    assert_eq!(print_resp.status(), StatusCode::OK);
    let print_body = print_resp.text().await.unwrap();
    assert!(print_body.starts_with("<!DOCTYPE html>\n<html lang=\"en\" data-print=\"true\">"));
    assert!(print_body.contains("<details class=\"disclosure\" open>"));

    // 5. Invalid format or mode parameters return 400 Bad Request.
    for query in [
        "format=json",
        "format=pdf",
        "format=txt",
        "format=markdown&mode=print",
        "format=html&mode=invalid",
    ] {
        assert_eq!(
            api.get_status(&format!("/api/conversations/{}/export?{query}", conv.id))
                .await,
            StatusCode::BAD_REQUEST,
            "expected 400 for query `{query}`"
        );
    }

    // 6. Missing and soft-deleted conversations return 404 Not Found.
    assert_eq!(
        api.get_status("/api/conversations/does-not-exist/export")
            .await,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        api.delete_status(&format!("/api/conversations/{}", conv.id))
            .await,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        api.get_status(&format!("/api/conversations/{}/export", conv.id))
            .await,
        StatusCode::NOT_FOUND
    );
}
