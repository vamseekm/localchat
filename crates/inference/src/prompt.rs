//! Message sanitization and dynamic fallback tool-prompt assembly for `llama.cpp` inference.

use protocol::{
    InferenceMessage, ParsedMessage, PythonRunRecord, TOOL_CALL_CLOSE_TAG, TOOL_CALL_OPEN_TAG,
    ToolDefinition,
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
/// Strips all `<think>...</think>` blocks and summarizes `<python_run>` records from prior
/// assistant replies while preserving structured `tool_calls` and `tool` result turns verbatim.
pub(crate) fn prepare_messages(
    messages: &[InferenceMessage],
    system_prompt: Option<&str>,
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

    for msg in messages {
        match msg {
            InferenceMessage::User { content } => {
                prepared.push(PreparedChatMessage {
                    role: "user",
                    content: content.clone(),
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
                let cleaned = PythonRunRecord::strip_from_history(&without_thinking);
                let prepared_calls = tool_calls
                    .iter()
                    .map(|tc| PreparedToolCall {
                        id: tc.id.clone(),
                        name: tc.name.clone(),
                        arguments_json: tc.arguments.clone(),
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
                    content: content.clone(),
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
