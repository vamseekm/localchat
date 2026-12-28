use std::sync::Arc;

use axum::{
    extract::{Path as AxumPath, State},
    http::StatusCode,
};

use crate::{http_error::ApiError, state::AppState};

/// Handles `DELETE /api/attachments/{id}`, soft-deleting one unstaged draft attachment.
///
/// # Error responses
/// - `404 Not Found` if attachment `id` does not exist or is already soft-deleted.
/// - `409 Conflict` if attachment `id` is already bound to a sent message.
pub(crate) async fn handle(
    State(state): State<Arc<AppState>>,
    AxumPath(id): AxumPath<String>,
) -> Result<StatusCode, ApiError> {
    state.storage.delete_staged_attachment(&id).await?;
    Ok(StatusCode::NO_CONTENT)
}
