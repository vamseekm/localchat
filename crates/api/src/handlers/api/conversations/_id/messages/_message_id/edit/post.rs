use std::sync::Arc;

use axum::{
    extract::{Path as AxumPath, State},
    http::StatusCode,
    response::Response,
};
use protocol::{EditConversationMessageRequest, Role};

use crate::{
    attachment_context::{append_sandbox_system_note, assemble_turn_context, to_sandbox_files},
    http_error::ApiError,
    persisting_stream::{PersistTarget, PersistingStream},
    sse::{single_error_sse, sse_response},
    state::AppState,
    validated_json::ValidatedJson,
};

/// Handles `POST /api/conversations/{id}/messages/{message_id}/edit`, streaming a fresh reply from
/// the edited user prompt (with preserved or updated attachments) using current active weights and
/// settings, and atomically soft-deleting the original user prompt plus all downstream turns only
/// when non-empty reply tokens commit.
///
/// # Error responses
/// - `400 Bad Request` if `message_id <= 0`, if `garde` validation rejects the request body, if
///   `message_id` refers to an assistant message, or if requested attachments are invalid.
/// - `404 Not Found` if conversation `id` or active message `message_id` does not exist.
/// - `409 Conflict` if `expected_last_message_id` does not match the latest active message or if a
///   requested attachment belongs to another message.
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

    // Resolve and validate kept/added attachments for the edited turn before streaming begins.
    let user_content = req.content.trim().to_string();
    let target_attachments = state
        .storage
        .resolve_edit_attachments(&id, message_id, req.attachment_ids.as_deref())
        .await?;
    if user_content.is_empty() && target_attachments.is_empty() {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "must provide a message or at least one attachment",
        ));
    }
    // Hold a turn activity lease across optional idle auto-reload, vision checks, and the SSE stream.
    let turn_guard = state.engine.acquire_activity_guard();
    let edited_turn_has_images = target_attachments
        .iter()
        .any(|att| att.summary.kind.is_image());
    if edited_turn_has_images {
        if let Err(message) = state
            .ensure_weights_ready_for_chat(settings.active_weight_id.as_deref())
            .await
        {
            return Err(ApiError::new(StatusCode::BAD_REQUEST, message));
        }
        state.ensure_vision_supported()?;
    } else if let Err(message) = state
        .ensure_weights_ready_for_chat(settings.active_weight_id.as_deref())
        .await
    {
        return Ok(single_error_sse(message));
    }

    let all_attachments = state.storage.load_conversation_attachments(&id).await?;

    // Resolve the effective per-conversation system prompt atomically before streaming.
    let mut params = settings.generation_params();
    params.system_prompt = state
        .storage
        .resolve_conversation_system_prompt(&id)
        .await?;

    let supports_vision = state.engine.status().supports_vision;
    let (prompt_messages, mounted) = assemble_turn_context(
        &conversation.messages[..target_idx],
        &all_attachments,
        Some((&user_content, &target_attachments)),
        params.context_length,
        supports_vision,
    );
    append_sandbox_system_note(
        &mut params.system_prompt,
        state.python_tool_enabled(settings.enable_python),
        &mounted,
    );
    let sandbox_files = to_sandbox_files(&mounted);

    // Start streaming and commit soft-delete + edited turn + reply atomically only on flush.
    let weights_name = state
        .active_weights_name()
        .unwrap_or_else(|| state.engine.status().weights_name);
    let response = match state.start_chat_stream(
        prompt_messages,
        params,
        settings.enable_web_search,
        settings.enable_python,
        sandbox_files,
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
                attachment_ids: req.attachment_ids,
            },
            weights_name,
            settings.active_weight_id,
        )),
        Err(message) => single_error_sse(message),
    };
    Ok(response)
}
