use std::sync::Arc;

use axum::{
    Json,
    extract::{Path as AxumPath, State},
    response::{IntoResponse, Response},
};
use protocol::UpdateConversationRequest;

use crate::{
    http_error::map_storage_error, state::AppState, validated_json::ValidatedJson,
};

/// Handles `PATCH /api/conversations/{id}`, updating the conversation title and returning the
/// updated [`protocol::Conversation`].
///
/// # Error responses
/// - `400 Bad Request` if `garde` validation rejects `req.title`.
/// - `404 Not Found` if `id` does not exist.
pub(crate) async fn handle(
    State(state): State<Arc<AppState>>,
    AxumPath(id): AxumPath<String>,
    ValidatedJson(req): ValidatedJson<UpdateConversationRequest>,
) -> Response {
    match state.storage.rename_conversation(&id, &req.title).await {
        Ok(conversation) => Json(conversation).into_response(),
        Err(err) => map_storage_error(err),
    }
}
