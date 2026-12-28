use std::sync::Arc;

use axum::{Json, extract::State};
use protocol::Settings;

use crate::{http_error::ApiError, state::AppState};

/// Handles `POST /api/settings/openai-api-key/rotate`, atomically generating and persisting a
/// fresh local OpenAI-compatible API key and returning updated [`Settings`].
///
/// # Error responses
/// - `500 Internal Server Error` if updating SQLite fails.
pub(crate) async fn handle(State(state): State<Arc<AppState>>) -> Result<Json<Settings>, ApiError> {
    let updated = state.storage.rotate_openai_api_key().await?;
    Ok(Json(state.hydrate_settings(updated)))
}
