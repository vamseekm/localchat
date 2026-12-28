//! Shared wire DTOs, limits, and call-record helpers for local stdio MCP tool servers.

use std::fmt;

use garde::Validate;
use serde::{Deserialize, Serialize};

use crate::{storage::deserialize_double_option, validate};

/// Maximum character length allowed for an MCP server display name (`80` characters).
pub const MCP_SERVER_NAME_MAX_CHARS: usize = 80;

/// Maximum number of active configured MCP servers (`32`).
pub const MCP_MAX_SERVERS: usize = 32;

/// Maximum number of command arguments permitted per MCP server (`64`).
pub const MCP_MAX_ARGS: usize = 64;

/// Maximum UTF-8 byte length permitted for a single MCP command argument (`4 KiB`).
pub const MCP_MAX_ARG_BYTES: usize = 4_096;

/// Maximum UTF-8 byte length permitted for an MCP server command executable (`1 KiB`).
pub const MCP_MAX_COMMAND_BYTES: usize = 1_024;

/// Maximum UTF-8 byte length permitted for an MCP working directory path (`4 KiB`).
pub const MCP_MAX_CWD_BYTES: usize = 4_096;

/// Maximum number of environment variables permitted per MCP server (`32`).
pub const MCP_MAX_ENV_VARS: usize = 32;

/// Maximum UTF-8 byte length permitted for a single environment variable value (`8 KiB`).
pub const MCP_MAX_ENV_VALUE_BYTES: usize = 8_192;

/// Default per-call wall-clock timeout for MCP tool calls in seconds (`30 s`).
pub const MCP_DEFAULT_TIMEOUT_SECS: u32 = 30;

/// Minimum allowed MCP tool-call timeout in seconds (`5 s`).
pub const MCP_MIN_TIMEOUT_SECS: u32 = 5;

/// Maximum allowed MCP tool-call timeout in seconds (`300 s`).
pub const MCP_MAX_TIMEOUT_SECS: u32 = 300;

/// Maximum number of active MCP tools advertised across all enabled servers (`32`).
pub const MCP_MAX_ACTIVE_TOOLS: usize = 32;

/// Canonical opening tag emitted around a serialized [`McpCallRecord`] in streamed and saved
/// assistant replies.
pub const MCP_CALL_OPEN_TAG: &str = "<mcp_call>";

/// Canonical closing tag emitted after a serialized [`McpCallRecord`].
pub const MCP_CALL_CLOSE_TAG: &str = "</mcp_call>";

/// Runtime lifecycle status of one configured local MCP server.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum McpServerStatus {
    Disabled,
    #[default]
    Idle,
    Connecting,
    Running,
    Error,
}

/// Discovered tool descriptor exposed by a local MCP server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpToolInfo {
    pub name: String,
    pub exposed_name: String,
    pub description: String,
    pub parameters_json: String,
}

/// One environment variable assignment sent when creating or updating an MCP server.
///
/// On `PATCH`, `value: None` preserves the existing saved secret value for `key` while
/// `value: Some(next)` sets or replaces it.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpEnvPatch {
    pub key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
}

impl fmt::Debug for McpEnvPatch {
    /// Formats `key` while redacting any secret `value`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("McpEnvPatch")
            .field("key", &self.key)
            .field("value", &self.value.as_ref().map(|_| "[REDACTED]"))
            .finish()
    }
}

/// Safe wire representation of one configured MCP server returned by `/api/mcp-servers*`.
///
/// Never includes raw environment variable values, exposing only sorted `env_keys`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpServerView {
    pub id: String,
    pub name: String,
    pub command: String,
    pub args: Vec<String>,
    pub cwd: Option<String>,
    pub env_keys: Vec<String>,
    pub timeout_secs: u32,
    pub enabled: bool,
    pub status: McpServerStatus,
    pub tools: Vec<McpToolInfo>,
    #[serde(default)]
    pub truncated_tools: u32,
    pub last_error: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

/// Returns the default per-call MCP timeout (`30` seconds) for serde deserialization.
fn default_mcp_timeout_secs() -> u32 {
    MCP_DEFAULT_TIMEOUT_SECS
}

/// Returns the default enabled state (`true`) for newly created MCP servers.
fn default_mcp_enabled() -> bool {
    true
}

/// Validated request body accepted by `POST /api/mcp-servers`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, Validate)]
pub struct CreateMcpServerRequest {
    #[garde(custom(validate::mcp_server_name))]
    pub name: String,
    #[garde(custom(validate::mcp_command))]
    pub command: String,
    #[serde(default)]
    #[garde(custom(validate::mcp_args))]
    pub args: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[garde(custom(validate::optional_mcp_cwd))]
    pub cwd: Option<String>,
    #[serde(default)]
    #[garde(custom(validate::mcp_create_env))]
    pub env: Vec<McpEnvPatch>,
    #[serde(default = "default_mcp_timeout_secs")]
    #[garde(custom(validate::mcp_timeout_secs))]
    pub timeout_secs: u32,
    #[serde(default = "default_mcp_enabled")]
    #[garde(skip)]
    pub enabled: bool,
}

