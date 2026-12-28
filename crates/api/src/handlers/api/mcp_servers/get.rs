use std::sync::Arc;

use axum::{Json, extract::State};
use protocol::McpServerView;

use crate::{http_error::ApiError, state::AppState};

/// Handles `GET /api/mcp-servers`, returning safe wire views (masked `env_keys`, live status, and
/// discovered tools) for all active configured local MCP servers.
pub(crate) async fn handle(
    State(state): State<Arc<AppState>>,
) -> Result<Json<Vec<McpServerView>>, ApiError> {
    Ok(Json(state.mcp.views()))
}
