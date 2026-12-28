use std::sync::Arc;

use axum::{
    Json,
    extract::{Path as AxumPath, State},
};
use protocol::AttachmentDetail;

use crate::{http_error::ApiError, state::AppState};

/// Handles `GET /api/attachments/{id}`, returning one active attachment's metadata and full
/// extracted text for read-only preview.
///
/// # Error responses
/// - `404 Not Found` if attachment `id` does not exist or has been soft-deleted.
pub(crate) async fn handle(
    State(state): State<Arc<AppState>>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<AttachmentDetail>, ApiError> {
    let detail = state.storage.get_attachment(&id).await?;
    Ok(Json(detail))
}
