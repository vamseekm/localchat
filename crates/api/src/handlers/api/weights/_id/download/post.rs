use std::sync::Arc;

use axum::{
    Json,
    extract::{Path as AxumPath, State},
};
use protocol::WeightsResponse;

use crate::{http_error::ApiError, state::AppState};

/// Handles `POST /api/weights/{id}/download`, delegating download startup to
/// [`weights::WeightStore`] and returning the updated weights list.
///
/// # Error responses
/// - `404 Not Found` if `id` is not in the catalog.
/// - `500 Internal Server Error` if the weights cache directory cannot be created.
pub(crate) async fn handle(
    State(state): State<Arc<AppState>>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<WeightsResponse>, ApiError> {
    state.weights.start_download(&id)?;
    Ok(Json(state.weights_snapshot()))
}
