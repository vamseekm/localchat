use axum::{
    http::StatusCode,
    response::{IntoResponse, Response},
};
use weights::WeightError;

/// Maps a domain [`WeightError`] into a plain-text HTTP `404`, `409`, or `500` response.
pub(crate) fn map_weight_error(err: WeightError) -> Response {
    match err {
        WeightError::NotFound(msg) => (StatusCode::NOT_FOUND, msg).into_response(),
        WeightError::Conflict(msg) => (StatusCode::CONFLICT, msg).into_response(),
        WeightError::Internal(msg) => (StatusCode::INTERNAL_SERVER_ERROR, msg).into_response(),
    }
}
