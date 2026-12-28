//! Bounded hybrid chat stream orchestrating local inference with embedded Python sandbox calls.

use std::collections::VecDeque;
use std::pin::Pin;
use std::sync::Arc;

use futures::{Stream, StreamExt, stream};
use inference::InferenceEngine;
use protocol::{
    ChatMessage, GenerationParams, ParsedMessage, PythonRunRecord, PythonToolCall, Role,
    SandboxLanguage, SandboxRunRequest, SandboxRunResponse, SandboxRunStatus, StreamEvent,
    THINK_CLOSE_TAG, THINK_OPEN_TAG, TOOL_CALL_CLOSE_TAG, TOOL_CALL_OPEN_TAG,
    TOOL_RESPONSE_CLOSE_TAG, TOOL_RESPONSE_OPEN_TAG,
};
use sandbox::{SandboxFile, SandboxRunner};

/// Maximum automatic `run_python` tool executions permitted within a single user turn.
const MAX_TOOL_STEPS: usize = 4;

/// Boxed [`StreamEvent`] stream returned by [`start_chat_stream`].
pub(crate) type ChatEventStream = Pin<Box<dyn Stream<Item = StreamEvent> + Send>>;

/// Wraps `initial_rx` in the bounded `run_python` tool-calling loop when `params.enable_python` is
/// `true`, forwarding any non-token events (`ResearchStatus`, `Sources`) unchanged.
///
/// Dropping the returned stream cancels any in-flight inference or sandbox execution promptly.
pub(crate) fn wrap_python_tool_loop(
    engine: Arc<dyn InferenceEngine>,
    sandbox: Arc<dyn SandboxRunner>,
    initial_rx: ChatEventStream,
    messages: Vec<ChatMessage>,
    params: GenerationParams,
    sandbox_files: Vec<SandboxFile>,
) -> ChatEventStream {
    if !params.enable_python {
        return initial_rx;
    }

    let state = HybridLoopState {
        engine,
        sandbox,
        messages,
        params,
        sandbox_files,
        rx: Some(initial_rx),
        pass_raw: String::new(),
        flushed_len: 0,
        tool_steps: 0,
        pending: VecDeque::new(),
        done: false,
    };
    Box::pin(stream::unfold(state, next_hybrid_event))
}

struct HybridLoopState {
    engine: Arc<dyn InferenceEngine>,
    sandbox: Arc<dyn SandboxRunner>,
    messages: Vec<ChatMessage>,
    params: GenerationParams,
    sandbox_files: Vec<SandboxFile>,
    rx: Option<ChatEventStream>,
    pass_raw: String,
    flushed_len: usize,
    tool_steps: usize,
    pending: VecDeque<StreamEvent>,
    done: bool,
}

/// Advances [`HybridLoopState`] until the next [`StreamEvent`] is ready to forward to SSE.
async fn next_hybrid_event(mut state: HybridLoopState) -> Option<(StreamEvent, HybridLoopState)> {
    while state.pending.is_empty() {
        if state.done {
            return None;
        }

        // Start the next inference pass after a completed tool execution.
        if state.rx.is_none() {
            match state
                .engine
                .stream_chat(state.messages.clone(), state.params.clone())
            {
                Ok(rx) => {
                    state.rx = Some(Box::pin(rx));
                    state.pass_raw.clear();
                    state.flushed_len = 0;
                }
                Err(err) => {
                    state.done = true;
                    state.pending.push_back(StreamEvent::Error(err));
                    break;
                }
            }
        }

        let next = match state.rx.as_mut() {
            Some(rx) => rx.next().await,
            None => None,
        };

        match next {
            Some(StreamEvent::Token(chunk)) => {
                state.pass_raw.push_str(&chunk);
                if let Some((call, call_slice)) = flush_visible_and_extract_tool(&mut state) {
                    // Drop the current engine receiver immediately so decoding stops before the
                    // model hallucinates a tool response.
                    state.rx = None;
                    state.tool_steps += 1;

                    let preamble =
                        ParsedMessage::strip_thinking(&state.pass_raw[..state.flushed_len]);
                    let record =
                        run_python_tool(&state.sandbox, call.code, &state.sandbox_files).await;
                    let mut tag = record.to_tag();
                    tag.push('\n');
                    state.pending.push_back(StreamEvent::Token(tag));

                    // Feed the tool call and real sandbox output back into the next pass.
                    let assistant_turn = if preamble.trim().is_empty() {
                        call_slice
                    } else {
                        format!("{}\n{call_slice}", preamble.trim_end())
                    };
                    state.messages.push(ChatMessage {
                        role: Role::Assistant,
                        content: assistant_turn,
                    });
                    state.messages.push(ChatMessage {
                        role: Role::User,
                        content: format!(
                            "{TOOL_RESPONSE_OPEN_TAG}\n{}\n{TOOL_RESPONSE_CLOSE_TAG}",
                            record.summary_text()
                        ),
                    });
                }
            }
            Some(StreamEvent::ResearchStatus(status)) => {
                state.pending.push_back(StreamEvent::ResearchStatus(status));
            }
            Some(StreamEvent::Sources(sources)) => {
                state.pending.push_back(StreamEvent::Sources(sources));
            }
            Some(StreamEvent::Context(usage)) => {
                state.pending.push_back(StreamEvent::Context(usage));
            }
            Some(StreamEvent::Done) | None => {
                flush_remainder(&mut state);
                state.pending.push_back(StreamEvent::Done);
                state.done = true;
                state.rx = None;
            }
            Some(StreamEvent::Error(err)) => {
                flush_remainder(&mut state);
                state.pending.push_back(StreamEvent::Error(err));
                state.done = true;
                state.rx = None;
            }
        }
    }

    state.pending.pop_front().map(|event| (event, state))
}

