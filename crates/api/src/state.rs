//! Shared runtime state and unified chat-stream adapter for `/api/*` HTTP handlers.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use axum::http::StatusCode;
use futures::Stream;
use inference::{ActivityGuard, InferenceEngine, WeightsTarget};
use protocol::{
    EngineStatus, GenerationParams, InferenceMessage, PYTHON_TOOL_NAME, Settings, StreamEvent,
    WEB_SEARCH_TOOL_NAME, WeightsResponse,
};
use sandbox::{SandboxFile, SandboxRunner};
use storage::{Storage, StoredMcpServer};
use tools::{McpManager, McpServerConfig, ToolRegistry};
use weights::{WeightError, WeightStore};

use crate::http_error::ApiError;

/// Boxed [`StreamEvent`] stream returned by [`AppState::start_chat_stream`].
pub(crate) type ChatEventStream = Pin<Box<dyn Stream<Item = StreamEvent> + Send>>;

/// Shared runtime state injected into all `/api/*` and `/v1/*` HTTP route handlers.
pub(crate) struct AppState {
    pub(crate) engine: Arc<dyn InferenceEngine>,
    pub(crate) weights: Arc<WeightStore>,
    pub(crate) storage: Arc<Storage>,
    pub(crate) tools: Arc<ToolRegistry>,
    pub(crate) mcp: Arc<McpManager>,
    pub(crate) sandbox: Arc<dyn SandboxRunner>,
    pub(crate) listen_addr: SocketAddr,
}

impl AppState {
    /// Returns the local OpenAI-compatible API base URL advertised in Settings responses.
    pub(crate) fn openai_api_base_url(&self) -> String {
        let port = self.listen_addr.port();
        match self.listen_addr.ip() {
            IpAddr::V4(ip) if ip.is_unspecified() || ip == Ipv4Addr::LOCALHOST => {
                format!("http://127.0.0.1:{port}/v1")
            }
            IpAddr::V4(ip) => format!("http://{ip}:{port}/v1"),
            IpAddr::V6(ip) if ip.is_unspecified() || ip.is_loopback() => {
                format!("http://[::1]:{port}/v1")
            }
            IpAddr::V6(ip) => format!("http://[{ip}]:{port}/v1"),
        }
    }

    /// Populates runtime-only Settings fields (such as `openai_api_base_url`) before returning
    /// settings JSON to callers.
    pub(crate) fn hydrate_settings(&self, mut settings: Settings) -> Settings {
        settings.openai_api_base_url = Some(self.openai_api_base_url());
        settings
    }
    /// Returns the active weights display name only when the engine is [`EngineStatus::Ready`].
    pub(crate) fn active_weights_name(&self) -> Option<String> {
        let health = self.engine.status();
        (health.status == EngineStatus::Ready).then_some(health.weights_name)
    }

    /// Returns the weights display name that must be protected from deletion (`Ready` or `Loading`).
    pub(crate) fn protected_weights_name(&self) -> Option<String> {
        let health = self.engine.status();
        matches!(health.status, EngineStatus::Ready | EngineStatus::Loading)
            .then_some(health.weights_name)
    }

    /// Returns `true` when `enable_python` is enabled in settings and the active [`ToolRegistry`]
    /// has the built-in `run_python` tool registered.
    pub(crate) fn python_tool_enabled(&self, enable_python: bool) -> bool {
        enable_python && self.tools.contains(PYTHON_TOOL_NAME)
    }

    /// Resolves a verified cached catalog weight into an [`WeightsTarget`] ready to load.
    ///
    /// # Errors
    /// Propagates any [`WeightError`] from [`WeightStore::resolve_loadable`].
    pub(crate) fn resolve_weights_target(&self, id: &str) -> Result<WeightsTarget, WeightError> {
        let resolved = self.weights.resolve_loadable(id)?;
        Ok(WeightsTarget {
            name: resolved.name,
            format: resolved.format,
            path: resolved.path,
            mmproj_path: resolved.mmproj_path,
        })
    }

    /// Rejects a user turn carrying attached images with `400 Bad Request` when the active weights
    /// are not vision-capable so the browser keeps the draft text and staged images intact.
    ///
    /// # Errors
    /// Returns [`ApiError`] (`400 Bad Request`) when weights are not ready with Vision enabled.
    pub(crate) fn ensure_vision_supported(&self) -> Result<(), ApiError> {
        let health = self.engine.status();
        match health.status {
            EngineStatus::Ready if health.supports_vision => Ok(()),
            EngineStatus::Ready => Err(ApiError::new(
                StatusCode::BAD_REQUEST,
                "Current weights do not support images. Load weights with Vision or remove the attached images.",
            )),
            EngineStatus::Loading => Err(ApiError::new(
                StatusCode::BAD_REQUEST,
                "Weights are still loading. Try again in a moment.",
            )),
            EngineStatus::Unloaded | EngineStatus::Failed => Err(ApiError::new(
                StatusCode::BAD_REQUEST,
                "Load weights with Vision before sending images.",
            )),
        }
    }

