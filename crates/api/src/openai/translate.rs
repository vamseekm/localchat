//! Translation between OpenAI `/v1/*` contracts and `localchat`'s in-process [`InferenceEngine`],
//! including model resolution, request mapping, incremental `<think>` splitting, and SSE streaming.

use std::collections::{HashMap, VecDeque};
use std::convert::Infallible;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::task::{Context, Poll};
use std::time::{SystemTime, UNIX_EPOCH};

use axum::response::{
    IntoResponse, Response,
    sse::{Event, KeepAlive, Sse},
};
use futures::{Stream, StreamExt, channel::mpsc::UnboundedReceiver};
use inference::ActivityGuard;
use protocol::{
    ContextUsage, EngineStatus, GenerationParams, InferenceEvent, InferenceMessage,
    OpenAiAssistantMessage, OpenAiChatChoice, OpenAiChatChunkChoice, OpenAiChatCompletionChunk,
    OpenAiChatCompletionRequest, OpenAiChatCompletionResponse, OpenAiChatDelta, OpenAiChatRole,
    OpenAiFunctionCall, OpenAiFunctionCallDelta, OpenAiModelListResponse, OpenAiModelObject,
    OpenAiStop, OpenAiToolCall, OpenAiToolCallDelta, OpenAiToolChoice, OpenAiUsage, Settings,
    THINK_CLOSE_TAG, THINK_OPEN_TAG, ToolCall, ToolDefinition,
};

use crate::{
    openai::error::{OpenAiApiError, inference_error_envelope, weights_switched_envelope},
    state::AppState,
};

/// Current availability of local weights as seen by `/v1/models` and `/v1/chat/completions`.
pub(crate) enum AvailableModel {
    Ready { id: String, display_name: String },
    IdleUnloaded { id: String, display_name: String },
    Loading,
    NoneLoaded,
    Failed(String),
}

/// Inspects the inference engine, weights snapshot, and persisted settings to determine which
/// single local weights model (if any) is currently available over `/v1/*`.
pub(crate) fn inspect_available_model(state: &AppState, settings: &Settings) -> AvailableModel {
    let health = state.engine.status();
    match health.status {
        EngineStatus::Loading => AvailableModel::Loading,
        EngineStatus::Failed => AvailableModel::Failed(
            health
                .error
                .unwrap_or_else(|| "Weights failed to load.".to_string()),
        ),
        EngineStatus::Ready => {
            let active_id = active_variant_id(state).unwrap_or_else(|| health.weights_name.clone());
            AvailableModel::Ready {
                id: active_id,
                display_name: health.weights_name,
            }
        }
        EngineStatus::Unloaded => {
            if state.engine.was_idle_unloaded()
                && let Some(weight_id) = settings.active_weight_id.as_deref()
                && let Ok(target) = state.resolve_weights_target(weight_id)
            {
                return AvailableModel::IdleUnloaded {
                    id: weight_id.to_string(),
                    display_name: target.name,
                };
            }
            AvailableModel::NoneLoaded
        }
    }
}

/// Builds the `GET /v1/models` payload for the current engine state.
///
/// # Errors
/// Returns `503 model_loading` with `Retry-After: 2` while weights are loading.
pub(crate) fn list_models(
    state: &AppState,
    settings: &Settings,
) -> Result<OpenAiModelListResponse, OpenAiApiError> {
    let created = now_unix_secs();
    match inspect_available_model(state, settings) {
        AvailableModel::Loading => Err(OpenAiApiError::model_loading()),
        AvailableModel::Ready { id, .. } | AvailableModel::IdleUnloaded { id, .. } => Ok(
            OpenAiModelListResponse::new(vec![OpenAiModelObject::new(id, created)]),
        ),
        AvailableModel::NoneLoaded | AvailableModel::Failed(_) => {
            Ok(OpenAiModelListResponse::new(Vec::new()))
        }
    }
}

