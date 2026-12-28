use std::sync::Arc;

use axum::{
    extract::{Path as AxumPath, State},
    http::{HeaderValue, header},
    response::{IntoResponse, Response},
};

use crate::{http_error::ApiError, state::AppState};

/// Handles `GET /api/attachments/{id}/content`, serving validated binary image bytes with strict
/// MIME/sandbox security headers and immutable private caching.
///
/// # Error responses
/// - `404 Not Found` if attachment `id` does not exist, has been soft-deleted, or has no image
///   binary payload.
pub(crate) async fn handle(
    State(state): State<Arc<AppState>>,
    AxumPath(id): AxumPath<String>,
) -> Result<Response, ApiError> {
    let (media_type, bytes) = state.storage.get_attachment_content(&id).await?;
    let content_type = HeaderValue::from_str(&media_type)
        .unwrap_or_else(|_| HeaderValue::from_static("application/octet-stream"));

    Ok((
        [
            (header::CONTENT_TYPE, content_type),
            (
                header::X_CONTENT_TYPE_OPTIONS,
                HeaderValue::from_static("nosniff"),
            ),
            (
                header::CONTENT_SECURITY_POLICY,
                HeaderValue::from_static("default-src 'none'; sandbox"),
            ),
            (
                header::CACHE_CONTROL,
                HeaderValue::from_static("private, max-age=31536000, immutable"),
            ),
        ],
        bytes,
    )
        .into_response())
}
