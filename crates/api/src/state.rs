use std::sync::Arc;

use inference::{InferenceEngine, WeightsTarget};
use protocol::{ChatMessage, EngineStatus, GenerationParams, WeightsResponse};
use sandbox::SandboxRunner;
use storage::Storage;
use tools::ToolRegistry;
use weights::{WeightError, WeightStore};

use crate::tool_loop::{ChatEventStream, wrap_python_tool_loop};

/// Shared runtime state injected into all `/api/*` HTTP route handlers.
pub(crate) struct AppState {
    pub(crate) engine: Arc<dyn InferenceEngine>,
    pub(crate) weights: Arc<WeightStore>,
    pub(crate) storage: Arc<Storage>,
    pub(crate) tools: Arc<ToolRegistry>,
    pub(crate) sandbox: Arc<dyn SandboxRunner>,
}

impl AppState {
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
        })
    }

    /// Builds a point-in-time [`WeightsResponse`] combining catalog entries, disk state, active
    /// downloads, and which weights entry is currently loaded and ready.
    pub(crate) fn weights_snapshot(&self) -> WeightsResponse {
        let active_name = self.active_weights_name();
        self.weights.snapshot(active_name.as_deref().unwrap_or(""))
    }

    /// Starts either direct local inference or a tool-enabled chat stream combining optional web
    /// research (`enable_web_search`) and bounded embedded Python execution (`params.enable_python`).
    ///
    /// # Errors
    /// Returns the inference engine's readiness error when weights are not ready.
    pub(crate) fn start_chat_stream(
        &self,
        messages: Vec<ChatMessage>,
        params: GenerationParams,
        enable_web_search: bool,
    ) -> Result<ChatEventStream, String> {
        let initial_rx = if !enable_web_search || self.engine.status().status != EngineStatus::Ready
        {
            self.engine.stream_chat(messages.clone(), params.clone())?
        } else {
            let engine = Arc::clone(&self.engine);
            self.tools
                .run_chat(messages.clone(), params.clone(), move |msgs, p| {
                    engine.stream_chat(msgs, p)
                })
        };
        Ok(wrap_python_tool_loop(
            Arc::clone(&self.engine),
            Arc::clone(&self.sandbox),
            initial_rx,
            messages,
            params,
        ))
    }
}