/// Resolves `GET /v1/models/{id}` against the currently available local weights.
///
/// # Errors
/// Returns `503 model_loading` while weights are loading or `404 model_not_found` when no model is
/// available or `requested_id` does not match the active weights or supported aliases.
pub(crate) fn get_model(
    state: &AppState,
    settings: &Settings,
    requested_id: &str,
) -> Result<OpenAiModelObject, OpenAiApiError> {
    let created = now_unix_secs();
    match inspect_available_model(state, settings) {
        AvailableModel::Loading => Err(OpenAiApiError::model_loading()),
        AvailableModel::Ready { id, display_name }
        | AvailableModel::IdleUnloaded { id, display_name } => {
            if matches_model_identifier(requested_id, &id, &display_name) {
                Ok(OpenAiModelObject::new(id, created))
            } else {
                Err(OpenAiApiError::model_not_found(requested_id, Some(&id)))
            }
        }
        AvailableModel::NoneLoaded | AvailableModel::Failed(_) => {
            Err(OpenAiApiError::model_not_found(requested_id, None))
        }
    }
}

/// Verifies `req_model` against the active weights (auto-reloading idle-unloaded weights when
/// matched) and returns the canonical active model ID to report in responses.
///
/// Caller must hold an [`ActivityGuard`] across this call and the subsequent `stream_chat` call so
/// weights cannot be unloaded concurrently.
///
/// # Errors
/// Returns `503` when weights are loading, manually unloaded, failed, or fail to reload, or `404`
/// when `req_model` does not match the active weights or aliases.
pub(crate) async fn resolve_chat_model(
    state: &AppState,
    settings: &Settings,
    req_model: &str,
) -> Result<String, OpenAiApiError> {
    match inspect_available_model(state, settings) {
        AvailableModel::Loading => Err(OpenAiApiError::model_loading()),
        AvailableModel::Failed(msg) => Err(OpenAiApiError::weights_failed(msg)),
        AvailableModel::NoneLoaded => Err(OpenAiApiError::model_not_loaded(
            "No weights loaded. Load weights in localchat before calling /v1/chat/completions.",
        )),
        AvailableModel::Ready { id, display_name } => {
            if matches_model_identifier(req_model, &id, &display_name) {
                Ok(id)
            } else {
                Err(OpenAiApiError::model_not_found(req_model, Some(&id)))
            }
        }
        AvailableModel::IdleUnloaded { id, display_name } => {
            // Check requested model before reloading idle weights into memory.
            if !matches_model_identifier(req_model, &id, &display_name) {
                return Err(OpenAiApiError::model_not_found(req_model, Some(&id)));
            }
            state
                .ensure_weights_ready_for_chat(settings.active_weight_id.as_deref())
                .await
                .map_err(OpenAiApiError::weights_failed)?;
            match inspect_available_model(state, settings) {
                AvailableModel::Ready {
                    id: reloaded_id, ..
                } => Ok(reloaded_id),
                AvailableModel::Loading => Err(OpenAiApiError::model_loading()),
                AvailableModel::Failed(msg) => Err(OpenAiApiError::weights_failed(msg)),
                _ => Err(OpenAiApiError::model_not_loaded(
                    "Idle weights were not ready after reload.",
                )),
            }
        }
    }
}

/// Returns `true` when `requested` matches the active variant ID, its display name, or one of the
/// case-insensitive convenience aliases `"localchat"`, `"local"`, or `"default"`.
pub(crate) fn matches_model_identifier(
    requested: &str,
    active_id: &str,
    display_name: &str,
) -> bool {
    let trimmed = requested.trim();
    trimmed == active_id
        || trimmed == display_name
        || trimmed.eq_ignore_ascii_case("localchat")
        || trimmed.eq_ignore_ascii_case("local")
        || trimmed.eq_ignore_ascii_case("default")
}

