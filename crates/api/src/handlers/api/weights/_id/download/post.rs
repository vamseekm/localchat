use std::sync::Arc;

use axum::{
    Json,
    extract::{Path as AxumPath, State},
    response::{IntoResponse, Response},
};

use crate::{http_error::map_weight_error, state::AppState};

/// Handles `POST /api/weights/{id}/download`, delegating download startup to
/// [`weights::WeightStore`] and returning the updated weights list.
///
/// # Error responses
/// - `404 Not Found` if `id` is not in the catalog.
/// - `500 Internal Server Error` if the weights cache directory cannot be created.
pub(crate) async fn handle(
    State(state): State<Arc<AppState>>,
    AxumPath(id): AxumPath<String>,
) -> Response {
    if let Err(err) = state.weights.start_download(&id) {
        return map_weight_error(err);
    }
    Json(state.weights_snapshot()).into_response()
}
