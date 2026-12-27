use std::sync::Arc;

use axum::{Json, extract::State};
use protocol::{Settings, SettingsPatch};

use crate::{http_error::ApiError, state::AppState, validated_json::ValidatedJson};

/// Handles `PATCH /api/settings`, validating and persisting partial settings updates and syncing
/// idle auto-unload changes to the inference engine.
///
/// # Error responses
/// - `400 Bad Request` if `garde` validation rejects `patch` or `active_conversation_id` is unknown.
/// - `409 Conflict` if a newer selection has already been saved.
/// - `500 Internal Server Error` if writing SQLite fails.
pub(crate) async fn handle(
    State(state): State<Arc<AppState>>,
    ValidatedJson(patch): ValidatedJson<SettingsPatch>,
) -> Result<Json<Settings>, ApiError> {
    let sync_idle_unload = patch.idle_unload_minutes.is_some();
    let updated = state.storage.patch_settings(patch).await?;
    if sync_idle_unload {
        state.apply_idle_unload_minutes(updated.idle_unload_minutes);
    }
    Ok(Json(updated))
}
