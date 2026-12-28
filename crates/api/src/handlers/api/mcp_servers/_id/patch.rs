use std::sync::Arc;

use axum::{
    Json,
    extract::{Path as AxumPath, State},
    http::StatusCode,
};
use protocol::{McpServerView, UpdateMcpServerRequest};

use crate::{
    http_error::ApiError,
    state::{AppState, to_mcp_config},
    validated_json::ValidatedJson,
};

/// Handles `PATCH /api/mcp-servers/{id}`, updating persisted configuration, stopping any running
/// child process when disabled or reconfigured, rediscovering tools when enabled and uncached, and
/// returning the updated [`McpServerView`].
///
/// # Error responses
/// - `400 Bad Request` if `garde` validation fails, all fields are omitted, or an environment
///   patch asks to preserve an unknown key.
/// - `403 Forbidden` if the request violates loopback guards.
/// - `404 Not Found` if `id` does not exist or is soft-deleted.
/// - `409 Conflict` if the renamed server collides case-insensitively with another active server.
pub(crate) async fn handle(
    State(state): State<Arc<AppState>>,
    AxumPath(id): AxumPath<String>,
    ValidatedJson(req): ValidatedJson<UpdateMcpServerRequest>,
) -> Result<Json<McpServerView>, ApiError> {
    let stored = state.storage.update_mcp_server(&id, req).await?;
    let needs_discovery = state.mcp.upsert_config(to_mcp_config(&stored)).await;

    if needs_discovery && let Ok(tools) = state.mcp.refresh_server(&stored.id).await {
        let _ = state
            .storage
            .update_mcp_server_cached_tools(&stored.id, &tools)
            .await;
    }

    let view = state
        .mcp
        .view(&stored.id)
        .ok_or_else(|| ApiError::new(StatusCode::NOT_FOUND, "MCP server not found"))?;
    Ok(Json(view))
}
