use std::sync::Arc;

use axum::{
    Extension, Json,
    extract::State,
    response::{IntoResponse, Response},
};
use protocol::{EngineStatus, OpenAiChatCompletionRequest};

use crate::{
    openai::{
        error::{OpenAiApiError, OpenAiValidatedJson},
        guard::AuthorizedOpenAiSettings,
        translate,
    },
    state::AppState,
};

/// Handles `POST /v1/chat/completions`, running direct single-pass local inference against the
/// active weights (auto-reloading idle-unloaded weights when matched) and returning either a JSON
/// completion or an uncompressed OpenAI SSE stream.
///
/// # Error responses
/// - `404` / `403` / `401` enforced by `/v1/*` access-guard middleware.
/// - `400 invalid_request_error` on malformed JSON, failed `garde` validation, or prompt overflow.
/// - `404 model_not_found` when `model` does not match active weights or supported aliases.
/// - `503` when weights are loading (`Retry-After: 2`), unloaded, failed, or switched mid-request.
pub(crate) async fn handle(
    State(state): State<Arc<AppState>>,
    Extension(AuthorizedOpenAiSettings(settings)): Extension<AuthorizedOpenAiSettings>,
    OpenAiValidatedJson(req): OpenAiValidatedJson<OpenAiChatCompletionRequest>,
) -> Result<Response, OpenAiApiError> {
    // Phase 1: Pin an activity lease first so idle or manual unload cannot race readiness checks.
    let guard = state.engine.acquire_activity_guard();
    let model_id = translate::resolve_chat_model(&state, &settings, &req.model).await?;

    // Phase 2: Translate OpenAI messages, caller tools, and overrides without web UI defaults.
    let (messages, params) = translate::build_inference_inputs(&req, &settings)?;

    // Phase 3: Dispatch directly to `InferenceEngine::stream_chat` (never `ToolRegistry::run_chat`).
    let rx = state.engine.stream_chat(messages, params).map_err(|err| {
        match state.engine.status().status {
            EngineStatus::Loading => OpenAiApiError::model_loading(),
            EngineStatus::Failed => OpenAiApiError::weights_failed(err),
            _ => OpenAiApiError::model_not_loaded(err),
        }
    })?;

    // Phase 4: Stream uncompressed OpenAI SSE chunks or collect a full JSON completion.
    if req.stream {
        let include_usage = req
            .stream_options
            .as_ref()
            .is_some_and(|opts| opts.include_usage);
        return Ok(translate::stream_completion_response(
            rx,
            guard,
            model_id,
            include_usage,
        ));
    }

    let completion = translate::collect_completion(guard, rx, model_id).await?;
    Ok(Json(completion).into_response())
}
