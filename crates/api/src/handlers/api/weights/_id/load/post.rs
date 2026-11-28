use std::sync::Arc;

use axum::{
    Json,
    extract::{Path as AxumPath, State},
    http::StatusCode,
    response::{IntoResponse, Response},
};
use inference::WeightsTarget;

use crate::{
    http_error::{map_storage_error, map_weight_error},
    state::AppState,
};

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
) -> Response {
    // Resolve and verify the local cached files for the requested catalog weights ID.
    let resolved = match state.weights.resolve_loadable(&id) {
        Ok(resolved) => resolved,
        Err(err) => return map_weight_error(err),
    };

    // Load the resolved checkpoint into the in-process inference engine.
    let target = WeightsTarget {
        name: resolved.name,
        format: resolved.format,
        path: resolved.path,
    };

    if let Err(err) = state.engine.load_weights(target).await {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("Failed to load weights: {err}"),
        )
            .into_response();
    }

    // Persist the loaded weights ID so startup restore can reload it next time.
    if let Err(err) = state.storage.set_active_weight_id(Some(id)).await {
        return map_storage_error(err);
    }

    Json(state.weights_snapshot()).into_response()
}
