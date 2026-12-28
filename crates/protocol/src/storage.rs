use std::str::FromStr;

use garde::Validate;
use serde::{Deserialize, Deserializer, Serialize};

use crate::{
    attachments::AttachmentSummary, chat::Role, research::WebSource, tools::ToolDefinition,
    validate,
};

/// Default title assigned to new untitled conversations.
pub const DEFAULT_CONVERSATION_TITLE: &str = "New chat";

/// Maximum character length allowed for a prompt preset name (`80` characters).
pub const PROMPT_PRESET_NAME_MAX_CHARS: usize = 80;

/// Default maximum number of ranked conversation search hits returned when `limit` is omitted (`20`).
pub const CONVERSATION_SEARCH_DEFAULT_LIMIT: usize = 20;

/// Hard maximum number of ranked conversation search hits allowed per query (`50`).
pub const CONVERSATION_SEARCH_MAX_LIMIT: usize = 50;

/// Maximum trimmed character length allowed for a conversation search query (`200`).
pub const CONVERSATION_SEARCH_MAX_QUERY_CHARS: usize = 200;

/// Minimum allowed idle auto-unload timeout in minutes (`1`, inclusive).
pub const IDLE_UNLOAD_MINUTES_MIN: u32 = 1;

/// Maximum allowed idle auto-unload timeout in minutes (`1440`, inclusive, 24 hours).
pub const IDLE_UNLOAD_MINUTES_MAX: u32 = 1440;

/// Minimum allowed context length in tokens (`512`, inclusive).
pub const CONTEXT_LENGTH_MIN: u32 = 512;

/// Maximum allowed context length in tokens (`262144`, inclusive).
pub const CONTEXT_LENGTH_MAX: u32 = 262_144;

/// Default context length in tokens applied when no custom value is saved (`8192`).
pub const DEFAULT_CONTEXT_LENGTH: u32 = 8_192;

/// Minimum allowed maximum output token cap (`128`, inclusive).
pub const MAX_OUTPUT_TOKENS_MIN: u32 = 128;

/// Maximum allowed maximum output token cap (`65536`, inclusive).
pub const MAX_OUTPUT_TOKENS_MAX: u32 = 65_536;

/// Default maximum output tokens cap applied when no custom value is saved (`Some(4096)`).
pub const DEFAULT_MAX_OUTPUT_TOKENS: Option<u32> = Some(4_096);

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

/// Default local OpenAI-compatible HTTP API state (`false`, opt-in).
pub const DEFAULT_OPENAI_API_ENABLED: bool = false;

/// Default API key requirement for the local OpenAI-compatible HTTP API (`false`).
pub const DEFAULT_OPENAI_API_REQUIRE_KEY: bool = false;

/// KV cache quantization format used by the local inference engine.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KvCacheQuant {
    #[default]
    F16,
    #[serde(rename = "q8_0")]
    Q8_0,
    #[serde(rename = "q4_0")]
    Q4_0,
}

impl KvCacheQuant {
    /// Returns the canonical wire and storage string (`"f16"`, `"q8_0"`, or `"q4_0"`).
    pub fn as_str(self) -> &'static str {
        match self {
            Self::F16 => "f16",
            Self::Q8_0 => "q8_0",
            Self::Q4_0 => "q4_0",
        }
    }
}

impl FromStr for KvCacheQuant {
    type Err = String;

    /// Parses `"f16"`, `"q8_0"`, or `"q4_0"` (case-insensitive) into a [`KvCacheQuant`].
    ///
    /// # Errors
    /// Returns an error message when `value` is not a supported KV cache quantization format.
    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value.trim().to_ascii_lowercase().as_str() {
            "f16" => Ok(Self::F16),
            "q8_0" => Ok(Self::Q8_0),
            "q4_0" => Ok(Self::Q4_0),
            other => Err(format!("unknown kv cache quantization `{other}`")),
        }
    }
}

fn default_context_length() -> u32 {
    DEFAULT_CONTEXT_LENGTH
}

fn default_max_output_tokens() -> Option<u32> {
    DEFAULT_MAX_OUTPUT_TOKENS
}

fn default_enable_thinking() -> bool {
    DEFAULT_ENABLE_THINKING
}

fn default_enable_web_search() -> bool {
    DEFAULT_ENABLE_WEB_SEARCH
}

fn default_enable_python() -> bool {
    DEFAULT_ENABLE_PYTHON
}

/// Returns the default KV cache prefix reuse mode (`true`).
fn default_cache_prompt() -> bool {
    true
}

/// Generation parameters forwarded from persisted settings into local inference engines.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GenerationParams {
    pub temperature: f32,
    pub top_p: f32,
    pub system_prompt: Option<String>,
    #[serde(default = "default_enable_thinking")]
    pub enable_thinking: bool,
    /// Structured tool definitions offered to the inference engine for this turn.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tools: Vec<ToolDefinition>,
    #[serde(default = "default_context_length")]
    pub context_length: u32,
    #[serde(default = "default_max_output_tokens")]
    pub max_output_tokens: Option<u32>,
    #[serde(default)]
    pub kv_cache_quant: KvCacheQuant,
    /// Whether the inference engine reuses and updates its persistent prompt KV cache (`seq_id = 0`).
    ///
    /// One-shot uncached calls set this to `false` so they run on an isolated scratch sequence
    /// without evicting the active conversation prefix.
    #[serde(default = "default_cache_prompt")]
    pub cache_prompt: bool,
    /// Optional stop sequences halting generation when emitted in visible text outside `<think>`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stop_sequences: Vec<String>,
    /// Optional deterministic sampling seed (uses wall-clock entropy when `None`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seed: Option<u32>,
}

