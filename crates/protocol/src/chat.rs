use std::str::FromStr;

use garde::Validate;
use serde::{Deserialize, Serialize};

use crate::{
    mcp::ToolActivityStatus,
    research::{ResearchStatus, WebSource},
    validate,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    User,
    Assistant,
}

impl Role {
    /// Returns the canonical lowercase string label (`"user"` or `"assistant"`).
    pub fn as_str(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Assistant => "assistant",
        }
    }
}

impl FromStr for Role {
    type Err = String;

    /// Parses `"user"` or `"assistant"` into a [`Role`].
    ///
    /// # Errors
    /// Returns an error message when `value` is not a supported role string.
    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "user" => Ok(Self::User),
            "assistant" => Ok(Self::Assistant),
            other => Err(format!("unknown message role `{other}`")),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Validate)]
pub struct ChatMessage {
    #[garde(skip)]
    pub role: Role,
    #[garde(custom(validate::non_blank))]
    pub content: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Validate)]
pub struct ChatRequest {
    #[garde(length(min = 1), dive)]
    pub messages: Vec<ChatMessage>,
}

/// Server liveness payload returned by `GET /api/health`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HealthResponse {
    pub status: String,
}

impl HealthResponse {
    /// Returns the standard healthy response (`{"status": "ok"}`).
    pub fn ok() -> Self {
        Self {
            status: "ok".to_string(),
        }
    }
}

/// Lifecycle state of the in-process inference engine reported by `GET /api/weights/status`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EngineStatus {
    Unloaded,
    Loading,
    Ready,
    Failed,
}

/// Loaded-weights readiness payload returned by `GET /api/weights/status`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WeightHealthResponse {
    pub status: EngineStatus,
    pub weights_name: String,
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_context_length: Option<u32>,
    #[serde(default)]
    pub supports_vision: bool,
}

/// Token accounting and context-window state emitted during chat generation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContextUsage {
    pub prompt_tokens: u32,
    pub output_tokens: u32,
    pub context_limit: u32,
    pub weights_context_limit: u32,
    pub omitted_messages: u32,
    pub hit_output_limit: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", content = "data", rename_all = "snake_case")]
pub enum StreamEvent {
    Token(String),
    ResearchStatus(ResearchStatus),
    ToolStatus(ToolActivityStatus),
    Sources(Vec<WebSource>),
    Context(ContextUsage),
    Done,
    Error(String),
}
