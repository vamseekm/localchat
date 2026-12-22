//! Message sanitization and embedded Python tool schema/fallback assembly for `llama.cpp`
//! inference.

use protocol::{
    ChatMessage, PYTHON_TOOL_NAME, ParsedMessage, PythonRunRecord, PythonToolCall, Role,
    TOOL_RESPONSE_CLOSE_TAG, TOOL_RESPONSE_OPEN_TAG,
};

/// Human-readable description registered for the native `run_python` tool.
pub(crate) const PYTHON_TOOL_DESCRIPTION: &str = "\
Run pure Python code in an isolated sandbox (standard library including math, json, re, datetime, \
collections, itertools, functools, random, hashlib; no external packages, no network or host file \
access). Returns printed output and the final expression value.";

/// JSON Schema describing the `run_python` tool parameters.
pub(crate) const PYTHON_TOOL_PARAMETERS_JSON: &str = "\
{\"type\":\"object\",\"properties\":{\"code\":{\"type\":\"string\",\"description\":\"Pure Python source code to execute.\"}},\"required\":[\"code\"]}";

/// Shared tool header and JSON function signature used only when a chat template lacks native
/// `tools` support.
const PYTHON_TOOLS_HEADER: &str = "\
# Tools

You may call a Python sandbox function to run exact calculations, verify logic, or inspect output.
You are provided with function signatures within <tools></tools> XML tags:
<tools>
{\"type\": \"function\", \"function\": {\"name\": \"run_python\", \"description\": \"Run pure Python code in an isolated sandbox (standard library including math, json, re, datetime, collections, itertools, functools, random, hashlib; no external packages, no network or host file access). Returns printed output and the final expression value.\", \"parameters\": {\"type\": \"object\", \"properties\": {\"code\": {\"type\": \"string\", \"description\": \"Pure Python source code to execute.\"}}, \"required\": [\"code\"]}}}
</tools>

";

/// Standard JSON call instructions for fallback templates that lack native `tools` support.
const PYTHON_TOOLS_JSON_SYNTAX: &str = "\
When a calculation or code check helps answer the user, return a JSON object with function name and arguments inside <tool_call></tool_call> XML tags:
<tool_call>
{\"name\": \"run_python\", \"arguments\": {\"code\": \"<python code>\"}}
</tool_call>";

/// Structured tool invocation extracted from an active assistant tool-call turn.
pub(crate) struct PreparedToolCall {
    pub id: String,
    pub name: String,
    pub arguments_json: String,
}

/// Sanitized message prepared for `llama.cpp` `common_chat_templates_apply`.
pub(crate) struct PreparedChatMessage {
    pub role: &'static str,
    pub content: String,
    pub tool_name: Option<String>,
    pub tool_call_id: Option<String>,
    pub tool_calls: Vec<PreparedToolCall>,
}

/// Returns the fallback `run_python` system-prompt section used only when a model's chat template
/// does not declare native `tools` support.
pub(crate) fn fallback_python_tools_prompt() -> String {
    format!("{PYTHON_TOOLS_HEADER}{PYTHON_TOOLS_JSON_SYNTAX}")
}

/// Sanitizes `messages` and optional `system_prompt` into structured `common_chat` turns.
///
/// Strips `<think>...</think>` blocks and summarizes `<python_run>` records from prior assistant
/// messages. When `enable_python` is enabled, translates active `<tool_call>` assistant messages
/// and `<tool_response>` user turns into native `tool_calls` and `role = "tool"` messages so
/// native-tool templates (such as Muse Glimmer, Qwen4, and Qwen3.5) receive their exact expected
/// turn format.
pub(crate) fn prepare_messages(
    messages: &[ChatMessage],
    system_prompt: Option<&str>,
    enable_python: bool,
) -> Vec<PreparedChatMessage> {
    let mut prepared = Vec::with_capacity(messages.len() + 1);
    if let Some(system) = trim_non_empty(system_prompt) {
        prepared.push(PreparedChatMessage {
            role: "system",
            content: system.to_string(),
            tool_name: None,
            tool_call_id: None,
            tool_calls: Vec::new(),
        });
    }

    let mut next_call_num = 1usize;
    let mut pending_tool_call: Option<(String, String)> = None;

    for msg in messages {
        match msg.role {
            Role::User => {
                if enable_python
                    && let Some((call_id, tool_name)) = pending_tool_call.take()
                    && let Some(inner) = extract_tool_response(&msg.content)
                {
                    prepared.push(PreparedChatMessage {
                        role: "tool",
                        content: inner.to_string(),
                        tool_name: Some(tool_name),
                        tool_call_id: Some(call_id),
                        tool_calls: Vec::new(),
                    });
                    continue;
                }
                pending_tool_call = None;
                prepared.push(PreparedChatMessage {
                    role: "user",
                    content: msg.content.clone(),
                    tool_name: None,
                    tool_call_id: None,
                    tool_calls: Vec::new(),
                });
            }
            Role::Assistant => {
                let without_thinking = ParsedMessage::strip_thinking(&msg.content);
                let cleaned = PythonRunRecord::strip_from_history(&without_thinking);
                if enable_python && let Some(call) = PythonToolCall::find_first(&cleaned) {
                    let preamble = cleaned[..call.start].trim().to_string();
                    let call_id = format!("call_{next_call_num}");
                    next_call_num += 1;
                    let arguments_json = serde_json::json!({ "code": call.code }).to_string();
                    pending_tool_call = Some((call_id.clone(), PYTHON_TOOL_NAME.to_string()));
                    prepared.push(PreparedChatMessage {
                        role: "assistant",
                        content: preamble,
                        tool_name: None,
                        tool_call_id: None,
                        tool_calls: vec![PreparedToolCall {
                            id: call_id,
                            name: PYTHON_TOOL_NAME.to_string(),
                            arguments_json,
                        }],
                    });
                    continue;
                }
                pending_tool_call = None;
                prepared.push(PreparedChatMessage {
                    role: "assistant",
                    content: cleaned,
                    tool_name: None,
                    tool_call_id: None,
                    tool_calls: Vec::new(),
                });
            }
        }
    }

    prepared
}

/// Extracts the inner text of a `<tool_response>...</tool_response>` user turn when present.
fn extract_tool_response(content: &str) -> Option<&str> {
    let trimmed = content.trim();
    let after_open = trimmed.strip_prefix(TOOL_RESPONSE_OPEN_TAG)?;
    let inner = after_open.strip_suffix(TOOL_RESPONSE_CLOSE_TAG)?;
    Some(inner.trim())
}

/// Returns `Some(trimmed)` when `text` is present and non-empty.
fn trim_non_empty(text: Option<&str>) -> Option<&str> {
    text.map(str::trim).filter(|value| !value.is_empty())
}
