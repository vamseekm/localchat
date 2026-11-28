use std::sync::Arc;

use axum::{
    Json,
    extract::{Path as AxumPath, State},
    response::{IntoResponse, Response},
};

use crate::{
    http_error::{map_storage_error, map_weight_error},
    state::AppState,
};

/// Handles `DELETE /api/weights/{id}`, delegating deletion and active/download guards to
/// [`weights::WeightStore`] and returning the updated weights list.
///
/// # Error responses
/// - `404 Not Found` if `id` is not in the catalog.
/// - `409 Conflict` if the weights entry is currently active/loading or has an active download job.
/// - `500 Internal Server Error` if deleting the cached GGUF or MLX files fails.
pub(crate) async fn handle(
    State(state): State<Arc<AppState>>,
    AxumPath(id): AxumPath<String>,
) -> Response {
    let protected_weights = state.protected_weights_name();
    if let Err(err) = state
        .weights
        .delete(&id, protected_weights.as_deref().unwrap_or(""))
    {
        return map_weight_error(err);
    }
    if let Err(err) = state.storage.clear_active_weight_if_matches(&id).await {
        return map_storage_error(err);
    }
    Json(state.weights_snapshot()).into_response()
}
