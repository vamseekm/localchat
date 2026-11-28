use std::sync::Arc;

use axum::{Json, extract::State};
use protocol::WeightsResponse;

use crate::state::AppState;

/// Handles `GET /api/weights`, returning the catalog, weights cache directory, and live
/// download/active status for every weights entry.
pub(crate) async fn handle(State(state): State<Arc<AppState>>) -> Json<WeightsResponse> {
    Json(state.weights_snapshot())
}
