use std::sync::Arc;

use axum::{
    Json,
    extract::{Path as AxumPath, State},
    http::StatusCode,
};
use protocol::WeightsResponse;

use crate::{http_error::ApiError, state::AppState};

/// Handles `POST /api/weights/{id}/load`, resolving the verified local checkpoint via
/// [`weights::WeightStore`], passing it to the in-process inference engine, and returning the
/// updated weights list.
///
/// # Error responses
/// - `404 Not Found` if `id` is not in the catalog.
/// - `409 Conflict` if the weights entry is still downloading or has not been downloaded yet.
/// - `500 Internal Server Error` if the inference engine fails to load the weights.
pub(crate) async fn handle(
    State(state): State<Arc<AppState>>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<WeightsResponse>, ApiError> {
    // Resolve cached files and load the checkpoint into the in-process inference engine.
    let target = state.resolve_weights_target(&id)?;
    state.engine.load_weights(target).await.map_err(|err| {
        ApiError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("Failed to load weights: {err}"),
        )
    })?;

    // Persist the loaded weights ID so startup restore can reload it next time.
    state.storage.set_active_weight_id(Some(id)).await?;

    Ok(Json(state.weights_snapshot()))
}
