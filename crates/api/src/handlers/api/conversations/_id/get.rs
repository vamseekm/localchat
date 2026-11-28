use std::sync::Arc;

use axum::{
    Json,
    extract::{Path as AxumPath, State},
    response::{IntoResponse, Response},
};

use crate::{http_error::map_storage_error, state::AppState};

/// Handles `GET /api/conversations/{id}`, returning the conversation and its ordered messages.
///
/// # Error responses
/// - `404 Not Found` if `id` does not exist.
pub(crate) async fn handle(
    State(state): State<Arc<AppState>>,
    AxumPath(id): AxumPath<String>,
) -> Response {
    match state.storage.get_conversation(&id).await {
        Ok(conversation) => Json(conversation).into_response(),
        Err(err) => map_storage_error(err),
    }
}