impl Default for GenerationParams {
    /// Returns default local generation parameters (`temperature = 0.7`, `top_p = 0.9`,
    /// `enable_thinking = true`, no active tools, `context_length = 8192`,
    /// `max_output_tokens = Some(4096)`, `kv_cache_quant = F16`, `cache_prompt = true`,
    /// no stop sequences, no fixed seed, no system prompt).
    fn default() -> Self {
        Self {
            temperature: DEFAULT_TEMPERATURE,
            top_p: DEFAULT_TOP_P,
            system_prompt: None,
            enable_thinking: DEFAULT_ENABLE_THINKING,
            tools: Vec::new(),
            context_length: DEFAULT_CONTEXT_LENGTH,
            max_output_tokens: DEFAULT_MAX_OUTPUT_TOKENS,
            kv_cache_quant: KvCacheQuant::default(),
            cache_prompt: true,
            stop_sequences: Vec::new(),
            seed: None,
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
    #[serde(default = "default_context_length")]
    pub context_length: u32,
    #[serde(default = "default_max_output_tokens")]
    pub max_output_tokens: Option<u32>,
    #[serde(default)]
    pub kv_cache_quant: KvCacheQuant,
    #[serde(default)]
    pub openai_api_enabled: bool,
    #[serde(default)]
    pub openai_api_require_key: bool,
    #[serde(default)]
    pub openai_api_key: Option<String>,
    #[serde(default)]
    pub openai_api_base_url: Option<String>,
    pub storage_path: String,
    pub conversation_count: u64,
    pub message_count: u64,
}

impl Settings {
    /// Extracts the [`GenerationParams`] currently active in these settings (with `tools` empty;
    /// callers resolve active tool definitions via `ToolRegistry`).
    pub fn generation_params(&self) -> GenerationParams {
        GenerationParams {
            temperature: self.temperature,
            top_p: self.top_p,
            system_prompt: self.system_prompt.clone(),
            enable_thinking: self.enable_thinking,
            tools: Vec::new(),
            context_length: self.context_length,
            max_output_tokens: self.max_output_tokens,
            kv_cache_quant: self.kv_cache_quant,
            cache_prompt: true,
            stop_sequences: Vec::new(),
            seed: None,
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[garde(custom(validate::optional_context_length))]
    pub context_length: Option<u32>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_double_option"
    )]
    #[garde(custom(validate::optional_max_output_tokens))]
    pub max_output_tokens: Option<Option<u32>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[garde(skip)]
    pub kv_cache_quant: Option<KvCacheQuant>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[garde(skip)]
    pub openai_api_enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[garde(skip)]
    pub openai_api_require_key: Option<bool>,
}

/// Deserializes a JSON key that is present as either `null` (`Some(None)`) or a value
/// (`Some(Some(value))`), allowing `#[serde(default)]` to map an absent key to `None`.
pub(crate) fn deserialize_double_option<'de, T, D>(
    deserializer: D,
) -> Result<Option<Option<T>>, D::Error>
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
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<AttachmentSummary>,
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
    #[serde(default)]
    #[garde(custom(validate::message_content_or_attachments(&self.attachment_ids)))]
    pub content: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[garde(custom(validate::attachment_ids))]
    pub attachment_ids: Vec<String>,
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
    #[serde(default)]
    #[garde(custom(validate::edit_content_or_attachments(&self.attachment_ids)))]
    pub content: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[garde(range(min = 1))]
    pub expected_last_message_id: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[garde(custom(validate::optional_attachment_ids))]
    pub attachment_ids: Option<Vec<String>>,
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

/// Validated query parameters accepted by `GET /api/conversations/search`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Validate)]
pub struct SearchConversationsQuery {
    #[garde(custom(validate::search_query))]
    pub q: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[garde(custom(validate::optional_search_limit))]
    pub limit: Option<usize>,
}

/// One contiguous plain or matched text segment inside a highlighted search title or snippet.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchTextSpan {
    pub text: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub matched: bool,
}

/// Indicates whether a conversation search hit matched primarily on its title or on a message body.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConversationSearchMatchKind {
    Title,
    Message,
}

/// One ranked conversation search hit returned by `GET /api/conversations/search`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConversationSearchHit {
    pub conversation: ConversationSummary,
    pub match_kind: ConversationSearchMatchKind,
    #[serde(default)]
    pub matched_message_id: Option<i64>,
    pub title_spans: Vec<SearchTextSpan>,
    #[serde(default)]
    pub snippet: Vec<SearchTextSpan>,
}

/// Bounded full-text conversation search response returned by `GET /api/conversations/search`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConversationSearchResponse {
    pub query: String,
    pub results: Vec<ConversationSearchHit>,
    pub truncated: bool,
}
