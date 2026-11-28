use std::sync::Arc;

use inference::InferenceEngine;
use protocol::{EngineStatus, WeightsResponse};
use storage::Storage;
use weights::WeightStore;

/// Shared runtime state injected into all `/api/*` HTTP route handlers.
pub(crate) struct AppState {
    pub(crate) engine: Arc<dyn InferenceEngine>,
    pub(crate) weights: Arc<WeightStore>,
    pub(crate) storage: Arc<Storage>,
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

    /// Builds a point-in-time [`WeightsResponse`] combining catalog entries, disk state, active
    /// downloads, and which weights entry is currently loaded and ready.
    pub(crate) fn weights_snapshot(&self) -> WeightsResponse {
        let active_name = self.active_weights_name();
        self.weights.snapshot(active_name.as_deref().unwrap_or(""))
    }
}
