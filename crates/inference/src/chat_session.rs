//! Safe Rust wrapper around `llama.cpp`'s `common_chat` template engine and streaming parser.
//!
//! Renders embedded GGUF Jinja chat templates (with thinking / reasoning-effort controls) and
//! incrementally parses generated token streams into canonical reasoning and answer deltas.

use std::ffi::{CStr, CString};
use std::ptr;

use anyhow::{Context, Result};
use protocol::{
    ChatMessage, PYTHON_TOOL_NAME, THINK_CLOSE_TAG, THINK_OPEN_TAG, TOOL_CALL_CLOSE_TAG,
    TOOL_CALL_OPEN_TAG,
};
use serde::Deserialize;

use crate::prompt::{
    PYTHON_TOOL_DESCRIPTION, PYTHON_TOOL_PARAMETERS_JSON, fallback_python_tools_prompt,
    prepare_messages,
};

/// Structured tool invocation parsed natively by `llama.cpp`'s `common_chat` engine.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct ChatToolCall {
    /// Tool function name emitted by the model.
    pub name: String,
    /// Raw JSON-encoded arguments payload emitted by the model.
    pub arguments: String,
}

/// Incremental parsed output produced by feeding a generated token piece into [`ChatSession`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ChatDelta {
    /// New private reasoning text emitted since the previous call.
    pub reasoning: String,
    /// New user-visible answer text emitted since the previous call.
    pub content: String,
    /// Completed native tool calls emitted when generation finishes.
    pub tool_calls: Vec<ChatToolCall>,
}