    /// Builds a point-in-time [`WeightsResponse`] combining catalog entries, disk state, active
    /// downloads, and which weights entry is currently loaded and ready.
    pub(crate) fn weights_snapshot(&self) -> WeightsResponse {
        let active_name = self.active_weights_name();
        self.weights.snapshot(active_name.as_deref().unwrap_or(""))
    }

    /// Syncs the persisted `idle_unload_minutes` setting to the inference engine's idle reaper.
    pub(crate) fn apply_idle_unload_minutes(&self, minutes: Option<u32>) {
        let timeout = minutes.map(|m| Duration::from_secs(u64::from(m) * 60));
        self.engine.set_idle_unload(timeout);
    }

    /// Auto-reloads the last saved weights when the engine is unloaded solely because the idle
    /// timeout fired. Never reloads after a manual unload or when no cached weight is saved.
    ///
    /// # Errors
    /// Returns a human-readable error message if the saved weight cannot be resolved from cache or
    /// fails to load into the inference engine.
    pub(crate) async fn ensure_weights_ready_for_chat(
        &self,
        active_weight_id: Option<&str>,
    ) -> Result<(), String> {
        if self.engine.status().status != EngineStatus::Unloaded || !self.engine.was_idle_unloaded()
        {
            return Ok(());
        }
        let Some(weight_id) = active_weight_id else {
            return Ok(());
        };
        let target = self
            .resolve_weights_target(weight_id)
            .map_err(|err| format!("Failed to reload idle weights: {err}"))?;
        self.engine
            .load_weights(target)
            .await
            .map(|_| ())
            .map_err(|err| format!("Failed to reload idle weights: {err}"))
    }

    /// Starts a unified native tool-calling chat stream over [`ToolRegistry::run_chat`] with
    /// optional `web_search` and `run_python` tools enabled, keeping `guard` pinned until the
    /// returned stream finishes or drops.
    ///
    /// # Errors
    /// Returns the inference engine's readiness error when weights are not ready.
    pub(crate) fn start_chat_stream(
        &self,
        messages: Vec<InferenceMessage>,
        params: GenerationParams,
        enable_web_search: bool,
        enable_python: bool,
        sandbox_files: Vec<SandboxFile>,
        guard: ActivityGuard,
    ) -> Result<ChatEventStream, String> {
        let mut enabled_tools = Vec::new();
        if enable_web_search {
            enabled_tools.push(WEB_SEARCH_TOOL_NAME);
        }
        if enable_python {
            enabled_tools.push(PYTHON_TOOL_NAME);
        }
        let engine = Arc::clone(&self.engine);
        let extra_tools = self.mcp.active_tools();
        let inner: ChatEventStream = Box::pin(self.tools.run_chat(
            messages,
            params,
            &enabled_tools,
            extra_tools,
            sandbox_files,
            move |msgs, p| engine.stream_chat(msgs, p),
        )?);
        Ok(Box::pin(GuardedStream {
            inner,
            guard: Some(guard),
        }))
    }
}

/// Converts a persisted [`StoredMcpServer`] into the runtime [`McpServerConfig`] used by
/// [`McpManager`].
pub(crate) fn to_mcp_config(stored: &StoredMcpServer) -> McpServerConfig {
    McpServerConfig {
        id: stored.id.clone(),
        name: stored.name.clone(),
        command: stored.command.clone(),
        args: stored.args.clone(),
        cwd: stored.cwd.clone(),
        env: stored.env.clone(),
        timeout_secs: stored.timeout_secs,
        enabled: stored.enabled,
        cached_tools: stored.cached_tools.clone(),
        created_at: stored.created_at,
        updated_at: stored.updated_at,
    }
}

/// Stream adapter that keeps an [`ActivityGuard`] alive until the inner chat stream emits a
/// terminal event, ends, or is dropped on client disconnect.
///
/// Field declaration order guarantees `inner` drops before `guard` on early disconnect.
struct GuardedStream {
    inner: ChatEventStream,
    guard: Option<ActivityGuard>,
}

impl Stream for GuardedStream {
    type Item = StreamEvent;

    /// Polls the inner [`ChatEventStream`], releasing the [`ActivityGuard`] as soon as a terminal
    /// event or stream end arrives so an immediate unload after `Done` never races.
    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let this = self.get_mut();
        let next = this.inner.as_mut().poll_next(cx);
        if matches!(
            next,
            Poll::Ready(None)
                | Poll::Ready(Some(StreamEvent::Done))
                | Poll::Ready(Some(StreamEvent::Error(_)))
        ) {
            this.guard = None;
        }
        next
    }
}
