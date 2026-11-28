use std::sync::Arc;

use axum::{
    Json,
    extract::State,
    response::{IntoResponse, Response},
};
use protocol::SettingsPatch;

use crate::{
    http_error::map_storage_error, state::AppState, validated_json::ValidatedJson,
};

/// Handles `PATCH /api/settings`, validating and persisting partial settings updates.
///
/// # Error responses
/// - `400 Bad Request` if `garde` validation rejects `patch` or `active_conversation_id` is unknown.
/// - `500 Internal Server Error` if writing SQLite fails.
pub(crate) async fn handle(
    State(state): State<Arc<AppState>>,
    ValidatedJson(patch): ValidatedJson<SettingsPatch>,
) -> Response {
    match state.storage.patch_settings(patch).await {
        Ok(settings) => Json(settings).into_response(),
        Err(err) => map_storage_error(err),
    }
}