/// Translates a validated [`OpenAiChatCompletionRequest`] and persisted [`Settings`] into
/// direct [`InferenceEngine::stream_chat`] inputs without inheriting web UI `settings.system_prompt`
/// or built-in `web_search` / `run_python` tools.
///
/// # Errors
/// Returns `400 invalid_request_error` if any message content fails plain-text flattening.
pub(crate) fn build_inference_inputs(
    req: &OpenAiChatCompletionRequest,
    settings: &Settings,
) -> Result<(Vec<InferenceMessage>, GenerationParams), OpenAiApiError> {
    // Phase 1: Collect system/developer instructions and map conversational + tool turns.
    let mut system_parts: Vec<String> = Vec::new();
    let mut messages: Vec<InferenceMessage> = Vec::with_capacity(req.messages.len());
    let mut tool_names_by_id: HashMap<String, String> = HashMap::new();

    for msg in &req.messages {
        let content_text = match &msg.content {
            Some(content) => Some(content.to_plain_text().map_err(|err| {
                OpenAiApiError::invalid_request(
                    err,
                    Some("messages".to_string()),
                    Some("invalid_request"),
                )
            })?),
            None => None,
        };

        match msg.role {
            OpenAiChatRole::System | OpenAiChatRole::Developer => {
                if let Some(text) = content_text
                    && !text.trim().is_empty()
                {
                    system_parts.push(text);
                }
            }
            OpenAiChatRole::User => {
                messages.push(InferenceMessage::User {
                    content: content_text.unwrap_or_default(),
                    images: Vec::new(),
                });
            }
            OpenAiChatRole::Assistant => {
                let mut mapped_calls = Vec::new();
                if let Some(calls) = &msg.tool_calls {
                    for call in calls {
                        if !call.id.is_empty() {
                            tool_names_by_id.insert(call.id.clone(), call.function.name.clone());
                        }
                        mapped_calls.push(ToolCall {
                            id: call.id.clone(),
                            name: call.function.name.clone(),
                            arguments: call.function.arguments.clone(),
                        });
                    }
                }
                messages.push(InferenceMessage::Assistant {
                    content: content_text.unwrap_or_default(),
                    tool_calls: mapped_calls,
                });
            }
            OpenAiChatRole::Tool => {
                let tool_call_id = msg.tool_call_id.clone().unwrap_or_default();
                let tool_name = msg
                    .name
                    .as_deref()
                    .map(str::trim)
                    .filter(|name| !name.is_empty())
                    .map(str::to_string)
                    .or_else(|| tool_names_by_id.get(&tool_call_id).cloned())
                    .unwrap_or_default();
                messages.push(InferenceMessage::Tool {
                    tool_call_id,
                    tool_name,
                    content: content_text.unwrap_or_default(),
                });
            }
        }
    }

    // Phase 2: Map caller-supplied function tools (suppressed when tool_choice is "none").
    let suppress_tools = matches!(
        &req.tool_choice,
        Some(OpenAiToolChoice::Mode(mode)) if mode == "none"
    );
    let tools = if suppress_tools {
        Vec::new()
    } else {
        req.tools
            .as_deref()
            .unwrap_or(&[])
            .iter()
            .map(|tool| ToolDefinition {
                name: tool.function.name.clone(),
                description: tool.function.description.clone().unwrap_or_default(),
                parameters_json: tool.function.parameters.as_ref().map_or_else(
                    || r#"{"type":"object","properties":{}}"#.to_string(),
                    serde_json::Value::to_string,
                ),
            })
            .collect()
    };

    // Phase 3: Merge request overrides over persisted generation defaults (never system_prompt).
    let enable_thinking = match req.reasoning_effort.as_deref() {
        Some(effort) if effort.trim().eq_ignore_ascii_case("none") => false,
        Some(_) => true,
        None => settings.enable_thinking,
    };
    let stop_sequences = req
        .stop
        .clone()
        .map(OpenAiStop::into_sequences)
        .unwrap_or_default();

    let params = GenerationParams {
        temperature: req.temperature.unwrap_or(settings.temperature),
        top_p: req.top_p.unwrap_or(settings.top_p),
        system_prompt: (!system_parts.is_empty()).then(|| system_parts.join("\n\n")),
        enable_thinking,
        tools,
        context_length: settings.context_length,
        max_output_tokens: req
            .max_completion_tokens
            .or(req.max_tokens)
            .or(settings.max_output_tokens),
        kv_cache_quant: settings.kv_cache_quant,
        cache_prompt: true,
        stop_sequences,
        seed: req.seed,
    };

    Ok((messages, params))
}

