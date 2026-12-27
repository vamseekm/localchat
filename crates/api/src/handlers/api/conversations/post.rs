use std::sync::Arc;

use axum::{
    Json,
    extract::State,
    http::{HeaderMap, StatusCode},
};
use protocol::{Conversation, CreateConversationRequest};

use crate::{http_error::ApiError, state::AppState, validated_json::ValidatedJson};

/// Handles `POST /api/conversations`, creating a new persisted conversation with an optional
/// title, prompt preset link, or custom system prompt and returning `201 Created` with the created
/// [`Conversation`].
pub(crate) async fn handle(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    body: Option<ValidatedJson<CreateConversationRequest>>,
) -> Result<(StatusCode, Json<Conversation>), ApiError> {
    // Use default options when the request omits a body, and tag with current active weights.
    let req = body.map(|ValidatedJson(req)| req).unwrap_or_default();
    let active_weight_id = state
        .storage
        .get_settings()
        .await
        .ok()
        .and_then(|settings| settings.active_weight_id);

    // Insert the new conversation row and return 201 Created.
    let key = headers
        .get("Idempotency-Key")
        .map(|value| value.to_str())
        .transpose()
        .map_err(|_| ApiError::new(StatusCode::BAD_REQUEST, "Invalid creation key"))?;
    let conversation = state
        .storage
        .create_conversation_with_key(req, active_weight_id.as_deref(), key)
        .await?;
    Ok((StatusCode::CREATED, Json(conversation)))
}
