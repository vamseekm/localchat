//! Safe Rust wrapper around `llama.cpp`'s `common_chat` template engine and streaming parser.
//!
//! Renders embedded GGUF Jinja chat templates (with thinking / reasoning-effort controls and
//! arbitrary structured tool schemas) and incrementally parses generated token streams into
//! canonical reasoning, user-visible text, and structured [`ToolCall`] outputs.

use std::collections::HashSet;
use std::ffi::{CStr, CString};
use std::ptr;

use anyhow::{Context, Result};
use protocol::{
    InferenceMessage, THINK_CLOSE_TAG, THINK_OPEN_TAG, TOOL_CALL_CLOSE_TAG, TOOL_CALL_OPEN_TAG,
    ToolCall, ToolDefinition,
};
use serde::Deserialize;

use crate::{
    prompt::{fallback_tools_prompt, prepare_messages},
    stop::StopSequenceFilter,
};

/// Incremental raw output produced by feeding a generated token piece into [`ChatSession`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ChatDelta {
    /// New private reasoning text emitted since the previous call.
    pub reasoning: String,
    /// New user-visible answer text emitted since the previous call.
    pub content: String,
    /// Completed structured tool calls emitted natively by `llama.cpp`'s parser.
    pub tool_calls: Vec<ToolCall>,
}

/// Formatted output produced by [`ChatSession::feed_formatted`] and
/// [`ChatSession::finish_formatted`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ChatStep {
    /// User-visible stream text (`<think>...</think>` reasoning when enabled plus answer text).
    pub token: Option<String>,
    /// Structured tool calls extracted natively or via the fallback `<tool_call>` convention.
    pub tool_calls: Vec<ToolCall>,
    /// `true` once a caller-configured stop sequence matched in visible answer text.
    pub stopped: bool,
}

/// Model-agnostic chat prompt renderer and streaming output parser backed by `llama.cpp`'s
/// `common/chat` engine (`common_chat_templates` + PEG/autoparser).
pub struct ChatSession {
    raw: *mut llama_cpp_sys_2::llama_rs_chat_session,
    enable_thinking: bool,
    thinking_open: bool,
    supports_tools: bool,
    active_tool_names: HashSet<String>,
    fallback_buffer: String,
    stop_filter: StopSequenceFilter,
}

// SAFETY: `llama_rs_chat_session` owns its C++ state exclusively and is only mutated via `&mut self`.
unsafe impl Send for ChatSession {}

impl Drop for ChatSession {
    /// Releases the underlying C++ `llama_rs_chat_session` handle.
    fn drop(&mut self) {
        if !self.raw.is_null() {
            // SAFETY: `self.raw` was allocated by `llama_rs_chat_session_init` and is freed once.
            unsafe { llama_cpp_sys_2::llama_rs_chat_session_free(self.raw) };
            self.raw = ptr::null_mut();
        }
    }
}

impl ChatSession {
    /// Compiles `chat_template` (or ChatML when `None`/empty), renders `messages` and optional
    /// `system_prompt` according to `enable_thinking` and `tools`, and prepares the streaming
    /// output parser.
    ///
    /// Prior assistant turns have `<think>...</think>` blocks stripped and `<python_run>` records
    /// summarized before template rendering.
    ///
    /// # Errors
    /// Returns an error if any input string contains an interior NUL byte or if `llama.cpp` fails
    /// to compile or apply the chat template.
    pub fn new(
        chat_template: Option<&str>,
        bos_token: Option<&str>,
        eos_token: Option<&str>,
        messages: &[InferenceMessage],
        system_prompt: Option<&str>,
        enable_thinking: bool,
        tools: &[ToolDefinition],
    ) -> Result<Self> {
        Self::new_with_options(
            chat_template,
            bos_token,
            eos_token,
            messages,
            system_prompt,
            enable_thinking,
            tools,
            None,
            true,
        )
    }

