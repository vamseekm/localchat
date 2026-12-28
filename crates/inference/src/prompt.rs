//! Message sanitization and dynamic fallback tool-prompt assembly for `llama.cpp` inference.

use protocol::{
    InferenceMessage, McpCallRecord, ParsedMessage, PythonRunRecord, TOOL_CALL_CLOSE_TAG,
    TOOL_CALL_OPEN_TAG, ToolDefinition,
};

/// Structured tool invocation prepared for `llama.cpp` `common_chat_templates_apply`.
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

/// Builds the dynamic fallback `# Tools` system-prompt section injected only when a chat template
/// does not declare native `tools` support.
pub(crate) fn fallback_tools_prompt(tools: &[ToolDefinition]) -> String {
    let signatures = tools
        .iter()
        .map(|tool| {
            let parameters = serde_json::from_str::<serde_json::Value>(&tool.parameters_json)
                .unwrap_or_else(|_| serde_json::json!({ "type": "object", "properties": {} }));
            serde_json::json!({
                "type": "function",
                "function": {
                    "name": tool.name,
                    "description": tool.description,
                    "parameters": parameters,
                }
            })
            .to_string()
        })
        .collect::<Vec<_>>()
        .join("\n");

    format!(
        "# Tools\n\n\
         You may call one or more functions to assist with the user query.\n\
         You are provided with function signatures within <tools></tools> XML tags:\n\
         <tools>\n\
         {signatures}\n\
         </tools>\n\n\
         For each function call, return a json object with function name and arguments within \
         {TOOL_CALL_OPEN_TAG}{TOOL_CALL_CLOSE_TAG} XML tags:\n\
         {TOOL_CALL_OPEN_TAG}\n\
         {{\"name\": \"<function-name>\", \"arguments\": <args-json-object>}}\n\
         {TOOL_CALL_CLOSE_TAG}"
    )
}

/// Sanitizes `messages` and optional `system_prompt` into structured `common_chat` turns.
///
/// Strips all `<think>...</think>` blocks and summarizes `<python_run>` and `<mcp_call>` records
/// from prior assistant replies while preserving structured `tool_calls` and `tool` result turns
/// verbatim. When `media_marker` is `Some(marker)`, strips any stray occurrences of `marker` from
/// text and prepends one `marker` per image in [`InferenceMessage::User::images`] directly before
/// the user's text so `mtmd_tokenize` expands native vision tokens model-agnostically.
pub(crate) fn prepare_messages(
    messages: &[InferenceMessage],
    system_prompt: Option<&str>,
    media_marker: Option<&str>,
) -> Vec<PreparedChatMessage> {
    let sanitize_marker = |text: &str| -> String {
        match media_marker {
            Some(marker) if !marker.is_empty() && text.contains(marker) => text.replace(marker, ""),
            _ => text.to_string(),
        }
    };

    let mut prepared = Vec::with_capacity(messages.len() + 1);
    if let Some(system) = trim_non_empty(system_prompt) {
        prepared.push(PreparedChatMessage {
            role: "system",
            content: sanitize_marker(system),
            tool_name: None,
            tool_call_id: None,
            tool_calls: Vec::new(),
        });
    }

    for msg in messages {
        match msg {
            InferenceMessage::User { content, images } => {
                let safe_content = sanitize_marker(content);
                let final_content = match media_marker {
                    Some(marker) if !images.is_empty() => {
                        let mut combined =
                            String::with_capacity(marker.len() * images.len() + safe_content.len());
                        for _ in 0..images.len() {
                            combined.push_str(marker);
                        }
                        combined.push_str(&safe_content);
                        combined
                    }
                    _ => safe_content,
                };
                prepared.push(PreparedChatMessage {
                    role: "user",
                    content: final_content,
                    tool_name: None,
                    tool_call_id: None,
                    tool_calls: Vec::new(),
                });
            }
            InferenceMessage::Assistant {
                content,
                tool_calls,
            } => {
                let without_thinking = ParsedMessage::strip_thinking(content);
                let without_python = PythonRunRecord::strip_from_history(&without_thinking);
                let cleaned = sanitize_marker(&McpCallRecord::strip_from_history(&without_python));
                let prepared_calls = tool_calls
                    .iter()
                    .map(|tc| PreparedToolCall {
                        id: tc.id.clone(),
                        name: tc.name.clone(),
                        arguments_json: sanitize_marker(&tc.arguments),
                    })
                    .collect();
                prepared.push(PreparedChatMessage {
                    role: "assistant",
                    content: cleaned,
                    tool_name: None,
                    tool_call_id: None,
                    tool_calls: prepared_calls,
                });
            }
            InferenceMessage::Tool {
                tool_call_id,
                tool_name,
                content,
            } => {
                prepared.push(PreparedChatMessage {
                    role: "tool",
                    content: sanitize_marker(content),
                    tool_name: Some(tool_name.clone()),
                    tool_call_id: Some(tool_call_id.clone()),
                    tool_calls: Vec::new(),
                });
            }
        }
    }

    prepared
}

/// Returns `Some(trimmed)` when `text` is present and non-empty.
fn trim_non_empty(text: Option<&str>) -> Option<&str> {
    text.map(str::trim).filter(|value| !value.is_empty())
}