/// Flushes all safe visible tokens from `state.pass_raw`, holding back only an active or partial
/// `<tool_call>` block outside `<think>...</think>`, and returns a parsed [`PythonToolCall`] once
/// its closing `</tool_call>` arrives.
fn flush_visible_and_extract_tool(state: &mut HybridLoopState) -> Option<(PythonToolCall, String)> {
    // Never intercept `<tool_call>` text that appears inside an open `<think>` block.
    let answer_start = answer_start_offset(&state.pass_raw);
    if state.flushed_len < answer_start {
        push_token(
            &mut state.pending,
            &state.pass_raw[state.flushed_len..answer_start],
        );
        state.flushed_len = answer_start;
    }

    loop {
        let remaining = &state.pass_raw[state.flushed_len..];
        if remaining.is_empty() {
            return None;
        }

        let Some(rel_open) = remaining.find(TOOL_CALL_OPEN_TAG) else {
            let hold = trailing_tag_prefix_len(remaining, TOOL_CALL_OPEN_TAG);
            let safe_len = remaining.len() - hold;
            if safe_len > 0 {
                push_token(&mut state.pending, &remaining[..safe_len]);
                state.flushed_len += safe_len;
            }
            return None;
        };

        // Flush any visible answer text preceding `<tool_call>`.
        if rel_open > 0 {
            push_token(&mut state.pending, &remaining[..rel_open]);
            state.flushed_len += rel_open;
        }

        let tail = &state.pass_raw[state.flushed_len..];
        let rel_close = tail.find(TOOL_CALL_CLOSE_TAG)?;
        let call_end = rel_close + TOOL_CALL_CLOSE_TAG.len();
        let call_slice = &tail[..call_end];

        if state.tool_steps < MAX_TOOL_STEPS
            && let Some(call) = PythonToolCall::find_first(call_slice)
        {
            return Some((call, call_slice.to_string()));
        }

        // Malformed or over-limit tool call: emit verbatim and continue scanning.
        push_token(&mut state.pending, call_slice);
        state.flushed_len += call_end;
    }
}

/// Runs `code` inside `sandbox` with read-only `sandbox_files` and converts either a structured
/// response or a host [`SandboxError`] into a [`PythonRunRecord`].
async fn run_python_tool(
    sandbox: &Arc<dyn SandboxRunner>,
    code: String,
    sandbox_files: &[SandboxFile],
) -> PythonRunRecord {
    let request = SandboxRunRequest {
        language: SandboxLanguage::Python,
        code: code.clone(),
        timeout_ms: None,
        conversation_id: None,
    };
    match sandbox.run(request, sandbox_files.to_vec()).await {
        Ok(response) => PythonRunRecord::from_response(code, &response),
        Err(err) => {
            let fallback = SandboxRunResponse {
                status: SandboxRunStatus::Failed,
                stdout: String::new(),
                stderr: err.to_string(),
                result: None,
                duration_ms: 0,
                truncated: false,
            };
            PythonRunRecord::from_response(code, &fallback)
        }
    }
}

/// Flushes any held trailing bytes before a terminal `Done` or `Error` event.
fn flush_remainder(state: &mut HybridLoopState) {
    if state.flushed_len < state.pass_raw.len() {
        push_token(&mut state.pending, &state.pass_raw[state.flushed_len..]);
        state.flushed_len = state.pass_raw.len();
    }
}

/// Pushes a non-empty token slice onto `pending`.
fn push_token(pending: &mut VecDeque<StreamEvent>, text: &str) {
    if !text.is_empty() {
        pending.push_back(StreamEvent::Token(text.to_string()));
    }
}

/// Returns the byte offset where non-thinking answer text begins in `pass_raw`, or `pass_raw.len()`
/// while a `<think>` block is still open.
fn answer_start_offset(pass_raw: &str) -> usize {
    if let Some(open_idx) = pass_raw.find(THINK_OPEN_TAG) {
        let after_open = open_idx + THINK_OPEN_TAG.len();
        if let Some(rel_close) = pass_raw[after_open..].find(THINK_CLOSE_TAG) {
            return after_open + rel_close + THINK_CLOSE_TAG.len();
        }
        return pass_raw.len();
    }
    if let Some(close_idx) = pass_raw.find(THINK_CLOSE_TAG) {
        return close_idx + THINK_CLOSE_TAG.len();
    }
    0
}

/// Returns the length of the longest suffix of `text` that is a proper prefix of `tag`.
fn trailing_tag_prefix_len(text: &str, tag: &str) -> usize {
    let max_len = text.len().min(tag.len().saturating_sub(1));
    for len in (1..=max_len).rev() {
        if text.ends_with(&tag[..len]) {
            return len;
        }
    }
    0
}
