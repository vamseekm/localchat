use std::sync::Arc;

use axum::{
    Json,
    extract::State,
    response::{IntoResponse, Response},
};

use crate::{http_error::map_storage_error, state::AppState};

/// Handles `GET /api/conversations`, listing all saved conversation summaries ordered by most
/// recently updated first.
pub(crate) async fn handle(State(state): State<Arc<AppState>>) -> Response {
    match state.storage.list_conversations().await {
        Ok(list) => Json(list).into_response(),
        Err(err) => map_storage_error(err),
    }
}
