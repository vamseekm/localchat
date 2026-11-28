use std::sync::Arc;

use inference::InferenceEngine;
use protocol::WeightsResponse;
use storage::Storage;
use weights::WeightStore;

/// Shared runtime state injected into all `/api/*` HTTP route handlers.
pub(crate) struct AppState {
    pub(crate) engine: Arc<dyn InferenceEngine>,
    pub(crate) weights: Arc<WeightStore>,
    pub(crate) storage: Arc<Storage>,
}

impl AppState {
    /// Returns the currently loaded weights display name from the in-process engine.
    pub(crate) fn active_weights_name(&self) -> String {
        self.engine.status().weights_name
    }

    /// Builds a point-in-time [`WeightsResponse`] combining catalog entries, disk state, active
    /// downloads, and which weights entry is currently loaded.
    pub(crate) fn weights_snapshot(&self) -> WeightsResponse {
        let active_name = self.active_weights_name();
        self.weights.snapshot(&active_name)
    }
}
