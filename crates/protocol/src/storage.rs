use garde::Validate;
use serde::{Deserialize, Deserializer, Serialize};

use crate::{chat::Role, research::WebSource, validate};

/// Default title assigned to new untitled conversations.
pub const DEFAULT_CONVERSATION_TITLE: &str = "New chat";

/// Maximum character length allowed for a prompt preset name (`80` characters).
pub const PROMPT_PRESET_NAME_MAX_CHARS: usize = 80;

/// Minimum allowed idle auto-unload timeout in minutes (`1`, inclusive).
pub const IDLE_UNLOAD_MINUTES_MIN: u32 = 1;

/// Maximum allowed idle auto-unload timeout in minutes (`1440`, inclusive, 24 hours).
pub const IDLE_UNLOAD_MINUTES_MAX: u32 = 1440;

/// Minimum allowed sampling temperature (`0.0`, inclusive).
pub const TEMPERATURE_MIN: f32 = 0.0;

/// Maximum allowed sampling temperature (`2.0`, inclusive).
pub const TEMPERATURE_MAX: f32 = 2.0;

/// Exclusive lower bound for nucleus sampling (`top_p > 0.0`).
pub const TOP_P_MIN: f32 = 0.0;

/// Maximum allowed nucleus sampling cutoff (`top_p <= 1.0`).
pub const TOP_P_MAX: f32 = 1.0;

/// Default temperature applied to local inference when no custom value is saved.
pub const DEFAULT_TEMPERATURE: f32 = 0.7;

/// Default nucleus sampling cutoff (`top_p`) applied when no custom value is saved.
pub const DEFAULT_TOP_P: f32 = 0.9;

/// Default thinking mode applied to local inference when no custom value is saved.
pub const DEFAULT_ENABLE_THINKING: bool = true;

/// Default online research tool availability applied when no custom value is saved.
pub const DEFAULT_ENABLE_WEB_SEARCH: bool = true;

/// Default embedded Python auto-run mode applied to local inference when no custom value is saved.
pub const DEFAULT_ENABLE_PYTHON: bool = true;

fn default_enable_thinking() -> bool {
    DEFAULT_ENABLE_THINKING
}

fn default_enable_web_search() -> bool {
    DEFAULT_ENABLE_WEB_SEARCH
}

fn default_enable_python() -> bool {
    DEFAULT_ENABLE_PYTHON
}

/// Generation parameters forwarded from persisted settings into local inference engines.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GenerationParams {
    pub temperature: f32,
    pub top_p: f32,
    pub system_prompt: Option<String>,
    #[serde(default = "default_enable_thinking")]
    pub enable_thinking: bool,
    #[serde(default = "default_enable_python")]
    pub enable_python: bool,
}

impl Default for GenerationParams {
    /// Returns default local generation parameters (`temperature = 0.7`, `top_p = 0.9`,
    /// `enable_thinking = true`, `enable_python = true`, no system prompt).
    fn default() -> Self {
        Self {
            temperature: DEFAULT_TEMPERATURE,
            top_p: DEFAULT_TOP_P,
            system_prompt: None,
            enable_thinking: DEFAULT_ENABLE_THINKING,
            enable_python: DEFAULT_ENABLE_PYTHON,
        }
    }
}

/// Persisted backend settings and storage summary returned by `GET /api/settings` and
/// `PATCH /api/settings`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Settings {
    pub active_weight_id: Option<String>,
    pub auto_load_last_weights: bool,
    #[serde(default)]
    pub idle_unload_minutes: Option<u32>,
    pub active_conversation_id: Option<String>,
    pub system_prompt: Option<String>,
    pub temperature: f32,
    pub top_p: f32,
    #[serde(default = "default_enable_thinking")]
    pub enable_thinking: bool,
    #[serde(default = "default_enable_web_search")]
    pub enable_web_search: bool,
    #[serde(default = "default_enable_python")]
    pub enable_python: bool,
    pub storage_path: String,
    pub conversation_count: u64,
    pub message_count: u64,
}

impl Settings {
    /// Extracts the [`GenerationParams`] currently active in these settings.
    pub fn generation_params(&self) -> GenerationParams {
        GenerationParams {
            temperature: self.temperature,
            top_p: self.top_p,
            system_prompt: self.system_prompt.clone(),
            enable_thinking: self.enable_thinking,
            enable_python: self.enable_python,
        }
    }
}

