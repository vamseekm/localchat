use std::sync::Arc;

use axum::{
    Json,
    extract::{Path as AxumPath, State},
};
use protocol::WeightsResponse;

use crate::{http_error::ApiError, state::AppState};

/// Handles `POST /api/weights/{id}/pause`, stopping active transfers while keeping resumable
/// `.incomplete` state on disk and returning the updated weights list.
///
/// # Error responses
/// - `404 Not Found` if `id` is not in the catalog.
pub(crate) async fn handle(
    State(state): State<Arc<AppState>>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<WeightsResponse>, ApiError> {
    state.weights.pause_download(&id)?;
    Ok(Json(state.weights_snapshot()))
}