    /// Compiles and renders `messages` with an optional multimodal `media_marker` placed directly
    /// before user text for every image in [`InferenceMessage::User::images`].
    ///
    /// # Errors
    /// Returns an error if any input string contains an interior NUL byte or if `llama.cpp` fails
    /// to compile or apply the chat template.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new_with_media_marker(
        chat_template: Option<&str>,
        bos_token: Option<&str>,
        eos_token: Option<&str>,
        messages: &[InferenceMessage],
        system_prompt: Option<&str>,
        enable_thinking: bool,
        tools: &[ToolDefinition],
        media_marker: Option<&str>,
    ) -> Result<Self> {
        Self::new_with_options(
            chat_template,
            bos_token,
            eos_token,
            messages,
            system_prompt,
            enable_thinking,
            tools,
            media_marker,
            true,
        )
    }

    /// Renders `messages` and optional `system_prompt` with `add_generation_prompt = false` so
    /// hybrid and recurrent weights can place a `PARTIAL_ONLY` KV-cache checkpoint at the end of
    /// the completed conversation history before the assistant generation header.
    ///
    /// # Errors
    /// Returns an error if any input string contains an interior NUL byte or if `llama.cpp` fails
    /// to compile or apply the chat template.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn render_history_prefix(
        chat_template: Option<&str>,
        bos_token: Option<&str>,
        eos_token: Option<&str>,
        messages: &[InferenceMessage],
        system_prompt: Option<&str>,
        enable_thinking: bool,
        tools: &[ToolDefinition],
        media_marker: Option<&str>,
    ) -> Result<String> {
        let session = Self::new_with_options(
            chat_template,
            bos_token,
            eos_token,
            messages,
            system_prompt,
            enable_thinking,
            tools,
            media_marker,
            false,
        )?;
        Ok(session.prompt().to_string())
    }

    /// Compiles and applies the chat template via `llama_rs_chat_session_init` using the requested
    /// `media_marker` and `add_generation_prompt` flag.
    ///
    /// # Errors
    /// Returns an error if any input string contains an interior NUL byte or if `llama.cpp` fails
    /// to compile or apply the chat template.
    #[allow(clippy::too_many_arguments)]
    fn new_with_options(
        chat_template: Option<&str>,
        bos_token: Option<&str>,
        eos_token: Option<&str>,
        messages: &[InferenceMessage],
        system_prompt: Option<&str>,
        enable_thinking: bool,
        tools: &[ToolDefinition],
        media_marker: Option<&str>,
        add_generation_prompt: bool,
    ) -> Result<Self> {
        // Phase 1: Sanitize prior turns and convert tools and fallback prompt into FFI C strings.
        let prepared = prepare_messages(messages, system_prompt, media_marker);

        let c_template = to_c_string(chat_template.unwrap_or(""), "chat_template")?;
        let c_bos = to_c_string(bos_token.unwrap_or(""), "bos_token")?;
        let c_eos = to_c_string(eos_token.unwrap_or(""), "eos_token")?;
        let fallback_prompt = (!tools.is_empty())
            .then(|| fallback_tools_prompt(tools))
            .map(|text| to_c_string(&text, "fallback_tools_prompt"))
            .transpose()?;

        let mut owned_tools = Vec::with_capacity(tools.len());
        for tool in tools {
            owned_tools.push((
                to_c_string(&tool.name, "tool name")?,
                to_c_string(&tool.description, "tool description")?,
                to_c_string(&tool.parameters_json, "tool parameters")?,
            ));
        }
        let c_tools: Vec<llama_cpp_sys_2::llama_rs_chat_tool> = owned_tools
            .iter()
            .map(|(name, desc, params)| llama_cpp_sys_2::llama_rs_chat_tool {
                name: name.as_ptr(),
                description: desc.as_ptr(),
                parameters_json: params.as_ptr(),
            })
            .collect();

        // Phase 2: Keep every message string and nested tool-call array alive across the FFI call.
        struct OwnedMessageBuffers {
            role: CString,
            content: CString,
            tool_name: Option<CString>,
            tool_call_id: Option<CString>,
            _tool_call_strings: Vec<(CString, CString, CString)>,
            c_tool_calls: Vec<llama_cpp_sys_2::llama_rs_chat_tool_call>,
        }

        let mut owned_messages = Vec::with_capacity(prepared.len());
        for msg in &prepared {
            let role = to_c_string(msg.role, "role")?;
            let content = to_c_string(&msg.content, "message content")?;
            let tool_name = msg
                .tool_name
                .as_deref()
                .map(|name| to_c_string(name, "tool_name"))
                .transpose()?;
            let tool_call_id = msg
                .tool_call_id
                .as_deref()
                .map(|id| to_c_string(id, "tool_call_id"))
                .transpose()?;
            let mut tc_strings = Vec::with_capacity(msg.tool_calls.len());
            for tc in &msg.tool_calls {
                tc_strings.push((
                    to_c_string(&tc.id, "tool_call.id")?,
                    to_c_string(&tc.name, "tool_call.name")?,
                    to_c_string(&tc.arguments_json, "tool_call.arguments")?,
                ));
            }
            let c_tool_calls = tc_strings
                .iter()
                .map(
                    |(id, name, args)| llama_cpp_sys_2::llama_rs_chat_tool_call {
                        id: id.as_ptr(),
                        name: name.as_ptr(),
                        arguments_json: args.as_ptr(),
                    },
                )
                .collect();
            owned_messages.push(OwnedMessageBuffers {
                role,
                content,
                tool_name,
                tool_call_id,
                _tool_call_strings: tc_strings,
                c_tool_calls,
            });
        }

        let c_messages: Vec<llama_cpp_sys_2::llama_rs_chat_message> = owned_messages
            .iter()
            .map(|msg| llama_cpp_sys_2::llama_rs_chat_message {
                role: msg.role.as_ptr(),
                content: msg.content.as_ptr(),
                tool_name: msg.tool_name.as_ref().map_or(ptr::null(), |s| s.as_ptr()),
                tool_call_id: msg
                    .tool_call_id
                    .as_ref()
                    .map_or(ptr::null(), |s| s.as_ptr()),
                tool_calls: if msg.c_tool_calls.is_empty() {
                    ptr::null()
                } else {
                    msg.c_tool_calls.as_ptr()
                },
                num_tool_calls: msg.c_tool_calls.len(),
            })
            .collect();

        // Phase 3: Initialize the underlying `llama.cpp` template and PEG/autoparser session.
        let mut out_error: *mut std::os::raw::c_char = ptr::null_mut();
        // SAFETY: All CString and Vec buffers live until after `llama_rs_chat_session_init` returns.
        let raw = unsafe {
            llama_cpp_sys_2::llama_rs_chat_session_init(
                c_template.as_ptr(),
                c_bos.as_ptr(),
                c_eos.as_ptr(),
                if c_messages.is_empty() {
                    ptr::null()
                } else {
                    c_messages.as_ptr()
                },
                c_messages.len(),
                if c_tools.is_empty() {
                    ptr::null()
                } else {
                    c_tools.as_ptr()
                },
                c_tools.len(),
                fallback_prompt.as_ref().map_or(ptr::null(), |s| s.as_ptr()),
                enable_thinking,
                add_generation_prompt,
                &mut out_error,
            )
        };
        if raw.is_null() {
            let reason = take_owned_c_string(out_error)
                .unwrap_or_else(|| "failed to initialize chat template session".to_string());
            anyhow::bail!("{reason}");
        }

        // SAFETY: `raw` is non-null and valid.
        let supports_tools = unsafe { llama_cpp_sys_2::llama_rs_chat_session_supports_tools(raw) };
        let active_tool_names = tools.iter().map(|tool| tool.name.clone()).collect();

        Ok(Self {
            raw,
            enable_thinking,
            thinking_open: false,
            supports_tools,
            active_tool_names,
            fallback_buffer: String::new(),
            stop_filter: StopSequenceFilter::default(),
        })
    }

    /// Configures caller-supplied stop sequences matched against emitted visible answer text
    /// outside `<think>...</think>` blocks.
    pub fn with_stop_sequences(mut self, stop_sequences: Vec<String>) -> Self {
        self.stop_filter = StopSequenceFilter::new(stop_sequences);
        self
    }

    /// Returns the fully rendered prompt string ready for tokenization.
    pub fn prompt(&self) -> &str {
        // SAFETY: `self.raw` is valid for the lifetime of `self` and returns a NUL-terminated string.
        let ptr = unsafe { llama_cpp_sys_2::llama_rs_chat_session_prompt(self.raw) };
        c_str_or_empty(ptr)
    }

    /// Returns `true` when the active chat template declares native `tools` support in `llama.cpp`.
    pub fn supports_tools(&self) -> bool {
        self.supports_tools
    }

    /// Returns the optional GBNF grammar generated by `llama.cpp` for this chat/tool session.
    pub fn grammar(&self) -> Option<&str> {
        // SAFETY: `self.raw` is valid for the lifetime of `self`.
        let ptr = unsafe { llama_cpp_sys_2::llama_rs_chat_session_grammar(self.raw) };
        let text = c_str_or_empty(ptr);
        (!text.is_empty()).then_some(text)
    }

    /// Reports whether [`Self::grammar`] is lazy (trigger-activated) rather than eager from token 0.
    pub fn grammar_lazy(&self) -> bool {
        // SAFETY: `self.raw` is valid for the lifetime of `self`.
        unsafe { llama_cpp_sys_2::llama_rs_chat_session_grammar_lazy(self.raw) }
    }

    /// Returns control/special token strings that must be rendered verbatim during detokenization
    /// so the streaming parser can see structural boundaries.
    pub fn preserved_tokens(&self) -> Vec<&str> {
        // SAFETY: `self.raw` is valid for the lifetime of `self`.
        let count =
            unsafe { llama_cpp_sys_2::llama_rs_chat_session_preserved_tokens_count(self.raw) };
        (0..count)
            .filter_map(|index| {
                // SAFETY: `index < count` and `self.raw` is valid.
                let ptr = unsafe {
                    llama_cpp_sys_2::llama_rs_chat_session_preserved_token(self.raw, index)
                };
                let text = c_str_or_empty(ptr);
                (!text.is_empty()).then_some(text)
            })
            .collect()
    }

    /// Returns any template-declared stop strings in addition to the vocabulary's EOG tokens.
    pub fn additional_stops(&self) -> Vec<&str> {
        // SAFETY: `self.raw` is valid for the lifetime of `self`.
        let count =
            unsafe { llama_cpp_sys_2::llama_rs_chat_session_additional_stops_count(self.raw) };
        (0..count)
            .filter_map(|index| {
                // SAFETY: `index < count` and `self.raw` is valid.
                let ptr = unsafe {
                    llama_cpp_sys_2::llama_rs_chat_session_additional_stop(self.raw, index)
                };
                let text = c_str_or_empty(ptr);
                (!text.is_empty()).then_some(text)
            })
            .collect()
    }

    /// Feeds one decoded token piece into the incremental parser and returns new raw
    /// reasoning/content/tool-call deltas.
    ///
    /// # Errors
    /// Returns an error if `text` contains an interior NUL byte or the C++ parser fails.
    pub fn feed(&mut self, text: &str, token: i32) -> Result<ChatDelta> {
        self.feed_inner(text, token, false)
    }

    /// Finalizes the streaming parser after generation ends and returns any remaining raw deltas.
    ///
    /// # Errors
    /// Returns an error if the C++ parser fails.
    pub fn finish(&mut self) -> Result<ChatDelta> {
        self.feed_inner("", -1, true)
    }

    /// Feeds one decoded token piece and formats any deltas into a structured [`ChatStep`]
    /// (`<think>...</think>` reasoning when enabled, visible answer text, and extracted
    /// [`ToolCall`]s).
    ///
    /// # Errors
    /// Propagates any error from [`Self::feed`].
    pub fn feed_formatted(&mut self, text: &str, token: i32) -> Result<ChatStep> {
        let delta = self.feed(text, token)?;
        Ok(self.format_delta(delta, false))
    }

    /// Finalizes the parser and formats any trailing deltas or buffered fallback text into a
    /// structured [`ChatStep`].
    ///
    /// # Errors
    /// Propagates any error from [`Self::finish`].
    pub fn finish_formatted(&mut self) -> Result<ChatStep> {
        let delta = self.finish()?;
        Ok(self.format_delta(delta, true))
    }

    /// Runs one FFI parse step (`is_final = false` for streaming, `true` for end-of-generation).
    fn feed_inner(&mut self, text: &str, token: i32, is_final: bool) -> Result<ChatDelta> {
        let c_text = to_c_string(text, "generated text")?;
        let mut out_reasoning: *mut std::os::raw::c_char = ptr::null_mut();
        let mut out_content: *mut std::os::raw::c_char = ptr::null_mut();
        let mut out_tool_calls: *mut std::os::raw::c_char = ptr::null_mut();
        // SAFETY: `self.raw` is valid and `c_text` lives across the call.
        let status = unsafe {
            llama_cpp_sys_2::llama_rs_chat_session_feed(
                self.raw,
                c_text.as_ptr(),
                token,
                is_final,
                &mut out_reasoning,
                &mut out_content,
                &mut out_tool_calls,
            )
        };
        let reasoning = take_owned_c_string(out_reasoning).unwrap_or_default();
        let content = take_owned_c_string(out_content).unwrap_or_default();
        let tool_calls_json = take_owned_c_string(out_tool_calls);
        if status != llama_cpp_sys_2::LLAMA_RS_STATUS_OK {
            anyhow::bail!("chat parser failed with status {status}");
        }
        let tool_calls = match tool_calls_json {
            Some(json) => serde_json::from_str::<Vec<ToolCall>>(&json)
                .context("failed to decode parsed tool calls from llama.cpp")?,
            None => Vec::new(),
        };
        Ok(ChatDelta {
            reasoning,
            content,
            tool_calls,
        })
    }

    /// Formats a parsed [`ChatDelta`] into a [`ChatStep`], closing `</think>` cleanly before
    /// visible content or tool calls and extracting fallback `<tool_call>...</tool_call>` blocks
    /// only when the template lacks native `tools` support.
    fn format_delta(&mut self, delta: ChatDelta, is_final: bool) -> ChatStep {
        let mut out = String::new();
        if self.enable_thinking && !delta.reasoning.is_empty() {
            if !self.thinking_open {
                out.push_str(THINK_OPEN_TAG);
                self.thinking_open = true;
            }
            out.push_str(&delta.reasoning);
        }

        let (visible_content, tool_calls) =
            if !self.supports_tools && !self.active_tool_names.is_empty() {
                self.extract_fallback_tool_calls(&delta.content, delta.tool_calls, is_final)
            } else {
                (delta.content, delta.tool_calls)
            };

        // Match caller stop sequences strictly on visible answer text (never inside `<think>`).
        let (visible_content, stopped) = if !visible_content.is_empty() || is_final {
            self.stop_filter.push(&visible_content, is_final)
        } else {
            (String::new(), false)
        };

        if !visible_content.is_empty() || stopped {
            if self.thinking_open {
                out.push_str(THINK_CLOSE_TAG);
                self.thinking_open = false;
            }
            out.push_str(&visible_content);
        }

        if !tool_calls.is_empty() && self.thinking_open {
            out.push_str(THINK_CLOSE_TAG);
            self.thinking_open = false;
        }

        ChatStep {
            token: (!out.is_empty()).then_some(out),
            tool_calls: if stopped { Vec::new() } else { tool_calls },
            stopped,
        }
    }

    /// Incrementally scans `content` for fallback JSON `<tool_call>...</tool_call>` invocations of
    /// active tools, holding only an incomplete tag prefix or open block until `</tool_call>` or
    /// `is_final`.
    fn extract_fallback_tool_calls(
        &mut self,
        content: &str,
        mut tool_calls: Vec<ToolCall>,
        is_final: bool,
    ) -> (String, Vec<ToolCall>) {
        self.fallback_buffer.push_str(content);
        let mut visible = String::new();

        while !self.fallback_buffer.is_empty() {
            let Some(open_idx) = self.fallback_buffer.find(TOOL_CALL_OPEN_TAG) else {
                if is_final {
                    visible.push_str(&self.fallback_buffer);
                    self.fallback_buffer.clear();
                } else {
                    let hold = trailing_tag_prefix_len(&self.fallback_buffer, TOOL_CALL_OPEN_TAG);
                    let safe_len = self.fallback_buffer.len() - hold;
                    if safe_len > 0 {
                        visible.push_str(&self.fallback_buffer[..safe_len]);
                        self.fallback_buffer.drain(..safe_len);
                    }
                }
                break;
            };

            // Emit visible text before `<tool_call>` immediately.
            if open_idx > 0 {
                visible.push_str(&self.fallback_buffer[..open_idx]);
                self.fallback_buffer.drain(..open_idx);
            }

            let body_start = TOOL_CALL_OPEN_TAG.len();
            let Some(rel_close) = self.fallback_buffer[body_start..].find(TOOL_CALL_CLOSE_TAG)
            else {
                if is_final {
                    visible.push_str(&self.fallback_buffer);
                    self.fallback_buffer.clear();
                }
                break;
            };

            let body = self.fallback_buffer[body_start..body_start + rel_close].trim();
            let block_end = body_start + rel_close + TOOL_CALL_CLOSE_TAG.len();
            if let Some(call) = parse_fallback_tool_call(body, &self.active_tool_names) {
                tool_calls.push(call);
                self.fallback_buffer.drain(..block_end);

                // Continue scanning only if another `<tool_call>` immediately follows; discard any
                // trailing hallucinated text (such as `<tool_response>`) after a complete call.
                let trimmed_len =
                    self.fallback_buffer.len() - self.fallback_buffer.trim_start().len();
                if self.fallback_buffer[trimmed_len..].starts_with(TOOL_CALL_OPEN_TAG) {
                    if trimmed_len > 0 {
                        self.fallback_buffer.drain(..trimmed_len);
                    }
                } else {
                    self.fallback_buffer.clear();
                    break;
                }
            } else {
                visible.push_str(&self.fallback_buffer[..block_end]);
                self.fallback_buffer.drain(..block_end);
            }
        }

        (visible, tool_calls)
    }
}

