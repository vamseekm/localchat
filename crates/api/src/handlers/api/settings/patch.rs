use std::sync::Arc;

use axum::{Json, extract::State};
use protocol::{Settings, SettingsPatch};

use crate::{http_error::ApiError, state::AppState, validated_json::ValidatedJson};

/// Handles `PATCH /api/settings`, validating and persisting partial settings updates.
///
/// # Error responses
/// - `400 Bad Request` if `garde` validation rejects `patch` or `active_conversation_id` is unknown.
/// - `409 Conflict` if a newer selection has already been saved.
/// - `500 Internal Server Error` if writing SQLite fails.
pub(crate) async fn handle(
    State(state): State<Arc<AppState>>,
    ValidatedJson(patch): ValidatedJson<SettingsPatch>,
) -> Result<Json<Settings>, ApiError> {
    Ok(Json(state.storage.patch_settings(patch).await?))
}
