use std::sync::Arc;

use axum::{
    extract::{Path as AxumPath, State},
    http::StatusCode,
};

use crate::{http_error::ApiError, state::AppState};

/// Handles `DELETE /api/conversations/{id}`, soft-deleting the conversation and its messages.
///
/// # Error responses
/// - `404 Not Found` if `id` does not exist.
pub(crate) async fn handle(
    State(state): State<Arc<AppState>>,
    AxumPath(id): AxumPath<String>,
) -> Result<StatusCode, ApiError> {
    state.storage.delete_conversation(&id).await?;
    Ok(StatusCode::NO_CONTENT)
}
