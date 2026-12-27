use std::sync::Arc;

use axum::{
    Json,
    extract::{Path as AxumPath, State},
};
use protocol::{Conversation, UpdateConversationRequest};

use crate::{http_error::ApiError, state::AppState, validated_json::ValidatedJson};

/// Handles `PATCH /api/conversations/{id}`, updating the conversation title and/or prompt
/// configuration and returning the updated [`Conversation`].
///
/// # Error responses
/// - `400 Bad Request` if `garde` validation rejects `req`, no field is changed, prompt fields are
///   mutually exclusive, or a referenced prompt preset does not exist.
/// - `404 Not Found` if `id` does not exist or is soft-deleted.
pub(crate) async fn handle(
    State(state): State<Arc<AppState>>,
    AxumPath(id): AxumPath<String>,
    ValidatedJson(req): ValidatedJson<UpdateConversationRequest>,
) -> Result<Json<Conversation>, ApiError> {
    Ok(Json(state.storage.update_conversation(&id, req).await?))
}
