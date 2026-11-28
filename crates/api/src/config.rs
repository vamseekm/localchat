use std::sync::Arc;

use inference::InferenceEngine;
use weights::WeightStore;

/// Configuration for building the `lchat` HTTP API backed by the embedded in-process engine.
#[derive(Default)]
pub struct ApiConfig {
    pub(crate) weights: Option<Arc<WeightStore>>,
    pub(crate) engine: Option<Arc<dyn InferenceEngine>>,
}

impl ApiConfig {
    /// Creates an [`ApiConfig`] using the default [`WeightStore`] (shared Hugging Face Hub cache
    /// and default catalog) and embedded [`inference::EngineRouter`].
    pub fn new() -> Self {
        Self::default()
    }

    /// Supplies a custom [`WeightStore`] instead of constructing [`WeightStore::default`].
    pub fn with_weights(mut self, weights: Arc<WeightStore>) -> Self {
        self.weights = Some(weights);
        self
    }

    /// Supplies a custom [`InferenceEngine`] implementation instead of constructing a default
    /// [`inference::EngineRouter`].
    pub fn with_engine(mut self, engine: Arc<dyn InferenceEngine>) -> Self {
        self.engine = Some(engine);
        self
    }
}
