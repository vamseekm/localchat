use std::sync::Arc;

use axum::{Json, extract::State};
use protocol::{Settings, SettingsPatch};

use crate::{http_error::ApiError, state::AppState, validated_json::ValidatedJson};

/// Handles `PATCH /api/settings`, validating and persisting partial settings updates and syncing
/// idle auto-unload and memory-fit context settings to runtime domain stores.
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
    let sync_context = patch.context_length.is_some() || patch.kv_cache_quant.is_some();
    let updated = state.storage.patch_settings(patch).await?;
    if sync_idle_unload {
        state.apply_idle_unload_minutes(updated.idle_unload_minutes);
    }
    if sync_context {
        state
            .weights
            .set_context_config(updated.context_length, updated.kv_cache_quant);
    }
    Ok(Json(state.hydrate_settings(updated)))
}