/// Partial settings update payload accepted by `PATCH /api/settings`.
///
/// Nullable fields distinguish an omitted key (`None`, preserve current value) from an explicit
/// `null` (`Some(None)`, clear the saved value) and a string value (`Some(Some(...))`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, Validate)]
pub struct SettingsPatch {
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_double_option"
    )]
    #[garde(skip)]
    pub active_weight_id: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[garde(skip)]
    pub auto_load_last_weights: Option<bool>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_double_option"
    )]
    #[garde(custom(validate::optional_idle_unload_minutes))]
    pub idle_unload_minutes: Option<Option<u32>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_double_option"
    )]
    #[garde(skip)]
    pub active_conversation_id: Option<Option<String>>,
    /// Optional server-issued order for this conversation selection and its retries.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[garde(range(min = 1))]
    pub selection_ticket: Option<i64>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_double_option"
    )]
    #[garde(skip)]
    pub system_prompt: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[garde(custom(validate::optional_temperature))]
    pub temperature: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[garde(custom(validate::optional_top_p))]
    pub top_p: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[garde(skip)]
    pub enable_thinking: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[garde(skip)]
    pub enable_web_search: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[garde(skip)]
    pub enable_python: Option<bool>,
}

/// Deserializes a JSON key that is present as either `null` (`Some(None)`) or a value
/// (`Some(Some(value))`), allowing `#[serde(default)]` to map an absent key to `None`.
fn deserialize_double_option<'de, T, D>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    T: Deserialize<'de>,
    D: Deserializer<'de>,
{
    Deserialize::deserialize(deserializer).map(Some)
}

/// Summary row for one persisted conversation returned by `GET /api/conversations`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConversationSummary {
    pub id: String,
    pub title: String,
    pub weight_id: Option<String>,
    pub message_count: u64,
    pub created_at: i64,
    pub updated_at: i64,
}

/// One persisted message inside a [`Conversation`], preserving the active weights display name for
/// historical assistant replies.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredMessage {
    pub id: i64,
    pub role: Role,
    pub content: String,
    pub weights_name: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sources: Vec<WebSource>,
    pub created_at: i64,
}

/// Persisted reusable system prompt preset returned by `/api/prompt-presets`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PromptPreset {
    pub id: String,
    pub name: String,
    pub prompt: String,
    pub created_at: i64,
    pub updated_at: i64,
}

/// Request body accepted by `POST /api/prompt-presets`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Validate)]
pub struct CreatePromptPresetRequest {
    #[garde(custom(validate::preset_name))]
    pub name: String,
    #[garde(custom(validate::non_blank))]
    pub prompt: String,
}

/// Partial update payload accepted by `PATCH /api/prompt-presets/{id}`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, Validate)]
pub struct UpdatePromptPresetRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[garde(custom(validate::optional_preset_name))]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[garde(custom(validate::optional_non_blank))]
    pub prompt: Option<String>,
}

/// Full persisted conversation with ordered messages returned by `GET /api/conversations/{id}`,
/// `POST /api/conversations`, and `PATCH /api/conversations/{id}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Conversation {
    pub id: String,
    pub title: String,
    pub weight_id: Option<String>,
    #[serde(default)]
    pub prompt_preset_id: Option<String>,
    #[serde(default)]
    pub system_prompt: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
    pub messages: Vec<StoredMessage>,
}

/// Request body accepted by `POST /api/conversations`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, Validate)]
pub struct CreateConversationRequest {
    #[serde(default)]
    #[garde(skip)]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[garde(custom(validate::optional_non_blank))]
    pub prompt_preset_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[garde(skip)]
    pub system_prompt: Option<String>,
}

/// Partial update payload accepted by `PATCH /api/conversations/{id}`.
///
/// Nullable prompt fields distinguish an omitted key (`None`, preserve current value) from an
/// explicit `null` (`Some(None)`, clear to Default) and a string value (`Some(Some(...))`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, Validate)]
pub struct UpdateConversationRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[garde(custom(validate::optional_non_blank))]
    pub title: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_double_option"
    )]
    #[garde(custom(validate::optional_double_non_blank))]
    pub prompt_preset_id: Option<Option<String>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_double_option"
    )]
    #[garde(skip)]
    pub system_prompt: Option<Option<String>>,
}

/// Request body accepted by `POST /api/conversations/{id}/messages`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Validate)]
pub struct SendConversationMessageRequest {
    #[garde(custom(validate::non_blank))]
    pub content: String,
}

/// Optional request body accepted by `POST /api/conversations/{id}/regenerate`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, Validate)]
pub struct RegenerateReplyRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[garde(range(min = 1))]
    pub expected_message_id: Option<i64>,
}

/// Request body accepted by `POST /api/conversations/{id}/messages/{message_id}/edit`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Validate)]
pub struct EditConversationMessageRequest {
    #[garde(custom(validate::non_blank))]
    pub content: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[garde(range(min = 1))]
    pub expected_last_message_id: Option<i64>,
}

/// Request body accepted by `POST /api/conversations/{id}/fork`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Validate)]
pub struct ForkConversationRequest {
    #[garde(range(min = 1))]
    pub message_id: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[garde(custom(validate::optional_non_blank))]
    pub title: Option<String>,
}