/// Model-agnostic chat prompt renderer and streaming output parser backed by `llama.cpp`'s
/// `common/chat` engine (`common_chat_templates` + PEG/autoparser).
pub struct ChatSession {
    raw: *mut llama_cpp_sys_2::llama_rs_chat_session,
    enable_thinking: bool,
    thinking_open: bool,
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
    /// `system_prompt` according to `enable_thinking` and `enable_python`, and prepares the
    /// streaming output parser.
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
        messages: &[ChatMessage],
        system_prompt: Option<&str>,
        enable_thinking: bool,
        enable_python: bool,
    ) -> Result<Self> {
        Self::new_with_generation_prompt(
            chat_template,
            bos_token,
            eos_token,
            messages,
            system_prompt,
            enable_thinking,
            enable_python,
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
    pub(crate) fn render_history_prefix(
        chat_template: Option<&str>,
        bos_token: Option<&str>,
        eos_token: Option<&str>,
        messages: &[ChatMessage],
        system_prompt: Option<&str>,
        enable_thinking: bool,
        enable_python: bool,
    ) -> Result<String> {
        let session = Self::new_with_generation_prompt(
            chat_template,
            bos_token,
            eos_token,
            messages,
            system_prompt,
            enable_thinking,
            enable_python,
            false,
        )?;
        Ok(session.prompt().to_string())
    }

    /// Compiles and applies the chat template via `llama_rs_chat_session_init` using the requested
    /// `add_generation_prompt` flag.
    ///
    /// # Errors
    /// Returns an error if any input string contains an interior NUL byte or if `llama.cpp` fails
    /// to compile or apply the chat template.
    #[allow(clippy::too_many_arguments)]
    fn new_with_generation_prompt(
        chat_template: Option<&str>,
        bos_token: Option<&str>,
        eos_token: Option<&str>,
        messages: &[ChatMessage],
        system_prompt: Option<&str>,
        enable_thinking: bool,
        enable_python: bool,
        add_generation_prompt: bool,
    ) -> Result<Self> {
        // Sanitize prior turns, translate active Python tool turns, and prepare FFI buffers.
        let prepared = prepare_messages(messages, system_prompt, enable_python);

        let c_template = to_c_string(chat_template.unwrap_or(""), "chat_template")?;
        let c_bos = to_c_string(bos_token.unwrap_or(""), "bos_token")?;
        let c_eos = to_c_string(eos_token.unwrap_or(""), "eos_token")?;
        let fallback_prompt = enable_python
            .then(fallback_python_tools_prompt)
            .map(|text| to_c_string(&text, "fallback_tools_prompt"))
            .transpose()?;

        let owned_tool = if enable_python {
            Some((
                to_c_string(PYTHON_TOOL_NAME, "tool name")?,
                to_c_string(PYTHON_TOOL_DESCRIPTION, "tool description")?,
                to_c_string(PYTHON_TOOL_PARAMETERS_JSON, "tool parameters")?,
            ))
        } else {
            None
        };
        let c_tools: Vec<llama_cpp_sys_2::llama_rs_chat_tool> = owned_tool
            .as_ref()
            .map(|(name, desc, params)| llama_cpp_sys_2::llama_rs_chat_tool {
                name: name.as_ptr(),
                description: desc.as_ptr(),
                parameters_json: params.as_ptr(),
            })
            .into_iter()
            .collect();

        // Keep every message string and nested tool-call array alive across the FFI call.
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

        // Initialize the underlying `llama.cpp` template and PEG/autoparser session.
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

        Ok(Self {
            raw,
            enable_thinking,
            thinking_open: false,
        })
    }

    /// Returns the fully rendered prompt string ready for tokenization.
    pub fn prompt(&self) -> &str {
        // SAFETY: `self.raw` is valid for the lifetime of `self` and returns a NUL-terminated string.
        let ptr = unsafe { llama_cpp_sys_2::llama_rs_chat_session_prompt(self.raw) };
        c_str_or_empty(ptr)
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

    /// Feeds one decoded token piece into the incremental parser and returns new reasoning/content
    /// deltas.
    ///
    /// # Errors
    /// Returns an error if `text` contains an interior NUL byte or the C++ parser fails.
    pub fn feed(&mut self, text: &str, token: i32) -> Result<ChatDelta> {
        self.feed_inner(text, token, false)
    }

    /// Finalizes the streaming parser after generation ends and returns any remaining deltas.
    ///
    /// # Errors
    /// Returns an error if the C++ parser fails.
    pub fn finish(&mut self) -> Result<ChatDelta> {
        self.feed_inner("", -1, true)
    }

    /// Feeds one decoded token piece and formats any deltas into canonical `localchat` stream text
    /// (`<think>...</think>` around reasoning when thinking is enabled, followed by answer text).
    ///
    /// # Errors
    /// Propagates any error from [`Self::feed`].
    pub fn feed_formatted(&mut self, text: &str, token: i32) -> Result<Option<String>> {
        let delta = self.feed(text, token)?;
        Ok(self.format_delta(delta))
    }

    /// Finalizes the parser and formats any trailing deltas into canonical `localchat` stream text.
    ///
    /// # Errors
    /// Propagates any error from [`Self::finish`].
    pub fn finish_formatted(&mut self) -> Result<Option<String>> {
        let delta = self.finish()?;
        Ok(self.format_delta(delta))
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
            Some(json) => serde_json::from_str::<Vec<ChatToolCall>>(&json)
                .context("failed to decode parsed tool calls from llama.cpp")?,
            None => Vec::new(),
        };
        Ok(ChatDelta {
            reasoning,
            content,
            tool_calls,
        })
    }

    /// Formats a parsed [`ChatDelta`] into canonical `<think>...</think>` + answer +
    /// `<tool_call>...</tool_call>` stream text, omitting reasoning when `enable_thinking` is
    /// disabled.
    fn format_delta(&mut self, delta: ChatDelta) -> Option<String> {
        let mut out = String::new();
        if self.enable_thinking && !delta.reasoning.is_empty() {
            if !self.thinking_open {
                out.push_str(THINK_OPEN_TAG);
                self.thinking_open = true;
            }
            out.push_str(&delta.reasoning);
        }
        if !delta.content.is_empty() {
            if self.thinking_open {
                out.push_str(THINK_CLOSE_TAG);
                self.thinking_open = false;
            }
            out.push_str(&delta.content);
        }
        for call in delta.tool_calls {
            if self.thinking_open {
                out.push_str(THINK_CLOSE_TAG);
                self.thinking_open = false;
            }
            let args_value = serde_json::from_str::<serde_json::Value>(&call.arguments)
                .unwrap_or(serde_json::Value::String(call.arguments));
            let payload = serde_json::json!({
                "name": call.name,
                "arguments": args_value,
            });
            out.push_str(TOOL_CALL_OPEN_TAG);
            out.push_str(&payload.to_string());
            out.push_str(TOOL_CALL_CLOSE_TAG);
        }
        (!out.is_empty()).then_some(out)
    }
}

/// Converts a Rust `&str` into a NUL-terminated [`CString`], stripping interior NUL bytes only by
/// failing with context so FFI boundaries stay explicit.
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