/// Collects a full non-streaming completion from `rx` while keeping `guard` pinned until `rx`
/// finishes or is dropped.
///
/// Parameter order (`guard` before `rx`) ensures LIFO drop cancels `rx` before releasing `guard`
/// even if the caller aborts mid-request.
///
/// # Errors
/// Returns `400 context_length_exceeded`, `503 weights_switched` on premature EOF before `Done`,
/// or `500` on other inference errors.
pub(crate) async fn collect_completion(
    guard: ActivityGuard,
    mut rx: UnboundedReceiver<InferenceEvent>,
    model_id: String,
) -> Result<OpenAiChatCompletionResponse, OpenAiApiError> {
    let completion_id = next_completion_id();
    let created = now_unix_secs();
    let mut splitter = ThinkStreamSplitter::new();
    let mut reasoning = String::new();
    let mut content = String::new();
    let mut tool_calls: Vec<ToolCall> = Vec::new();
    let mut last_context: Option<ContextUsage> = None;
    let mut completed = false;

    while let Some(event) = rx.next().await {
        match event {
            InferenceEvent::Token(raw) => {
                let (r_delta, c_delta) = splitter.push(&raw);
                reasoning.push_str(&r_delta);
                content.push_str(&c_delta);
            }
            InferenceEvent::ToolCalls(calls) => {
                tool_calls.extend(calls);
            }
            InferenceEvent::Context(usage) => {
                last_context = Some(usage);
            }
            InferenceEvent::Done => {
                completed = true;
                break;
            }
            InferenceEvent::Error(err) => {
                drop(rx);
                drop(guard);
                return Err(OpenAiApiError::from_inference_error(err));
            }
        }
    }

    // Release rx before guard so cancellation precedes lease release in all exit paths.
    drop(rx);
    drop(guard);

    if !completed {
        return Err(OpenAiApiError::weights_switched());
    }

    let (r_tail, c_tail) = splitter.finish();
    reasoning.push_str(&r_tail);
    content.push_str(&c_tail);

    let trimmed_reasoning = reasoning.trim();
    let reasoning_content = (!trimmed_reasoning.is_empty()).then(|| trimmed_reasoning.to_string());

    let openai_tool_calls: Vec<OpenAiToolCall> = tool_calls
        .into_iter()
        .enumerate()
        .map(|(idx, call)| OpenAiToolCall {
            id: normalize_tool_call_id(call.id, idx),
            call_type: "function".to_string(),
            function: OpenAiFunctionCall {
                name: call.name,
                arguments: call.arguments,
            },
        })
        .collect();

    let finish_reason = resolve_finish_reason(!openai_tool_calls.is_empty(), last_context);
    let usage = to_openai_usage(last_context);
    let has_tool_calls = !openai_tool_calls.is_empty();
    let message_content = if has_tool_calls && content.is_empty() {
        None
    } else {
        Some(content)
    };

    Ok(OpenAiChatCompletionResponse {
        id: completion_id,
        object: "chat.completion".to_string(),
        created,
        model: model_id,
        choices: vec![OpenAiChatChoice {
            index: 0,
            message: OpenAiAssistantMessage {
                role: "assistant".to_string(),
                content: message_content,
                reasoning_content,
                tool_calls: has_tool_calls.then_some(openai_tool_calls),
            },
            finish_reason: finish_reason.to_string(),
        }],
        usage,
    })
}

/// Builds an uncompressed SSE response streaming OpenAI `chat.completion.chunk` frames, ending
/// with `data: [DONE]` on normal completion or `data: {"error": ...}` without `[DONE]` on error
/// or mid-stream weight-switch EOF.
pub(crate) fn stream_completion_response(
    rx: UnboundedReceiver<InferenceEvent>,
    guard: ActivityGuard,
    model_id: String,
    include_usage: bool,
) -> Response {
    let stream = OpenAiSseStream::new(rx, guard, model_id, include_usage);
    Sse::new(stream)
        .keep_alive(KeepAlive::default())
        .into_response()
}

/// Streaming SSE adapter over `UnboundedReceiver<InferenceEvent>`.
///
/// Field declaration order guarantees `rx` drops BEFORE `guard` on client disconnect so decode
/// cancels immediately before the activity lease is released.
struct OpenAiSseStream {
    rx: UnboundedReceiver<InferenceEvent>,
    guard: Option<ActivityGuard>,
    completion_id: String,
    created: u64,
    model_id: String,
    include_usage: bool,
    splitter: ThinkStreamSplitter,
    last_context: Option<ContextUsage>,
    tool_call_count: usize,
    pending_frames: VecDeque<Event>,
    finished: bool,
}

