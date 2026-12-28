//! OpenAI-compatible HTTP wire DTOs for `/v1/models`, `/v1/models/{id}`, and
//! `/v1/chat/completions` (including SSE streaming chunks and structured error payloads).

use garde::Validate;
use serde::{Deserialize, Serialize};

use crate::validate;

/// Maximum number of stop sequences accepted in an OpenAI chat completion request (`4`).
pub const OPENAI_MAX_STOP_SEQUENCES: usize = 4;

/// Single model entry returned by `GET /v1/models` and `GET /v1/models/{id}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenAiModelObject {
    pub id: String,
    pub object: String,
    pub created: u64,
    pub owned_by: String,
}

impl OpenAiModelObject {
    /// Builds a standard OpenAI model descriptor owned by `localchat`.
    pub fn new(id: impl Into<String>, created: u64) -> Self {
        Self {
            id: id.into(),
            object: "model".to_string(),
            created,
            owned_by: "localchat".to_string(),
        }
    }
}

/// Model inventory payload returned by `GET /v1/models`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenAiModelListResponse {
    pub object: String,
    pub data: Vec<OpenAiModelObject>,
}

impl OpenAiModelListResponse {
    /// Wraps `data` into a standard OpenAI `"list"` response object.
    pub fn new(data: Vec<OpenAiModelObject>) -> Self {
        Self {
            object: "list".to_string(),
            data,
        }
    }
}

/// Role accepted on messages in `POST /v1/chat/completions`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OpenAiChatRole {
    System,
    Developer,
    User,
    Assistant,
    Tool,
}

/// Structured content part accepted inside array-form OpenAI message `content`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenAiContentPart {
    #[serde(rename = "type")]
    pub part_type: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}

/// Message `content` payload accepting either a plain string or an array of text content parts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum OpenAiMessageContent {
    Text(String),
    Parts(Vec<OpenAiContentPart>),
}

impl OpenAiMessageContent {
    /// Flattens string or text-part content into one plain string.
    ///
    /// # Errors
    /// Returns a static error message if any array part is not a `{"type": "text", "text": "..."}`
    /// entry.
    pub fn to_plain_text(&self) -> Result<String, &'static str> {
        match self {
            Self::Text(text) => Ok(text.clone()),
            Self::Parts(parts) => {
                let mut combined = String::new();
                for part in parts {
                    if part.part_type != "text" {
                        return Err("only text content parts are supported");
                    }
                    let Some(text) = part.text.as_deref() else {
                        return Err("text content parts must include a text string");
                    };
                    combined.push_str(text);
                }
                Ok(combined)
            }
        }
    }
}

/// Function name and JSON-encoded arguments carried inside an [`OpenAiToolCall`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenAiFunctionCall {
    pub name: String,
    pub arguments: String,
}

/// Structured tool invocation returned on assistant messages or replayed in chat history.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenAiToolCall {
    pub id: String,
    #[serde(rename = "type")]
    pub call_type: String,
    pub function: OpenAiFunctionCall,
}

/// One chat message in an OpenAI `POST /v1/chat/completions` request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenAiChatMessage {
    pub role: OpenAiChatRole,
    #[serde(default)]
    pub content: Option<OpenAiMessageContent>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_calls: Option<Vec<OpenAiToolCall>>,
}

/// Function schema declared inside an [`OpenAiTool`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OpenAiToolFunction {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parameters: Option<serde_json::Value>,
}

/// Tool definition supplied by an OpenAI chat client (`{"type": "function", "function": ...}`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OpenAiTool {
    #[serde(rename = "type")]
    pub tool_type: String,
    pub function: OpenAiToolFunction,
}

/// Tool-selection mode supplied in `POST /v1/chat/completions` (`"auto"`, `"none"`, or a forced
/// object rejected during validation).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum OpenAiToolChoice {
    Mode(String),
    Forced(serde_json::Value),
}

/// Stop-sequence parameter accepting either a single string or an array of up to 4 strings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum OpenAiStop {
    Single(String),
    Multiple(Vec<String>),
}

impl OpenAiStop {
    /// Converts this stop parameter into a normalized list of stop strings.
    pub fn into_sequences(self) -> Vec<String> {
        match self {
            Self::Single(stop) => vec![stop],
            Self::Multiple(stops) => stops,
        }
    }
}

/// Optional SSE streaming flags supplied under `stream_options`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenAiStreamOptions {
    #[serde(default)]
    pub include_usage: bool,
}

