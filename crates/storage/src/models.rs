//! Typed Diesel row models mapped to [`crate::schema`] tables.

use diesel::prelude::*;

use crate::schema::{
    attachments, conversations, local_weights, mcp_servers, messages, prompt_presets, search_docs,
    settings,
};

/// Database row for the singleton `settings` table (`id = 1`).
#[derive(Debug, Clone, Queryable, Selectable, Insertable, AsChangeset)]
#[diesel(table_name = settings)]
#[diesel(check_for_backend(diesel::sqlite::Sqlite))]
#[diesel(treat_none_as_null = true)]
pub(crate) struct SettingsRow {
    pub(crate) id: i32,
    pub(crate) active_weight_id: Option<String>,
    pub(crate) auto_load_last_weights: bool,
    pub(crate) active_conversation_id: Option<String>,
    pub(crate) system_prompt: Option<String>,
    pub(crate) temperature: f32,
    pub(crate) top_p: f32,
    pub(crate) updated_at: i64,
    pub(crate) enable_thinking: bool,
    pub(crate) applied_selection_ticket: i64,
    pub(crate) issued_selection_ticket: i64,
    pub(crate) enable_web_search: bool,
    pub(crate) enable_python: bool,
    pub(crate) idle_unload_minutes: Option<i32>,
    pub(crate) context_length: i32,
    pub(crate) max_output_tokens: Option<i32>,
    pub(crate) kv_cache_quant: String,
    pub(crate) openai_api_enabled: bool,
    pub(crate) openai_api_require_key: bool,
    pub(crate) openai_api_key: Option<String>,
}

/// Database row for the `prompt_presets` table.
#[derive(Debug, Clone, Queryable, Selectable)]
#[diesel(table_name = prompt_presets)]
#[diesel(check_for_backend(diesel::sqlite::Sqlite))]
pub(crate) struct PromptPresetRow {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) prompt: String,
    pub(crate) created_at: i64,
    pub(crate) updated_at: i64,
}

/// Insertable payload for creating a new row in `prompt_presets`.
#[derive(Debug, Insertable)]
#[diesel(table_name = prompt_presets)]
pub(crate) struct NewPromptPresetRow<'a> {
    pub(crate) id: &'a str,
    pub(crate) name: &'a str,
    pub(crate) prompt: &'a str,
    pub(crate) created_at: i64,
    pub(crate) updated_at: i64,
}

/// Database row for the `local_weights` table.
#[derive(Debug, Clone, Queryable, Selectable)]
#[diesel(table_name = local_weights)]
#[diesel(check_for_backend(diesel::sqlite::Sqlite))]
pub(crate) struct LocalWeightRow {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) quantization: String,
    pub(crate) entry_path: String,
    pub(crate) files_json: String,
    pub(crate) size_bytes: i64,
    pub(crate) active_label: String,
    pub(crate) created_at: i64,
    pub(crate) mmproj_path: Option<String>,
    pub(crate) mmproj_size_bytes: Option<i64>,
}

/// Insertable payload for creating a new row in `local_weights`.
#[derive(Debug, Insertable)]
#[diesel(table_name = local_weights)]
pub(crate) struct NewLocalWeightRow<'a> {
    pub(crate) id: &'a str,
    pub(crate) name: &'a str,
    pub(crate) quantization: &'a str,
    pub(crate) entry_path: &'a str,
    pub(crate) files_json: &'a str,
    pub(crate) size_bytes: i64,
    pub(crate) active_label: &'a str,
    pub(crate) created_at: i64,
    pub(crate) updated_at: i64,
    pub(crate) mmproj_path: Option<&'a str>,
    pub(crate) mmproj_size_bytes: Option<i64>,
}

/// Database row for the `mcp_servers` table.
#[derive(Debug, Clone, Queryable, Selectable)]
#[diesel(table_name = mcp_servers)]
#[diesel(check_for_backend(diesel::sqlite::Sqlite))]
pub(crate) struct McpServerRow {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) command: String,
    pub(crate) args_json: String,
    pub(crate) cwd: Option<String>,
    pub(crate) env_json: String,
    pub(crate) timeout_secs: i32,
    pub(crate) enabled: bool,
    pub(crate) cached_tools_json: Option<String>,
    pub(crate) created_at: i64,
    pub(crate) updated_at: i64,
}

/// Insertable payload for creating a new row in `mcp_servers`.
#[derive(Debug, Insertable)]
#[diesel(table_name = mcp_servers)]
pub(crate) struct NewMcpServerRow<'a> {
    pub(crate) id: &'a str,
    pub(crate) name: &'a str,
    pub(crate) command: &'a str,
    pub(crate) args_json: &'a str,
    pub(crate) cwd: Option<&'a str>,
    pub(crate) env_json: &'a str,
    pub(crate) timeout_secs: i32,
    pub(crate) enabled: bool,
    pub(crate) cached_tools_json: Option<&'a str>,
    pub(crate) created_at: i64,
    pub(crate) updated_at: i64,
}

