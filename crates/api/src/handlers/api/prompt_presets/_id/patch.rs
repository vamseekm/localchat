use std::sync::Arc;

use axum::{
    Json,
    extract::{Path as AxumPath, State},
};
use protocol::{PromptPreset, UpdatePromptPresetRequest};

use crate::{http_error::ApiError, state::AppState, validated_json::ValidatedJson};

/// Handles `PATCH /api/prompt-presets/{id}`, updating an active prompt preset's `name` and/or
/// `prompt` and returning the updated [`PromptPreset`].
///
/// # Error responses
/// - `400 Bad Request` if `garde` validation rejects `req` or both fields are omitted.
/// - `404 Not Found` if `id` does not exist or is soft-deleted.
/// - `409 Conflict` if the updated name collides case-insensitively with another active preset.
pub(crate) async fn handle(
    State(state): State<Arc<AppState>>,
    AxumPath(id): AxumPath<String>,
    ValidatedJson(req): ValidatedJson<UpdatePromptPresetRequest>,
) -> Result<Json<PromptPreset>, ApiError> {
    Ok(Json(state.storage.update_prompt_preset(&id, req).await?))
}
