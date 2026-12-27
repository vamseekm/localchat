use std::sync::Arc;

use axum::{
    extract::{Path as AxumPath, State},
    http::StatusCode,
};

use crate::{http_error::ApiError, state::AppState};

/// Handles `DELETE /api/prompt-presets/{id}`, soft-deleting the active preset while preserving its
/// prompt text on active referencing conversations, and returning `204 No Content`.
///
/// # Error responses
/// - `404 Not Found` if `id` does not exist or is already soft-deleted.
pub(crate) async fn handle(
    State(state): State<Arc<AppState>>,
    AxumPath(id): AxumPath<String>,
) -> Result<StatusCode, ApiError> {
    state.storage.delete_prompt_preset(&id).await?;
    Ok(StatusCode::NO_CONTENT)
}
