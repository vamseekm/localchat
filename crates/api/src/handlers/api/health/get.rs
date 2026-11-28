use std::sync::Arc;

use axum::{Json, extract::State};
use protocol::HealthResponse;

use crate::state::AppState;

/// Handles `GET /api/health`, returning the in-process inference engine's readiness, active weights
/// name, and any unloaded, loading, or load-failure status message.
pub(crate) async fn handle(State(state): State<Arc<AppState>>) -> Json<HealthResponse> {
    Json(state.engine.status())
}
