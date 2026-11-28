use std::sync::Arc;

use axum::{
    Router,
    routing::{delete, get, post},
};
use inference::{EngineRouter, InferenceEngine};
use weights::WeightStore;

use crate::{config::ApiConfig, handlers, state::AppState};

/// Entry point for building the `lchat` `/api/*` router.
pub struct ApiServer;

impl ApiServer {
    /// Builds the `/api/*` router backed by the configured (or default) [`InferenceEngine`] and
    /// [`WeightStore`].
    pub fn build(config: ApiConfig) -> Router {
        let engine: Arc<dyn InferenceEngine> = config
            .engine
            .unwrap_or_else(|| Arc::new(EngineRouter::new()));
        let weights = config
            .weights
            .unwrap_or_else(|| Arc::new(WeightStore::default()));

        let state = Arc::new(AppState { engine, weights });

        Router::new()
            .route("/api/health", get(handlers::api::health::get::handle))
            .route("/api/chat", post(handlers::api::chat::post::handle))
            .route("/api/weights", get(handlers::api::weights::get::handle))
            .route(
                "/api/weights/{id}/download",
                post(handlers::api::weights::_id::download::post::handle),
            )
            .route(
                "/api/weights/{id}/cancel",
                post(handlers::api::weights::_id::cancel::post::handle),
            )
            .route(
                "/api/weights/{id}/load",
                post(handlers::api::weights::_id::load::post::handle),
            )
            .route(
                "/api/weights/{id}",
                delete(handlers::api::weights::_id::delete::handle),
            )
            .with_state(state)
    }
}
