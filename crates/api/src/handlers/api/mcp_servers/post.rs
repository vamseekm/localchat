use std::sync::Arc;

use axum::{Json, extract::State, http::StatusCode};
use protocol::{CreateMcpServerRequest, McpServerView};

use crate::{
    http_error::ApiError,
    state::{AppState, to_mcp_config},
    validated_json::ValidatedJson,
};

/// Handles `POST /api/mcp-servers`, validating and persisting a local stdio MCP server, running
/// initial handshake and tool discovery when enabled, caching discovered tools, and returning
/// `201 Created` with the safe [`McpServerView`].
///
/// # Error responses
/// - `400 Bad Request` if `garde` validation rejects `req` or the active server cap (`32`) is
///   reached.
/// - `403 Forbidden` if the request violates loopback peer, `Host`, or `Origin` guards.
/// - `409 Conflict` if an active server with the same case-insensitive name already exists.
pub(crate) async fn handle(
    State(state): State<Arc<AppState>>,
    ValidatedJson(req): ValidatedJson<CreateMcpServerRequest>,
) -> Result<(StatusCode, Json<McpServerView>), ApiError> {
    let stored = state.storage.create_mcp_server(req).await?;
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
        .ok_or_else(|| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "MCP server missing"))?;
    Ok((StatusCode::CREATED, Json(view)))
}
