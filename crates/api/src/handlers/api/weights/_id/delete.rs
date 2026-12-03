use std::sync::Arc;

use axum::{
    Json,
    extract::{Path as AxumPath, State},
};
use protocol::WeightsResponse;

use crate::{http_error::ApiError, state::AppState};

/// Handles `DELETE /api/weights/{id}`, delegating deletion and active/download guards to
/// [`weights::WeightStore`] and returning the updated weights list.
///
/// # Error responses
/// - `404 Not Found` if `id` is not in the catalog.
/// - `409 Conflict` if the weights entry is currently active/loading or has an active download job.
/// - `500 Internal Server Error` if deleting the cached GGUF file fails.
pub(crate) async fn handle(
    State(state): State<Arc<AppState>>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<WeightsResponse>, ApiError> {
    let protected_weights = state.protected_weights_name();
    state
        .weights
        .delete(&id, protected_weights.as_deref().unwrap_or(""))?;
    state.storage.clear_active_weight_if_matches(&id).await?;
    Ok(Json(state.weights_snapshot()))
}
