use std::sync::Arc;

use axum::{
    extract::{Path as AxumPath, State},
    http::StatusCode,
    response::Response,
};
use protocol::{RegenerateReplyRequest, Role};

use crate::{
    attachment_context::{append_sandbox_system_note, assemble_turn_context, to_sandbox_files},
    http_error::ApiError,
    persisting_stream::{PersistTarget, PersistingStream},
    sse::{single_error_sse, sse_response},
    state::AppState,
    validated_json::ValidatedJson,
};

/// Handles `POST /api/conversations/{id}/regenerate`, streaming a fresh replacement for the latest
/// assistant reply using current active weights, attachments, and settings, and atomically
/// soft-deleting the old reply only when non-empty replacement tokens commit to SQLite.
///
/// # Error responses
/// - `400 Bad Request` if `garde` validation rejects the request body, if the conversation does
///   not end with an assistant message, or if no user message precedes that assistant reply.
/// - `404 Not Found` if conversation `id` does not exist or is soft-deleted.
/// - `409 Conflict` if `expected_message_id` does not match the latest active assistant message.
/// - Single SSE [`protocol::StreamEvent::Error`] frame if inference weights are not ready, leaving
///   SQLite unchanged.
pub(crate) async fn handle(
    State(state): State<Arc<AppState>>,
    AxumPath(id): AxumPath<String>,
    body: Option<ValidatedJson<RegenerateReplyRequest>>,
) -> Result<Response, ApiError> {
    // Decode optional compare-and-swap precondition and load current settings and conversation.
    let req = body.map(|ValidatedJson(req)| req).unwrap_or_default();
    let settings = state.storage.get_settings().await?;
    let conversation = state.storage.get_conversation(&id).await?;

    // Guard tail shape: the latest active message must be an assistant reply preceded by a user turn.
    let Some(last) = conversation.messages.last() else {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "conversation has no assistant reply to regenerate",
        ));
    };
    if last.role != Role::Assistant {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "only the latest assistant reply can be regenerated",
        ));
    }
    if let Some(expected) = req.expected_message_id
        && expected != last.id
    {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "The last assistant reply changed. Reload the chat and try again.",
        ));
    }
    let prompt_rows = &conversation.messages[..conversation.messages.len() - 1];
    if !matches!(prompt_rows.last(), Some(prev) if prev.role == Role::User) {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "cannot regenerate without a preceding user message",
        ));
    }

    // Load active attachments and resolve the effective per-conversation system prompt atomically.
    let conv_attachments = state.storage.load_conversation_attachments(&id).await?;
    let mut params = settings.generation_params();
    params.system_prompt = state
        .storage
        .resolve_conversation_system_prompt(&id)
        .await?;

    let (prompt_messages, mounted) =
        assemble_turn_context(prompt_rows, &conv_attachments, None, params.context_length);
    append_sandbox_system_note(
        &mut params.system_prompt,
        state.python_tool_enabled(settings.enable_python),
        &mounted,
    );
    let sandbox_files = to_sandbox_files(&mounted);

    // Hold a turn activity lease across optional idle auto-reload and the full SSE stream.
    let turn_guard = state.engine.acquire_activity_guard();
    if let Err(message) = state
        .ensure_weights_ready_for_chat(settings.active_weight_id.as_deref())
        .await
    {
        return Ok(single_error_sse(message));
    }

    // Start streaming replacement reply excluding the superseded assistant turn.
    let expected_message_id = last.id;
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
            PersistTarget::ReplaceLastAssistant {
                conversation_id: id,
                expected_message_id,
            },
            weights_name,
            settings.active_weight_id,
        )),
        Err(message) => single_error_sse(message),
    };
    Ok(response)
}