/// Database row for the `conversations` table.
#[derive(Debug, Clone, Queryable, Selectable)]
#[diesel(table_name = conversations)]
#[diesel(check_for_backend(diesel::sqlite::Sqlite))]
pub(crate) struct ConversationRow {
    pub(crate) id: String,
    pub(crate) title: String,
    pub(crate) weight_id: Option<String>,
    pub(crate) prompt_preset_id: Option<String>,
    pub(crate) system_prompt: Option<String>,
    pub(crate) created_at: i64,
    pub(crate) updated_at: i64,
}

/// Insertable payload for creating a new row in `conversations`.
#[derive(Debug, Insertable)]
#[diesel(table_name = conversations)]
pub(crate) struct NewConversationRow<'a> {
    pub(crate) id: &'a str,
    pub(crate) title: &'a str,
    pub(crate) weight_id: Option<&'a str>,
    pub(crate) prompt_preset_id: Option<&'a str>,
    pub(crate) system_prompt: Option<&'a str>,
    pub(crate) created_at: i64,
    pub(crate) updated_at: i64,
}

/// Database row for the `messages` table.
#[derive(Debug, Clone, Queryable, Selectable)]
#[diesel(table_name = messages)]
#[diesel(check_for_backend(diesel::sqlite::Sqlite))]
pub(crate) struct MessageRow {
    pub(crate) id: i64,
    pub(crate) role: String,
    pub(crate) content: String,
    pub(crate) weights_name: Option<String>,
    pub(crate) sources_json: Option<String>,
    pub(crate) created_at: i64,
}

/// Insertable payload for appending a new row to `messages`.
#[derive(Debug, Insertable)]
#[diesel(table_name = messages)]
pub(crate) struct NewMessageRow<'a> {
    pub(crate) conversation_id: &'a str,
    pub(crate) role: &'a str,
    pub(crate) content: &'a str,
    pub(crate) weights_name: Option<&'a str>,
    pub(crate) sources_json: Option<&'a str>,
    pub(crate) created_at: i64,
}

/// Insertable payload for creating a new row in `search_docs`.
#[derive(Debug, Insertable)]
#[diesel(table_name = search_docs)]
pub(crate) struct NewSearchDocRow<'a> {
    pub(crate) conversation_id: &'a str,
    pub(crate) message_id: Option<i64>,
    pub(crate) title: &'a str,
    pub(crate) body: &'a str,
}

/// Full database row for the `attachments` table including extracted `content_text` and binary
/// `content_blob`.
#[derive(Debug, Clone, Queryable, Selectable)]
#[diesel(table_name = attachments)]
#[diesel(check_for_backend(diesel::sqlite::Sqlite))]
pub(crate) struct AttachmentRow {
    pub(crate) id: String,
    pub(crate) conversation_id: Option<String>,
    pub(crate) message_id: Option<i64>,
    pub(crate) position: i32,
    pub(crate) filename: String,
    pub(crate) kind: String,
    pub(crate) media_type: String,
    pub(crate) size_bytes: i64,
    pub(crate) extracted_chars: i64,
    pub(crate) content_text: String,
    pub(crate) content_blob: Option<Vec<u8>>,
    pub(crate) page_count: Option<i32>,
    pub(crate) image_width: Option<i32>,
    pub(crate) image_height: Option<i32>,
    pub(crate) truncated: bool,
    pub(crate) created_at: i64,
}

/// Summary-only database projection for `attachments` excluding `content_text` and `content_blob`
/// so conversation loads stay fast and lightweight.
#[derive(Debug, Clone, Queryable, Selectable)]
#[diesel(table_name = attachments)]
#[diesel(check_for_backend(diesel::sqlite::Sqlite))]
pub(crate) struct AttachmentSummaryRow {
    pub(crate) id: String,
    pub(crate) message_id: Option<i64>,
    pub(crate) filename: String,
    pub(crate) kind: String,
    pub(crate) media_type: String,
    pub(crate) size_bytes: i64,
    pub(crate) extracted_chars: i64,
    pub(crate) page_count: Option<i32>,
    pub(crate) image_width: Option<i32>,
    pub(crate) image_height: Option<i32>,
    pub(crate) truncated: bool,
    pub(crate) created_at: i64,
}

/// Insertable payload for creating a staged or cloned row in `attachments`.
#[derive(Debug, Insertable)]
#[diesel(table_name = attachments)]
pub(crate) struct NewAttachmentRow<'a> {
    pub(crate) id: &'a str,
    pub(crate) conversation_id: Option<&'a str>,
    pub(crate) message_id: Option<i64>,
    pub(crate) position: i32,
    pub(crate) filename: &'a str,
    pub(crate) kind: &'a str,
    pub(crate) media_type: &'a str,
    pub(crate) size_bytes: i64,
    pub(crate) extracted_chars: i64,
    pub(crate) content_text: &'a str,
    pub(crate) content_blob: Option<&'a [u8]>,
    pub(crate) page_count: Option<i32>,
    pub(crate) image_width: Option<i32>,
    pub(crate) image_height: Option<i32>,
    pub(crate) truncated: bool,
    pub(crate) created_at: i64,
}