impl fmt::Debug for CreateMcpServerRequest {
    /// Formats server configuration while redacting environment variable values.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CreateMcpServerRequest")
            .field("name", &self.name)
            .field("command", &self.command)
            .field("args", &self.args)
            .field("cwd", &self.cwd)
            .field("env", &self.env)
            .field("timeout_secs", &self.timeout_secs)
            .field("enabled", &self.enabled)
            .finish()
    }
}

/// Validated partial update payload accepted by `PATCH /api/mcp-servers/{id}`.
///
/// `cwd` uses tri-state semantics (`None` preserves, `Some(None)` clears, `Some(Some(path))` sets).
/// `env` replaces the key set when present, preserving existing saved values where
/// [`McpEnvPatch::value`] is `None`.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize, Validate)]
pub struct UpdateMcpServerRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[garde(custom(validate::optional_mcp_server_name))]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[garde(custom(validate::optional_mcp_command))]
    pub command: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[garde(custom(validate::optional_mcp_args))]
    pub args: Option<Vec<String>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_double_option"
    )]
    #[garde(custom(validate::optional_double_mcp_cwd))]
    pub cwd: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[garde(custom(validate::optional_mcp_patch_env))]
    pub env: Option<Vec<McpEnvPatch>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[garde(custom(validate::optional_mcp_timeout_secs))]
    pub timeout_secs: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[garde(skip)]
    pub enabled: Option<bool>,
}

impl fmt::Debug for UpdateMcpServerRequest {
    /// Formats update fields while redacting environment variable values.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("UpdateMcpServerRequest")
            .field("name", &self.name)
            .field("command", &self.command)
            .field("args", &self.args)
            .field("cwd", &self.cwd)
            .field("env", &self.env)
            .field("timeout_secs", &self.timeout_secs)
            .field("enabled", &self.enabled)
            .finish()
    }
}

/// Live tool-execution status emitted over SSE while an MCP tool call is in progress.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolActivityStatus {
    pub server_name: String,
    pub tool_name: String,
}

/// Terminal outcome of one MCP tool execution.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum McpCallStatus {
    Completed,
    Failed,
    TimedOut,
}

/// Persisted and streamed record of one MCP tool execution inside an assistant reply
/// (`<mcp_call>{...}</mcp_call>`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpCallRecord {
    pub server_name: String,
    pub tool_name: String,
    pub arguments_json: String,
    pub status: McpCallStatus,
    pub output: String,
    pub duration_ms: u64,
    pub truncated: bool,
}

impl McpCallRecord {
    /// Serializes this record into a canonical `<mcp_call>...</mcp_call>` tag block safe to
    /// stream and persist inside assistant reply text.
    ///
    /// Escapes `<` as `\u003c` inside the JSON payload so embedded `</mcp_call>`, `<think>`,
    /// `</think>`, or `<python_run>` sequences in tool arguments or output never break reply
    /// parsing or history sanitization.
    pub fn to_tag(&self) -> String {
        let json = serde_json::to_string(self)
            .unwrap_or_else(|_| "{}".to_string())
            .replace('<', "\\u003c");
        format!("{MCP_CALL_OPEN_TAG}{json}{MCP_CALL_CLOSE_TAG}")
    }

    /// Formats a compact plain-text result summary suitable for summarized prior conversation
    /// history.
    pub fn summary_text(&self) -> String {
        let trimmed = self.output.trim();
        if trimmed.is_empty() {
            return match self.status {
                McpCallStatus::Completed => "(no output)".to_string(),
                McpCallStatus::Failed => "tool call failed".to_string(),
                McpCallStatus::TimedOut => "tool call timed out".to_string(),
            };
        }
        if self.truncated {
            format!("{trimmed}\n(output truncated)")
        } else {
            trimmed.to_string()
        }
    }

    /// Replaces any `<mcp_call>...</mcp_call>` tags in `raw` with concise plain-text notes so
    /// prior assistant history stays compact and free of UI transport markup.
    pub fn strip_from_history(raw: &str) -> String {
        let mut out = String::with_capacity(raw.len());
        let mut rest = raw;
        while let Some((before, after_open)) = rest.split_once(MCP_CALL_OPEN_TAG) {
            out.push_str(before);
            let Some((json, after_close)) = after_open.split_once(MCP_CALL_CLOSE_TAG) else {
                // Incomplete tag at end of a stopped reply: drop trailing transport markup.
                rest = "";
                break;
            };
            if let Ok(record) = serde_json::from_str::<Self>(json) {
                let note = record.summary_text();
                if !out.is_empty() && !out.ends_with('\n') {
                    out.push('\n');
                }
                out.push_str(&format!(
                    "[MCP {} · {}]\n{}",
                    record.server_name, record.tool_name, note
                ));
                if !after_close.starts_with('\n') && !after_close.is_empty() {
                    out.push('\n');
                }
            }
            rest = after_close;
        }
        out.push_str(rest);
        out.trim().to_string()
    }
}
