use std::sync::Arc;

use axum::{
    Json,
    extract::State,
    http::StatusCode,
    response::{IntoResponse, Response},
};
use protocol::CreateConversationRequest;

use crate::{
    http_error::map_storage_error, state::AppState, validated_json::ValidatedJson,
};

/// Handles `POST /api/conversations`, creating a new persisted conversation with an optional title
/// and returning `201 Created` with the created [`protocol::Conversation`].
pub(crate) async fn handle(
    State(state): State<Arc<AppState>>,
    body: Option<ValidatedJson<CreateConversationRequest>>,
) -> Response {
    // Use default title options when the request omits a body, and tag with current active weights.
    let req = body.map(|ValidatedJson(req)| req).unwrap_or_default();
    let active_weight_id = state
        .storage
        .get_settings()
        .await
        .ok()
        .and_then(|settings| settings.active_weight_id);

    // Insert the new conversation row and return 201 Created.
    match state
        .storage
        .create_conversation(req.title.as_deref(), active_weight_id.as_deref())
        .await
    {
        Ok(conversation) => (StatusCode::CREATED, Json(conversation)).into_response(),
        Err(err) => map_storage_error(err),
    }
}
