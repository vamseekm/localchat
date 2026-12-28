use std::sync::Arc;

use axum::{
    extract::{Path as AxumPath, State},
    http::StatusCode,
};

use crate::{http_error::ApiError, state::AppState};

/// Handles `DELETE /api/mcp-servers/{id}`, soft-deleting the server and wiping stored environment
/// secrets in SQLite, stopping any running child process group cleanly, and returning
/// `204 No Content`.
///
/// # Error responses
/// - `403 Forbidden` if the request violates loopback guards.
/// - `404 Not Found` if `id` does not exist or is already soft-deleted.
pub(crate) async fn handle(
    State(state): State<Arc<AppState>>,
    AxumPath(id): AxumPath<String>,
) -> Result<StatusCode, ApiError> {
    state.storage.delete_mcp_server(&id).await?;
    state.mcp.remove_server(&id).await;
    Ok(StatusCode::NO_CONTENT)
}
