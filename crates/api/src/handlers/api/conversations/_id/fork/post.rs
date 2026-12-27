use std::sync::Arc;

use axum::{
    Json,
    extract::{Path as AxumPath, State},
    http::{HeaderMap, StatusCode},
};
use protocol::{Conversation, ForkConversationRequest};

use crate::{http_error::ApiError, state::AppState, validated_json::ValidatedJson};

/// Handles `POST /api/conversations/{id}/fork`, cloning active history up to `message_id` into a
/// new independent conversation and returning `201 Created` with the created [`Conversation`].
///
/// Assistant targets clone active messages inclusively (`id <= message_id`), whereas user targets
/// clone strictly prior active context (`id < message_id`) so callers can prefill the prompt for
/// editing.
///
/// # Error responses
/// - `400 Bad Request` if `garde` validation rejects the request body or `Idempotency-Key` is not
///   a valid UUID.
/// - `404 Not Found` if conversation `id` or target `message_id` does not exist or is
///   soft-deleted.
pub(crate) async fn handle(
    State(state): State<Arc<AppState>>,
    AxumPath(id): AxumPath<String>,
    headers: HeaderMap,
    ValidatedJson(req): ValidatedJson<ForkConversationRequest>,
) -> Result<(StatusCode, Json<Conversation>), ApiError> {
    // Parse optional Idempotency-Key header and read current active weights for the forked thread.
    let key = headers
        .get("Idempotency-Key")
        .map(|value| value.to_str())
        .transpose()
        .map_err(|_| ApiError::new(StatusCode::BAD_REQUEST, "Invalid fork key"))?;
    let active_weight_id = state
        .storage
        .get_settings()
        .await
        .ok()
        .and_then(|settings| settings.active_weight_id);

    // Clone the source conversation atomically and return 201 Created with the new thread.
    let conversation = state
        .storage
        .fork_conversation(
            &id,
            req.message_id,
            req.title.as_deref(),
            active_weight_id.as_deref(),
            key,
        )
        .await?;
    Ok((StatusCode::CREATED, Json(conversation)))
}
