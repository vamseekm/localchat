use std::sync::Arc;

use axum::{Json, extract::State, http::StatusCode};
use protocol::{CreatePromptPresetRequest, PromptPreset};

use crate::{http_error::ApiError, state::AppState, validated_json::ValidatedJson};

/// Handles `POST /api/prompt-presets`, validating and creating a reusable prompt preset and
/// returning `201 Created`.
///
/// # Error responses
/// - `400 Bad Request` if `garde` validation rejects `name` or `prompt`.
/// - `409 Conflict` if an active preset with the same case-insensitive name already exists.
pub(crate) async fn handle(
    State(state): State<Arc<AppState>>,
    ValidatedJson(req): ValidatedJson<CreatePromptPresetRequest>,
) -> Result<(StatusCode, Json<PromptPreset>), ApiError> {
    let preset = state.storage.create_prompt_preset(req).await?;
    Ok((StatusCode::CREATED, Json(preset)))
}
