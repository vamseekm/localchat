use axum::{
    http::StatusCode,
    response::{IntoResponse, Response},
};
use storage::StorageError;
use weights::WeightError;

/// Maps a domain [`WeightError`] into a plain-text HTTP `400`, `404`, `409`, `502`, or `500`
/// response.
pub(crate) fn map_weight_error(err: WeightError) -> Response {
    match err {
        WeightError::InvalidInput(msg) => (StatusCode::BAD_REQUEST, msg).into_response(),
        WeightError::NotFound(msg) => (StatusCode::NOT_FOUND, msg).into_response(),
        WeightError::Conflict(msg) => (StatusCode::CONFLICT, msg).into_response(),
        WeightError::Upstream(msg) => (StatusCode::BAD_GATEWAY, msg).into_response(),
        WeightError::Internal(msg) => (StatusCode::INTERNAL_SERVER_ERROR, msg).into_response(),
    }
}

/// Maps a domain [`StorageError`] into a plain-text HTTP `400`, `404`, or `500` response.
pub(crate) fn map_storage_error(err: StorageError) -> Response {
    match err {
        StorageError::InvalidInput(msg) => (StatusCode::BAD_REQUEST, msg).into_response(),
        StorageError::NotFound(msg) => (StatusCode::NOT_FOUND, msg).into_response(),
        StorageError::Internal(msg) => (StatusCode::INTERNAL_SERVER_ERROR, msg).into_response(),
    }
}