impl OpenAiSseStream {
    /// Creates a new OpenAI SSE stream seeded with the opening `role: "assistant"` chunk.
    fn new(
        rx: UnboundedReceiver<InferenceEvent>,
        guard: ActivityGuard,
        model_id: String,
        include_usage: bool,
    ) -> Self {
        let completion_id = next_completion_id();
        let created = now_unix_secs();
        let mut pending_frames = VecDeque::new();
        let opening = OpenAiChatCompletionChunk {
            id: completion_id.clone(),
            object: "chat.completion.chunk".to_string(),
            created,
            model: model_id.clone(),
            choices: vec![OpenAiChatChunkChoice {
                index: 0,
                delta: OpenAiChatDelta {
                    role: Some("assistant".to_string()),
                    ..OpenAiChatDelta::default()
                },
                finish_reason: None,
            }],
            usage: None,
        };
        pending_frames.push_back(json_event(&opening));
        Self {
            rx,
            guard: Some(guard),
            completion_id,
            created,
            model_id,
            include_usage,
            splitter: ThinkStreamSplitter::new(),
            last_context: None,
            tool_call_count: 0,
            pending_frames,
            finished: false,
        }
    }

    /// Enqueues a single chunk delta frame for non-empty reasoning or content text.
    fn enqueue_delta_pair(&mut self, reasoning: String, content: String) {
        if !reasoning.is_empty() {
            let chunk = self.make_chunk(
                vec![OpenAiChatChunkChoice {
                    index: 0,
                    delta: OpenAiChatDelta {
                        reasoning_content: Some(reasoning),
                        ..OpenAiChatDelta::default()
                    },
                    finish_reason: None,
                }],
                None,
            );
            self.pending_frames.push_back(json_event(&chunk));
        }
        if !content.is_empty() {
            let chunk = self.make_chunk(
                vec![OpenAiChatChunkChoice {
                    index: 0,
                    delta: OpenAiChatDelta {
                        content: Some(content),
                        ..OpenAiChatDelta::default()
                    },
                    finish_reason: None,
                }],
                None,
            );
            self.pending_frames.push_back(json_event(&chunk));
        }
    }

    /// Constructs a chunk carrying the shared completion metadata (`id`, `created`, `model`).
    fn make_chunk(
        &self,
        choices: Vec<OpenAiChatChunkChoice>,
        usage: Option<OpenAiUsage>,
    ) -> OpenAiChatCompletionChunk {
        OpenAiChatCompletionChunk {
            id: self.completion_id.clone(),
            object: "chat.completion.chunk".to_string(),
            created: self.created,
            model: self.model_id.clone(),
            choices,
            usage,
        }
    }
}

impl Stream for OpenAiSseStream {
    type Item = Result<Event, Infallible>;

