use std::sync::Arc;

use axum::{
    Json,
    extract::{Path as AxumPath, State},
    http::StatusCode,
};
use protocol::McpServerView;

use crate::{
    http_error::ApiError,
    state::{AppState, to_mcp_config},
};

/// Handles `POST /api/mcp-servers/{id}/refresh`, forcing a fresh MCP `initialize` handshake and
/// `tools/list` discovery on an enabled server, updating cached tool metadata on success, and
/// returning the updated [`McpServerView`].
///
/// # Error responses
/// - `400 Bad Request` if the server is disabled.
/// - `403 Forbidden` if the request violates loopback guards.
/// - `404 Not Found` if `id` does not exist or is soft-deleted.
pub(crate) async fn handle(
    State(state): State<Arc<AppState>>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<McpServerView>, ApiError> {
    let stored = state.storage.get_mcp_server(&id).await?;
    if !stored.enabled {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "Enable the MCP server before refreshing its tools.",
        ));
    }

    // Ensure the manager has the latest persisted row before forcing a fresh discovery pass.
    if state.mcp.view(&id).is_none() {
        let _ = state.mcp.upsert_config(to_mcp_config(&stored)).await;
    }

    if let Ok(tools) = state.mcp.refresh_server(&id).await {
        let _ = state
            .storage
            .update_mcp_server_cached_tools(&id, &tools)
            .await;
    }

    let view = state
        .mcp
        .view(&id)
        .ok_or_else(|| ApiError::new(StatusCode::NOT_FOUND, "MCP server not found"))?;
    Ok(Json(view))
}
