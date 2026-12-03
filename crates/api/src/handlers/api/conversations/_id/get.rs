use std::sync::Arc;

use axum::{
    Json,
    extract::{Path as AxumPath, State},
};
use protocol::Conversation;

use crate::{http_error::ApiError, state::AppState};

/// Handles `GET /api/conversations/{id}`, returning the conversation and its ordered messages.
///
/// # Error responses
/// - `404 Not Found` if `id` does not exist.
pub(crate) async fn handle(
    State(state): State<Arc<AppState>>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<Conversation>, ApiError> {
    Ok(Json(state.storage.get_conversation(&id).await?))
}
