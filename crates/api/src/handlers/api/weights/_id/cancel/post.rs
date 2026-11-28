use std::sync::Arc;

use axum::{
    Json,
    extract::{Path as AxumPath, State},
    response::{IntoResponse, Response},
};

use crate::{http_error::map_weight_error, state::AppState};

/// Handles `POST /api/weights/{id}/cancel`, delegating download cancellation and `.incomplete`
/// cleanup to [`weights::WeightStore`] and returning the updated weights list.
///
/// # Error responses
/// - `404 Not Found` if `id` is not in the catalog.
pub(crate) async fn handle(
    State(state): State<Arc<AppState>>,
    AxumPath(id): AxumPath<String>,
) -> Response {
    if let Err(err) = state.weights.cancel_download(&id) {
        return map_weight_error(err);
    }
    Json(state.weights_snapshot()).into_response()
}
