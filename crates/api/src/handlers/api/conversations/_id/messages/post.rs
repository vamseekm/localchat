use std::sync::Arc;

use axum::{
    extract::{Path as AxumPath, State},
    response::Response,
};
use protocol::{Role, SendConversationMessageRequest};

use crate::{
    attachment_context::{append_sandbox_system_note, assemble_turn_context, to_sandbox_files},
    http_error::ApiError,
    persisting_stream::{PersistTarget, PersistingStream},
    sse::{single_error_sse, sse_response},
    state::AppState,
    validated_json::ValidatedJson,
};

/// Handles `POST /api/conversations/{id}/messages`, persisting the user prompt and binding any
/// staged `attachment_ids`, loading the saved history, attachments, and generation settings, and
/// streaming assistant [`protocol::StreamEvent`] SSE frames while saving the complete or stopped
/// reply back to SQLite.
///
/// # Error responses
/// - `400 Bad Request` if `garde` validation rejects `req` or an attachment ID is missing/oversized.
/// - `404 Not Found` if conversation `id` does not exist.
/// - `409 Conflict` if a requested attachment is already bound to another message.
/// - Single SSE [`protocol::StreamEvent::Error`] frame if inference weights are not ready.
pub(crate) async fn handle(
    State(state): State<Arc<AppState>>,
    AxumPath(id): AxumPath<String>,
    ValidatedJson(req): ValidatedJson<SendConversationMessageRequest>,
) -> Result<Response, ApiError> {
    // Load current settings so sampling defaults and active weight ID stay consistent for this turn.
    let settings = state.storage.get_settings().await?;

    // Hold a turn activity lease across optional idle auto-reload, vision checks, and the SSE stream.
    let turn_guard = state.engine.acquire_activity_guard();
    let has_new_images = state
        .storage
        .attachments_include_image(&req.attachment_ids)
        .await?;
    if has_new_images {
        if let Err(message) = state
            .ensure_weights_ready_for_chat(settings.active_weight_id.as_deref())
            .await
        {
            return Err(ApiError::new(axum::http::StatusCode::BAD_REQUEST, message));
        }
        // Reject new user turns carrying images BEFORE persisting when active weights lack Vision,
        // preserving the composer draft and staged image attachments cleanly.
        state.ensure_vision_supported()?;
    }

    // Save the user message and bind any staged attachments before inference starts so the turn is
    // preserved even if generation fails or no weights are loaded.
    state
        .storage
        .append_message_with_attachments(
            &id,
            Role::User,
            &req.content,
            None,
            settings.active_weight_id.as_deref(),
            &[],
            &req.attachment_ids,
        )
        .await?;

    // Auto-reload idle-unloaded weights for text-only turns after saving the user turn.
    if !has_new_images
        && let Err(message) = state
            .ensure_weights_ready_for_chat(settings.active_weight_id.as_deref())
            .await
    {
        return Ok(single_error_sse(message));
    }

    // Reload the full saved conversation, active attachments, and effective system prompt.
    let conversation = state.storage.get_conversation(&id).await?;
    let conv_attachments = state.storage.load_conversation_attachments(&id).await?;
    let mut params = settings.generation_params();
    params.system_prompt = state
        .storage
        .resolve_conversation_system_prompt(&id)
        .await?;

    let supports_vision = state.engine.status().supports_vision;
    let (messages, mounted) = assemble_turn_context(
        &conversation.messages,
        &conv_attachments,
        None,
        params.context_length,
        supports_vision,
    );
    append_sandbox_system_note(
        &mut params.system_prompt,
        state.python_tool_enabled(settings.enable_python),
        &mounted,
    );
    let sandbox_files = to_sandbox_files(&mounted);

    // Start streaming and wrap the receiver so complete or stopped non-empty replies save once.
    let weights_name = state
        .active_weights_name()
        .unwrap_or_else(|| state.engine.status().weights_name);
    let response = match state.start_chat_stream(
        messages,
        params,
        settings.enable_web_search,
        settings.enable_python,
        sandbox_files,
        turn_guard,
    ) {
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
