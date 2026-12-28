use attachments::AttachmentError;
use axum::{
    http::StatusCode,
    response::{IntoResponse, Response},
};
use inference::UnloadError;
use sandbox::SandboxError;
use storage::StorageError;
use weights::WeightError;

/// Plain-text HTTP error response returned by `/api/*` handlers via `?`.
pub(crate) struct ApiError {
    status: StatusCode,
    message: String,
}

impl ApiError {
    /// Builds a plain-text HTTP error response with `status` and `message`.
    pub(crate) fn new(status: StatusCode, message: impl Into<String>) -> Self {
        Self {
            status,
            message: message.into(),
        }
    }
}

impl IntoResponse for ApiError {
    /// Converts this error into a plain-text Axum [`Response`].
    fn into_response(self) -> Response {
        (self.status, self.message).into_response()
    }
}

impl From<WeightError> for ApiError {
    /// Maps a domain [`WeightError`] into a plain-text HTTP `400`, `404`, `409`, `502`, or `500`
    /// response.
    fn from(err: WeightError) -> Self {
        let (status, msg) = match err {
            WeightError::InvalidInput(msg) => (StatusCode::BAD_REQUEST, msg),
            WeightError::NotFound(msg) => (StatusCode::NOT_FOUND, msg),
            WeightError::Conflict(msg) => (StatusCode::CONFLICT, msg),
            WeightError::Upstream(msg) => (StatusCode::BAD_GATEWAY, msg),
            WeightError::Internal(msg) => (StatusCode::INTERNAL_SERVER_ERROR, msg),
        };
        Self::new(status, msg)
    }
}

impl From<StorageError> for ApiError {
    /// Maps a domain [`StorageError`] into a plain-text HTTP `400`, `404`, `409`, or `500` response.
    fn from(err: StorageError) -> Self {
        let (status, msg) = match err {
            StorageError::SelectionChanged => (StatusCode::CONFLICT, err.to_string()),
            StorageError::Conflict(msg) => (StatusCode::CONFLICT, msg),
            StorageError::InvalidInput(msg) => (StatusCode::BAD_REQUEST, msg),
            StorageError::NotFound(msg) => (StatusCode::NOT_FOUND, msg),
            StorageError::Internal(msg) => (StatusCode::INTERNAL_SERVER_ERROR, msg),
        };
        Self::new(status, msg)
    }
}

impl From<SandboxError> for ApiError {
    /// Maps a domain [`SandboxError`] into a plain-text HTTP `400` or `500` response.
    fn from(err: SandboxError) -> Self {
        let (status, msg) = match err {
            SandboxError::InvalidInput(msg) => (StatusCode::BAD_REQUEST, msg),
            SandboxError::Internal(msg) => (StatusCode::INTERNAL_SERVER_ERROR, msg),
        };
        Self::new(status, msg)
    }
}

impl From<UnloadError> for ApiError {
    /// Maps an inference [`UnloadError`] into a plain-text HTTP `409` or `500` response.
    fn from(err: UnloadError) -> Self {
        let status = match err {
            UnloadError::Busy | UnloadError::Loading => StatusCode::CONFLICT,
            UnloadError::Internal(_) => StatusCode::INTERNAL_SERVER_ERROR,
        };
        Self::new(status, err.to_string())
    }
}

impl From<AttachmentError> for ApiError {
    /// Maps a domain [`AttachmentError`] into a plain-text HTTP `400`, `413`, `415`, `422`, or
    /// `500` response.
    fn from(err: AttachmentError) -> Self {
        let (status, msg) = match err {
            AttachmentError::InvalidInput(msg) => (StatusCode::BAD_REQUEST, msg),
            AttachmentError::UnsupportedMediaType(msg) => (StatusCode::UNSUPPORTED_MEDIA_TYPE, msg),
            AttachmentError::PayloadTooLarge(msg) => (StatusCode::PAYLOAD_TOO_LARGE, msg),
            AttachmentError::Unprocessable(msg) => (StatusCode::UNPROCESSABLE_ENTITY, msg),
            AttachmentError::Internal(msg) => (StatusCode::INTERNAL_SERVER_ERROR, msg),
        };
        Self::new(status, msg)
    }
}
