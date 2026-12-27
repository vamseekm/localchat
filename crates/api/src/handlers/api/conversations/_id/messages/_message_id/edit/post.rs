use std::sync::Arc;

use axum::{
    extract::{Path as AxumPath, State},
    http::StatusCode,
    response::Response,
};
use protocol::{ChatMessage, EditConversationMessageRequest, Role};

use crate::{
    http_error::ApiError,
    persisting_stream::{PersistTarget, PersistingStream},
    sse::{single_error_sse, sse_response},
    state::AppState,
    validated_json::ValidatedJson,
};

/// Handles `POST /api/conversations/{id}/messages/{message_id}/edit`, streaming a fresh reply from
/// the edited user prompt using current active weights and settings, and atomically soft-deleting
/// the original user prompt plus all downstream turns only when non-empty reply tokens commit.
///
/// # Error responses
/// - `400 Bad Request` if `message_id <= 0`, if `garde` validation rejects the request body, or if
///   `message_id` refers to an assistant message.
/// - `404 Not Found` if conversation `id` or active message `message_id` does not exist.
/// - `409 Conflict` if `expected_last_message_id` does not match the latest active message in the
///   conversation.
/// - Single SSE [`protocol::StreamEvent::Error`] frame if inference weights are not ready, leaving
///   SQLite unchanged.
pub(crate) async fn handle(
    State(state): State<Arc<AppState>>,
    AxumPath((id, message_id)): AxumPath<(String, i64)>,
    ValidatedJson(req): ValidatedJson<EditConversationMessageRequest>,
) -> Result<Response, ApiError> {
    // Reject non-positive path IDs before loading persisted settings or conversation history.
    if message_id <= 0 {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "message id must be positive",
        ));
    }

    // Load current settings and active conversation history.
    let settings = state.storage.get_settings().await?;
    let conversation = state.storage.get_conversation(&id).await?;

    // Check compare-and-swap against the latest active message before looking up `message_id` so
    // concurrent edits from another tab consistently surface 409 Conflict.
    let last_id = conversation.messages.last().map(|msg| msg.id);
    if let Some(expected) = req.expected_last_message_id
        && Some(expected) != last_id
    {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "The conversation changed. Reload the chat and try again.",
        ));
    }

    // Locate the edited user turn and reject missing or non-user message targets.
    let Some(target_idx) = conversation
        .messages
        .iter()
        .position(|msg| msg.id == message_id)
    else {
        return Err(ApiError::new(
            StatusCode::NOT_FOUND,
            format!("message `{message_id}` was not found"),
        ));
    };
    if conversation.messages[target_idx].role != Role::User {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "only user messages can be edited",
        ));
    }
    let Some(expected_last_message_id) = last_id else {
        return Err(ApiError::new(
            StatusCode::NOT_FOUND,
            format!("message `{message_id}` was not found"),
        ));
    };

    // Resolve the effective per-conversation system prompt atomically before streaming.
    let mut params = settings.generation_params();
    params.system_prompt = state
        .storage
        .resolve_conversation_system_prompt(&id)
        .await?;

    // Hold a turn activity lease across optional idle auto-reload and the full SSE stream.
    let turn_guard = state.engine.acquire_activity_guard();
    if let Err(message) = state
        .ensure_weights_ready_for_chat(settings.active_weight_id.as_deref())
        .await
    {
        return Ok(single_error_sse(message));
    }

    // Build prompt context from all earlier turns plus the trimmed edited user prompt.
    let user_content = req.content.trim().to_string();
    let mut prompt_messages: Vec<ChatMessage> = conversation.messages[..target_idx]
        .iter()
        .map(|msg| ChatMessage {
            role: msg.role,
            content: msg.content.clone(),
        })
        .collect();
    prompt_messages.push(ChatMessage {
        role: Role::User,
        content: user_content.clone(),
    });

    // Start streaming and commit soft-delete + edited turn + reply atomically only on flush.
    let weights_name = state
        .active_weights_name()
        .unwrap_or_else(|| state.engine.status().weights_name);
    let response = match state.start_chat_stream(
        prompt_messages,
        params,
        settings.enable_web_search,
        turn_guard,
    ) {
        Ok(rx) => sse_response(PersistingStream::new(
            rx,
            Arc::clone(&state.storage),
            PersistTarget::ReplaceFromUserMessage {
                conversation_id: id,
                target_message_id: message_id,
                expected_last_message_id,
                user_content,
            },
            weights_name,
            settings.active_weight_id,
        )),
        Err(message) => single_error_sse(message),
    };
    Ok(response)
}
