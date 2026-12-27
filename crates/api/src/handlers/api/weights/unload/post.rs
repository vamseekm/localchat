use std::sync::Arc;

use axum::{Json, extract::State};
use protocol::WeightsResponse;

use crate::{http_error::ApiError, state::AppState};

/// Handles `POST /api/weights/unload`, releasing loaded weights from memory, clearing the saved
/// `active_weight_id` while preserving `auto_load_last_weights`, and returning the updated weights
/// list.
///
/// # Error responses
/// - `409 Conflict` if a chat reply is currently streaming or weights are currently loading.
/// - `500 Internal Server Error` if unloading fails or clearing `active_weight_id` in SQLite fails.
pub(crate) async fn handle(
    State(state): State<Arc<AppState>>,
) -> Result<Json<WeightsResponse>, ApiError> {
    state.engine.unload_weights().await?;
    if state.protected_weights_name().is_none() {
        state.storage.set_active_weight_id(None).await?;
    }
    Ok(Json(state.weights_snapshot()))
}
