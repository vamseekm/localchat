use std::sync::Arc;

use futures::channel::mpsc::UnboundedReceiver;
use inference::{InferenceEngine, WeightsTarget};
use protocol::{ChatMessage, EngineStatus, GenerationParams, StreamEvent, WeightsResponse};
use storage::Storage;
use tools::ToolRegistry;
use weights::{WeightError, WeightStore};

/// Shared runtime state injected into all `/api/*` HTTP route handlers.
pub(crate) struct AppState {
    pub(crate) engine: Arc<dyn InferenceEngine>,
    pub(crate) weights: Arc<WeightStore>,
    pub(crate) storage: Arc<Storage>,
    pub(crate) tools: Arc<ToolRegistry>,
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

    /// Starts either direct local inference or the tool-enabled chat stream depending on
    /// `enable_web_search`.
    ///
    /// # Errors
    /// Returns the inference engine's readiness error when weights are not ready.
    pub(crate) fn start_chat_stream(
        &self,
        messages: Vec<ChatMessage>,
        params: GenerationParams,
        enable_web_search: bool,
    ) -> Result<UnboundedReceiver<StreamEvent>, String> {
        if !enable_web_search || self.engine.status().status != EngineStatus::Ready {
            return self.engine.stream_chat(messages, params);
        }
        let engine = Arc::clone(&self.engine);
        Ok(self
            .tools
            .run_chat(messages, params, move |msgs, p| engine.stream_chat(msgs, p)))
    }
}
