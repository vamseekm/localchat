use std::sync::Arc;

use axum::{Json, extract::State};
use protocol::ConversationSummary;

use crate::{http_error::ApiError, state::AppState};

/// Handles `GET /api/conversations`, listing all saved conversation summaries ordered by most
/// recently updated first.
pub(crate) async fn handle(
    State(state): State<Arc<AppState>>,
) -> Result<Json<Vec<ConversationSummary>>, ApiError> {
    Ok(Json(state.storage.list_conversations().await?))
}