    /// Polls queued SSE frames or advances `rx`, releasing `guard` as soon as a terminal event or
    /// premature EOF arrives.
    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let this = self.get_mut();
        loop {
            if let Some(frame) = this.pending_frames.pop_front() {
                return Poll::Ready(Some(Ok(frame)));
            }
            if this.finished {
                return Poll::Ready(None);
            }

            match Pin::new(&mut this.rx).poll_next(cx) {
                Poll::Pending => return Poll::Pending,
                Poll::Ready(Some(InferenceEvent::Token(raw))) => {
                    let (reasoning, content) = this.splitter.push(&raw);
                    this.enqueue_delta_pair(reasoning, content);
                }
                Poll::Ready(Some(InferenceEvent::ToolCalls(calls))) => {
                    if !calls.is_empty() {
                        let start_idx = this.tool_call_count;
                        let deltas: Vec<OpenAiToolCallDelta> = calls
                            .into_iter()
                            .enumerate()
                            .map(|(offset, call)| {
                                let index = start_idx + offset;
                                OpenAiToolCallDelta {
                                    index,
                                    id: Some(normalize_tool_call_id(call.id, index)),
                                    call_type: Some("function".to_string()),
                                    function: OpenAiFunctionCallDelta {
                                        name: Some(call.name),
                                        arguments: Some(call.arguments),
                                    },
                                }
                            })
                            .collect();
                        this.tool_call_count += deltas.len();
                        let chunk = this.make_chunk(
                            vec![OpenAiChatChunkChoice {
                                index: 0,
                                delta: OpenAiChatDelta {
                                    tool_calls: Some(deltas),
                                    ..OpenAiChatDelta::default()
                                },
                                finish_reason: None,
                            }],
                            None,
                        );
                        this.pending_frames.push_back(json_event(&chunk));
                    }
                }
                Poll::Ready(Some(InferenceEvent::Context(usage))) => {
                    this.last_context = Some(usage);
                }
                Poll::Ready(Some(InferenceEvent::Done)) => {
                    this.guard = None;
                    this.finished = true;
                    let (r_tail, c_tail) = this.splitter.finish();
                    this.enqueue_delta_pair(r_tail, c_tail);

                    let finish_reason =
                        resolve_finish_reason(this.tool_call_count > 0, this.last_context);
                    let final_chunk = this.make_chunk(
                        vec![OpenAiChatChunkChoice {
                            index: 0,
                            delta: OpenAiChatDelta::default(),
                            finish_reason: Some(finish_reason.to_string()),
                        }],
                        None,
                    );
                    this.pending_frames.push_back(json_event(&final_chunk));
                    if this.include_usage {
                        let usage_chunk =
                            this.make_chunk(Vec::new(), Some(to_openai_usage(this.last_context)));
                        this.pending_frames.push_back(json_event(&usage_chunk));
                    }
                    this.pending_frames
                        .push_back(Event::default().data("[DONE]"));
                }
                Poll::Ready(Some(InferenceEvent::Error(err))) => {
                    this.guard = None;
                    this.finished = true;
                    let envelope = inference_error_envelope(err);
                    this.pending_frames.push_back(json_event(&envelope));
                }
                Poll::Ready(None) => {
                    this.guard = None;
                    this.finished = true;
                    let envelope = weights_switched_envelope();
                    this.pending_frames.push_back(json_event(&envelope));
                }
            }
        }
    }
}

/// Incremental state machine splitting `<think>...</think>` reasoning text from visible content
/// across arbitrary token chunk boundaries while hiding empty `<think></think>` blocks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ThinkPhase {
    Outside,
    InsideThinking { started: bool },
    AfterThinking,
}

struct ThinkStreamSplitter {
    phase: ThinkPhase,
    pending: String,
}

impl ThinkStreamSplitter {
    /// Creates a splitter starting outside any `<think>` block.
    fn new() -> Self {
        Self {
            phase: ThinkPhase::Outside,
            pending: String::new(),
        }
    }

    /// Feeds one raw token chunk and returns `(reasoning_delta, content_delta)`.
    fn push(&mut self, chunk: &str) -> (String, String) {
        self.pending.push_str(chunk);
        let mut reasoning = String::new();
        let mut content = String::new();

        loop {
            match self.phase {
                ThinkPhase::Outside => {
                    if let Some(open_idx) = self.pending.find(THINK_OPEN_TAG) {
                        if open_idx > 0 {
                            content.push_str(&self.pending[..open_idx]);
                        }
                        self.pending.drain(..open_idx + THINK_OPEN_TAG.len());
                        self.phase = ThinkPhase::InsideThinking { started: false };
                        continue;
                    }
                    let hold = trailing_tag_prefix_len(&self.pending, THINK_OPEN_TAG);
                    let safe = self.pending.len() - hold;
                    if safe > 0 {
                        content.push_str(&self.pending[..safe]);
                        self.pending.drain(..safe);
                    }
                    break;
                }
                ThinkPhase::InsideThinking { started } => {
                    if let Some(close_idx) = self.pending.find(THINK_CLOSE_TAG) {
                        let inner = &self.pending[..close_idx];
                        if started {
                            reasoning.push_str(inner);
                        } else {
                            let trimmed = inner.trim_start();
                            if !trimmed.is_empty() {
                                reasoning.push_str(trimmed);
                            }
                        }
                        self.pending.drain(..close_idx + THINK_CLOSE_TAG.len());
                        self.phase = ThinkPhase::AfterThinking;
                        continue;
                    }
                    let hold = trailing_tag_prefix_len(&self.pending, THINK_CLOSE_TAG);
                    let safe = self.pending.len() - hold;
                    if safe > 0 {
                        let slice = &self.pending[..safe];
                        if started {
                            reasoning.push_str(slice);
                        } else {
                            let trimmed = slice.trim_start();
                            if !trimmed.is_empty() {
                                reasoning.push_str(trimmed);
                                self.phase = ThinkPhase::InsideThinking { started: true };
                            }
                        }
                        self.pending.drain(..safe);
                    }
                    break;
                }
                ThinkPhase::AfterThinking => {
                    let trimmed_len =
                        self.pending.len() - self.pending.trim_start_matches(['\r', '\n']).len();
                    if trimmed_len > 0 {
                        self.pending.drain(..trimmed_len);
                    }
                    if self.pending.is_empty() {
                        break;
                    }
                    self.phase = ThinkPhase::Outside;
                }
            }
        }

        (reasoning, content)
    }