/// JSON payload shape accepted inside fallback `<tool_call>...</tool_call>` blocks.
#[derive(Deserialize)]
struct FallbackToolCallPayload {
    name: String,
    arguments: serde_json::Value,
}

/// Parses a fallback JSON tool call whose `name` belongs to `active_tool_names` and whose
/// `arguments` is either a JSON object or a JSON-encoded object string.
fn parse_fallback_tool_call(body: &str, active_tool_names: &HashSet<String>) -> Option<ToolCall> {
    let payload: FallbackToolCallPayload = serde_json::from_str(body).ok()?;
    let name = payload.name.trim();
    if !active_tool_names.contains(name) {
        return None;
    }
    let arguments = match payload.arguments {
        serde_json::Value::Object(_) => payload.arguments.to_string(),
        serde_json::Value::String(encoded) => {
            let trimmed = encoded.trim();
            serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(trimmed).ok()?;
            trimmed.to_string()
        }
        _ => return None,
    };
    Some(ToolCall {
        id: String::new(),
        name: name.to_string(),
        arguments,
    })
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

/// Converts a Rust `&str` into a NUL-terminated [`CString`], failing with context if an interior
/// NUL byte is present.
fn to_c_string(value: &str, field: &str) -> Result<CString> {
    CString::new(value).with_context(|| format!("{field} contains an interior NUL byte"))
}

/// Reads a borrowed C string pointer owned by `llama_rs_chat_session`, returning `""` if null or
/// non-UTF-8.
fn c_str_or_empty<'a>(ptr: *const std::os::raw::c_char) -> &'a str {
    if ptr.is_null() {
        return "";
    }
    // SAFETY: Caller guarantees `ptr` points to a valid NUL-terminated string for lifetime `'a`.
    unsafe { CStr::from_ptr(ptr) }.to_str().unwrap_or("")
}

/// Copies a heap-allocated C string returned by `wrapper_common.cpp` into a Rust [`String`] and
/// frees the C buffer via `llama_rs_string_free`.
fn take_owned_c_string(ptr: *mut std::os::raw::c_char) -> Option<String> {
    if ptr.is_null() {
        return None;
    }
    // SAFETY: `ptr` was allocated with `llama_rs_dup_string` and is freed exactly once here.
    let text = unsafe { CStr::from_ptr(ptr) }
        .to_string_lossy()
        .into_owned();
    unsafe { llama_cpp_sys_2::llama_rs_string_free(ptr) };
    Some(text)
}
