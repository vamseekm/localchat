use std::sync::Arc;

use axum::{Json, extract::State};
use protocol::PromptPreset;

use crate::{http_error::ApiError, state::AppState};

/// Handles `GET /api/prompt-presets`, returning all active reusable prompt presets ordered
/// case-insensitively by name.
pub(crate) async fn handle(
    State(state): State<Arc<AppState>>,
) -> Result<Json<Vec<PromptPreset>>, ApiError> {
    Ok(Json(state.storage.list_prompt_presets().await?))
}