    /// Flushes any buffered trailing prefix once the stream completes normally.
    fn finish(&mut self) -> (String, String) {
        let rest = std::mem::take(&mut self.pending);
        if rest.is_empty() {
            return (String::new(), String::new());
        }
        match self.phase {
            ThinkPhase::Outside => (String::new(), rest),
            ThinkPhase::AfterThinking => {
                let trimmed = rest.trim_start_matches(['\r', '\n']);
                (String::new(), trimmed.to_string())
            }
            ThinkPhase::InsideThinking { started } => {
                if started {
                    (rest, String::new())
                } else {
                    (rest.trim().to_string(), String::new())
                }
            }
        }
    }
}

/// Returns the active variant ID from `state.weights_snapshot()`, if one matches the loaded name.
fn active_variant_id(state: &AppState) -> Option<String> {
    state
        .weights_snapshot()
        .weights
        .into_iter()
        .flat_map(|weight| weight.variants.into_iter())
        .find(|variant| variant.active)
        .map(|variant| variant.id)
}

/// Resolves the OpenAI `finish_reason` string (`"tool_calls"`, `"length"`, or `"stop"`).
fn resolve_finish_reason(has_tool_calls: bool, usage: Option<ContextUsage>) -> &'static str {
    if has_tool_calls {
        "tool_calls"
    } else if usage.is_some_and(|ctx| ctx.hit_output_limit) {
        "length"
    } else {
        "stop"
    }
}

/// Converts optional [`ContextUsage`] telemetry into an [`OpenAiUsage`] summary.
fn to_openai_usage(usage: Option<ContextUsage>) -> OpenAiUsage {
    usage.map_or(
        OpenAiUsage {
            prompt_tokens: 0,
            completion_tokens: 0,
            total_tokens: 0,
        },
        |ctx| OpenAiUsage {
            prompt_tokens: ctx.prompt_tokens,
            completion_tokens: ctx.output_tokens,
            total_tokens: ctx.prompt_tokens.saturating_add(ctx.output_tokens),
        },
    )
}

/// Ensures every tool call carries a non-empty identifier (`call_<n>` fallback).
fn normalize_tool_call_id(id: String, index: usize) -> String {
    if id.trim().is_empty() {
        format!("call_{}", index + 1)
    } else {
        id
    }
}

/// Returns the length of the longest trailing suffix of `text` that is a proper prefix of `tag`.
fn trailing_tag_prefix_len(text: &str, tag: &str) -> usize {
    let max_len = text.len().min(tag.len().saturating_sub(1));
    for len in (1..=max_len).rev() {
        if text.ends_with(&tag[..len]) {
            return len;
        }
    }
    0
}

/// Serializes any OpenAI chunk or error envelope into an Axum SSE `data:` frame.
fn json_event<T: serde::Serialize>(payload: &T) -> Event {
    let json =
        serde_json::to_string(payload).expect("OpenAI SSE payload serialization cannot fail");
    Event::default().data(json)
}

/// Returns current Unix epoch seconds (`u64`).
fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Generates a unique `chatcmpl-...` completion identifier.
fn next_completion_id() -> String {
    static SEQ: AtomicU64 = AtomicU64::new(1);
    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    format!("chatcmpl-{now_ms:x}-{seq:06x}")
}
