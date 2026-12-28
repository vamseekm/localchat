//! Shared tool definitions, structured tool calls, and inference message/event contracts used
//! between `crates/tools`, `crates/inference`, and `crates/api`.

use serde::{Deserialize, Serialize};

use crate::chat::{ChatMessage, ContextUsage, Role};

/// Canonical tool name advertised to local weights for online web search and page reading.
pub const WEB_SEARCH_TOOL_NAME: &str = "web_search";

/// Canonical tool name advertised to local weights for running pure Python code.
pub const PYTHON_TOOL_NAME: &str = "run_python";

/// Opening tag used only by the fallback JSON tool-call convention for templates lacking native
/// `tools` support.
pub const TOOL_CALL_OPEN_TAG: &str = "<tool_call>";

/// Closing tag used only by the fallback JSON tool-call convention for templates lacking native
/// `tools` support.
pub const TOOL_CALL_CLOSE_TAG: &str = "</tool_call>";

/// Structured tool schema registered with the inference engine for native or fallback tool calling.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolDefinition {
    pub name: String,
    pub description: String,
    pub parameters_json: String,
}

/// Structured tool invocation emitted by an inference pass or replayed in tool-calling history.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolCall {
    #[serde(default)]
    pub id: String,
    pub name: String,
    pub arguments: String,
}

/// One validated image payload attached to an [`InferenceMessage::User`] turn.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InferenceImage {
    pub id: String,
    pub bytes: Vec<u8>,
}

/// Typed chat turn passed into an inference engine, supporting user messages (with optional
/// attached images), assistant replies with optional native tool calls, and tool response
/// messages.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "role", rename_all = "lowercase")]
pub enum InferenceMessage {
    User {
        content: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        images: Vec<InferenceImage>,
    },
    Assistant {
        content: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        tool_calls: Vec<ToolCall>,
    },
    Tool {
        tool_call_id: String,
        tool_name: String,
        content: String,
    },
}

impl From<ChatMessage> for InferenceMessage {
    /// Converts an owned [`ChatMessage`] into the corresponding [`InferenceMessage`] variant.
    fn from(message: ChatMessage) -> Self {
        match message.role {
            Role::User => Self::User {
                content: message.content,
                images: Vec::new(),
            },
            Role::Assistant => Self::Assistant {
                content: message.content,
                tool_calls: Vec::new(),
            },
        }
    }
}

impl From<&ChatMessage> for InferenceMessage {
    /// Converts a borrowed [`ChatMessage`] into the corresponding [`InferenceMessage`] variant.
    fn from(message: &ChatMessage) -> Self {
        match message.role {
            Role::User => Self::User {
                content: message.content.clone(),
                images: Vec::new(),
            },
            Role::Assistant => Self::Assistant {
                content: message.content.clone(),
                tool_calls: Vec::new(),
            },
        }
    }
}

/// Low-level event emitted by an inference engine during a single generation pass.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", content = "data", rename_all = "snake_case")]
pub enum InferenceEvent {
    Token(String),
    ToolCalls(Vec<ToolCall>),
    Context(ContextUsage),
    Done,
    Error(String),
}