/// Request body accepted by `POST /v1/chat/completions`.
///
/// Unknown OpenAI metadata fields (`user`, `metadata`, `store`, `parallel_tool_calls`, etc.) are
/// ignored so standard OpenAI SDKs work without friction.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Validate)]
pub struct OpenAiChatCompletionRequest {
    #[garde(custom(validate::non_blank))]
    pub model: String,
    #[garde(custom(validate::openai_messages))]
    pub messages: Vec<OpenAiChatMessage>,
    #[serde(default)]
    #[garde(custom(validate::optional_temperature))]
    pub temperature: Option<f32>,
    #[serde(default)]
    #[garde(custom(validate::optional_top_p))]
    pub top_p: Option<f32>,
    #[serde(default)]
    #[garde(custom(validate::optional_openai_max_tokens))]
    pub max_completion_tokens: Option<u32>,
    #[serde(default)]
    #[garde(custom(validate::optional_openai_max_tokens))]
    pub max_tokens: Option<u32>,
    #[serde(default)]
    #[garde(skip)]
    pub stream: bool,
    #[serde(default)]
    #[garde(skip)]
    pub stream_options: Option<OpenAiStreamOptions>,
    #[serde(default)]
    #[garde(custom(validate::optional_openai_stop))]
    pub stop: Option<OpenAiStop>,
    #[serde(default)]
    #[garde(skip)]
    pub seed: Option<u32>,
    #[serde(default)]
    #[garde(custom(validate::optional_openai_n))]
    pub n: Option<u32>,
    #[serde(default)]
    #[garde(custom(validate::optional_openai_reasoning_effort))]
    pub reasoning_effort: Option<String>,
    #[serde(default)]
    #[garde(custom(validate::optional_openai_tools))]
    pub tools: Option<Vec<OpenAiTool>>,
    #[serde(default)]
    #[garde(custom(validate::optional_openai_tool_choice))]
    pub tool_choice: Option<OpenAiToolChoice>,
}

/// Exact prompt, completion, and total token counts returned on OpenAI completions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenAiUsage {
    pub prompt_tokens: u32,
    pub completion_tokens: u32,
    pub total_tokens: u32,
}

/// Completed assistant message returned inside a non-streaming [`OpenAiChatCompletionResponse`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenAiAssistantMessage {
    pub role: String,
    pub content: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_content: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_calls: Option<Vec<OpenAiToolCall>>,
}

/// Single completion choice inside a non-streaming [`OpenAiChatCompletionResponse`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenAiChatChoice {
    pub index: usize,
    pub message: OpenAiAssistantMessage,
    pub finish_reason: String,
}

/// Non-streaming JSON response returned by `POST /v1/chat/completions`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenAiChatCompletionResponse {
    pub id: String,
    pub object: String,
    pub created: u64,
    pub model: String,
    pub choices: Vec<OpenAiChatChoice>,
    pub usage: OpenAiUsage,
}

/// Incremental function call fields carried inside an [`OpenAiToolCallDelta`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenAiFunctionCallDelta {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub arguments: Option<String>,
}

/// Incremental tool call delta emitted inside a streaming [`OpenAiChatCompletionChunk`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenAiToolCallDelta {
    pub index: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(rename = "type", default, skip_serializing_if = "Option::is_none")]
    pub call_type: Option<String>,
    pub function: OpenAiFunctionCallDelta,
}

/// Incremental assistant message delta emitted inside a streaming [`OpenAiChatChunkChoice`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenAiChatDelta {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_content: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_calls: Option<Vec<OpenAiToolCallDelta>>,
}

/// Single choice delta inside a streaming [`OpenAiChatCompletionChunk`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenAiChatChunkChoice {
    pub index: usize,
    pub delta: OpenAiChatDelta,
    pub finish_reason: Option<String>,
}

/// SSE chunk payload emitted by streaming `POST /v1/chat/completions`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenAiChatCompletionChunk {
    pub id: String,
    pub object: String,
    pub created: u64,
    pub model: String,
    pub choices: Vec<OpenAiChatChunkChoice>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<OpenAiUsage>,
}

/// Inner error object returned inside an [`OpenAiErrorResponse`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenAiErrorBody {
    pub message: String,
    #[serde(rename = "type")]
    pub error_type: String,
    pub param: Option<String>,
    pub code: Option<String>,
}

/// Standard OpenAI error envelope (`{"error": {"message", "type", "param", "code"}}`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenAiErrorResponse {
    pub error: OpenAiErrorBody,
}

impl OpenAiErrorResponse {
    /// Builds a structured OpenAI error envelope.
    pub fn new(
        message: impl Into<String>,
        error_type: impl Into<String>,
        param: Option<String>,
        code: Option<&str>,
    ) -> Self {
        Self {
            error: OpenAiErrorBody {
                message: message.into(),
                error_type: error_type.into(),
                param,
                code: code.map(str::to_string),
            },
        }
    }
}
