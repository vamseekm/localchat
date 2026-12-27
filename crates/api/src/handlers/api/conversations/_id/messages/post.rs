use std::sync::Arc;

use axum::{
    extract::{Path as AxumPath, State},
    response::Response,
};
use protocol::{ChatMessage, Role, SendConversationMessageRequest};

use crate::{
    http_error::ApiError,
    persisting_stream::{PersistTarget, PersistingStream},
    sse::{single_error_sse, sse_response},
    state::AppState,
    validated_json::ValidatedJson,
};

/// Handles `POST /api/conversations/{id}/messages`, persisting the user prompt, loading the saved
/// history and generation settings, and streaming assistant [`protocol::StreamEvent`] SSE frames
/// while saving the complete or stopped reply back to SQLite.
///
/// # Error responses
/// - `400 Bad Request` if `garde` validation rejects `req` (for example, blank `content`).
/// - `404 Not Found` if conversation `id` does not exist.
/// - Single SSE [`protocol::StreamEvent::Error`] frame if inference weights are not ready.
pub(crate) async fn handle(
    State(state): State<Arc<AppState>>,
    AxumPath(id): AxumPath<String>,
    ValidatedJson(req): ValidatedJson<SendConversationMessageRequest>,
) -> Result<Response, ApiError> {
    // Load current settings so sampling defaults and active weight ID stay consistent for this turn.
    let settings = state.storage.get_settings().await?;

    // Save the user message before inference starts so the prompt is preserved even if generation
    // fails or no weights are loaded.
    state
        .storage
        .append_message(
            &id,
            Role::User,
            &req.content,
            None,
            settings.active_weight_id.as_deref(),
        )
        .await?;

    // Reload the full saved conversation and resolve its effective system prompt atomically.
    let conversation = state.storage.get_conversation(&id).await?;
    let mut params = settings.generation_params();
    params.system_prompt = state
        .storage
        .resolve_conversation_system_prompt(&id)
        .await?;
    let messages: Vec<ChatMessage> = conversation
        .messages
        .into_iter()
        .map(|msg| ChatMessage {
            role: msg.role,
            content: msg.content,
        })
        .collect();

    // Hold a turn activity lease across optional idle auto-reload and the full SSE stream.
    let turn_guard = state.engine.acquire_activity_guard();
    if let Err(message) = state
        .ensure_weights_ready_for_chat(settings.active_weight_id.as_deref())
        .await
    {
        return Ok(single_error_sse(message));
    }

    // Start streaming and wrap the receiver so complete or stopped non-empty replies save once.
    let weights_name = state
        .active_weights_name()
        .unwrap_or_else(|| state.engine.status().weights_name);
    let response =
        match state.start_chat_stream(messages, params, settings.enable_web_search, turn_guard) {
            Ok(rx) => sse_response(PersistingStream::new(
                rx,
                Arc::clone(&state.storage),
                PersistTarget::Append {
                    conversation_id: id,
                },
                weights_name,
                settings.active_weight_id,
            )),
            Err(message) => single_error_sse(message),
        };
    Ok(response)
}
