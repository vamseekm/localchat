use std::sync::Arc;

use axum::{Json, extract::State};
use protocol::WeightHealthResponse;

use crate::state::AppState;

/// Handles `GET /api/weights/status`, returning the in-process inference engine's loaded-weights
/// readiness, active weights name, and any unloaded, loading, or load-failure message.
pub(crate) async fn handle(State(state): State<Arc<AppState>>) -> Json<WeightHealthResponse> {
    Json(state.engine.status())
}
