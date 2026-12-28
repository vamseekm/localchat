//! Shared wire DTOs, limits, tool-call tags, and run-record helpers for embedded Python
//! sandbox execution.

use garde::Validate;
use serde::{Deserialize, Serialize};

use crate::validate;

/// Maximum UTF-8 byte length accepted for a single sandbox script (`64 KiB`).
pub const SANDBOX_MAX_CODE_BYTES: usize = 65_536;

/// Default wall-clock execution timeout in milliseconds (`5 s`).
pub const SANDBOX_DEFAULT_TIMEOUT_MS: u64 = 5_000;

/// Minimum allowed execution timeout in milliseconds (`100 ms`).
pub const SANDBOX_MIN_TIMEOUT_MS: u64 = 100;

/// Maximum allowed execution timeout in milliseconds (`15 s`).
pub const SANDBOX_MAX_TIMEOUT_MS: u64 = 15_000;

/// Canonical opening tag emitted by local weights before a tool call.
pub const TOOL_CALL_OPEN_TAG: &str = "<tool_call>";

/// Canonical closing tag emitted by local weights after a tool call.
pub const TOOL_CALL_CLOSE_TAG: &str = "</tool_call>";

/// Canonical opening tag wrapping sandbox tool results fed back to local weights.
pub const TOOL_RESPONSE_OPEN_TAG: &str = "<tool_response>";

/// Canonical closing tag wrapping sandbox tool results fed back to local weights.
pub const TOOL_RESPONSE_CLOSE_TAG: &str = "</tool_response>";

/// Canonical opening tag emitted around a serialized [`PythonRunRecord`] in streamed and saved
/// assistant replies.
pub const PYTHON_RUN_OPEN_TAG: &str = "<python_run>";

/// Canonical closing tag emitted after a serialized [`PythonRunRecord`].
pub const PYTHON_RUN_CLOSE_TAG: &str = "</python_run>";

/// Canonical tool name advertised to local weights for running Python code.
pub const PYTHON_TOOL_NAME: &str = "run_python";

/// Programming language supported by the embedded sandbox.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SandboxLanguage {
    #[default]
    Python,
}

/// Terminal outcome of one sandboxed script execution.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SandboxRunStatus {
    Completed,
    Failed,
    TimedOut,
    LimitExceeded,
}

/// Validated request body accepted by `POST /api/sandbox/run`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Validate)]
pub struct SandboxRunRequest {
    #[serde(default)]
    #[garde(skip)]
    pub language: SandboxLanguage,
    #[garde(custom(validate::sandbox_code))]
    pub code: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[garde(custom(validate::optional_sandbox_timeout))]
    pub timeout_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[garde(custom(validate::optional_non_blank))]
    pub conversation_id: Option<String>,
}

/// Captured output and status returned by `POST /api/sandbox/run`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SandboxRunResponse {
    pub status: SandboxRunStatus,
    pub stdout: String,
    pub stderr: String,
    pub result: Option<String>,
    pub duration_ms: u64,
    pub truncated: bool,
}

/// Parsed `run_python` tool call extracted from a `<tool_call>...</tool_call>` block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PythonToolCall {
    pub code: String,
    pub start: usize,
    pub end: usize,
}

#[derive(Deserialize)]
struct RawToolCallPayload {
    name: String,
    arguments: serde_json::Value,
}

#[derive(Deserialize)]
struct RawPythonArgs {
    code: String,
}

impl PythonToolCall {
    /// Finds and parses the first `<tool_call>...</tool_call>` block invoking [`PYTHON_TOOL_NAME`]
    /// in `raw`, returning `None` if no complete valid Python tool call is present.
    pub fn find_first(raw: &str) -> Option<Self> {
        let mut offset = 0;
        while let Some(rel_open) = raw[offset..].find(TOOL_CALL_OPEN_TAG) {
            let start = offset + rel_open;
            let body_start = start + TOOL_CALL_OPEN_TAG.len();
            let rel_close = raw[body_start..].find(TOOL_CALL_CLOSE_TAG)?;
            let body = raw[body_start..body_start + rel_close].trim();
            let end = body_start + rel_close + TOOL_CALL_CLOSE_TAG.len();

            if let Some(code) = parse_python_tool_json(body).or_else(|| parse_python_tool_xml(body))
            {
                return Some(Self { code, start, end });
            }
            offset = end;
        }
        None
    }
}

/// Parses the JSON payload inside `<tool_call>...</tool_call>` and extracts the Python `code`
/// argument when the tool name matches [`PYTHON_TOOL_NAME`].
fn parse_python_tool_json(body: &str) -> Option<String> {
    let payload: RawToolCallPayload = serde_json::from_str(body).ok()?;
    if payload.name.trim() != PYTHON_TOOL_NAME {
        return None;
    }
    let code = match payload.arguments {
        serde_json::Value::Object(map) => map.get("code")?.as_str()?.to_string(),
        serde_json::Value::String(encoded) => {
            serde_json::from_str::<RawPythonArgs>(&encoded).ok()?.code
        }
        _ => return None,
    };
    if code.trim().is_empty() {
        return None;
    }
    Some(code)
}

/// Parses a Qwen3.5/Qwen4 XML tool-call payload inside `<tool_call>...</tool_call>`:
/// `<function=run_python><parameter=code>\n...\n</parameter></function>`.
fn parse_python_tool_xml(body: &str) -> Option<String> {
    const FN_PREFIX: &str = "<function=";
    const FN_CLOSE: &str = "</function>";
    const PARAM_PREFIX: &str = "<parameter=";
    const PARAM_CLOSE: &str = "</parameter>";

    let open_start = body.find(FN_PREFIX)?;
    let name_start = open_start + FN_PREFIX.len();
    let name_rel_end = body[name_start..].find('>')?;
    let fn_name = trim_xml_attr(&body[name_start..name_start + name_rel_end]);
    if fn_name != PYTHON_TOOL_NAME {
        return None;
    }

    let after_fn_open = name_start + name_rel_end + 1;
    let fn_end = body[after_fn_open..].rfind(FN_CLOSE)?;
    let fn_body = &body[after_fn_open..after_fn_open + fn_end];

    let mut cursor = 0;
    while let Some(rel_param) = fn_body[cursor..].find(PARAM_PREFIX) {
        let p_name_start = cursor + rel_param + PARAM_PREFIX.len();
        let p_name_rel_end = fn_body[p_name_start..].find('>')?;
        let param_name = trim_xml_attr(&fn_body[p_name_start..p_name_start + p_name_rel_end]);
        let val_start = p_name_start + p_name_rel_end + 1;
        let val_rel_end = fn_body[val_start..].find(PARAM_CLOSE)?;
        let raw_val = &fn_body[val_start..val_start + val_rel_end];
        if param_name == "code" {
            let code = strip_xml_param_newlines(raw_val);
            return (!code.trim().is_empty()).then(|| code.to_string());
        }
        cursor = val_start + val_rel_end + PARAM_CLOSE.len();
    }
    None
}

/// Trims surrounding whitespace and optional quotes from an XML `<tag=name>` identifier.
fn trim_xml_attr(raw: &str) -> &str {
    raw.trim().trim_matches(|c| c == '"' || c == '\'')
}

/// Strips one outer leading/trailing line break inserted by XML `<parameter=...>` formatting
/// without disturbing Python indentation.
fn strip_xml_param_newlines(raw: &str) -> &str {
    let stripped = raw
        .strip_prefix("\r\n")
        .or_else(|| raw.strip_prefix('\n'))
        .unwrap_or(raw);
    stripped
        .strip_suffix("\r\n")
        .or_else(|| stripped.strip_suffix('\n'))
        .unwrap_or(stripped)
}

/// Persisted and streamed record of one automatic AI Python sandbox execution inside an assistant
/// reply (`<python_run>{...}</python_run>`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PythonRunRecord {
    pub code: String,
    pub status: SandboxRunStatus,
    pub stdout: String,
    pub stderr: String,
    pub result: Option<String>,
    pub duration_ms: u64,
    pub truncated: bool,
}

impl PythonRunRecord {
    /// Builds a [`PythonRunRecord`] from the executed `code` and sandbox `response`.
    pub fn from_response(code: String, response: &SandboxRunResponse) -> Self {
        Self {
            code,
            status: response.status,
            stdout: response.stdout.clone(),
            stderr: response.stderr.clone(),
            result: response.result.clone(),
            duration_ms: response.duration_ms,
            truncated: response.truncated,
        }
    }

    /// Serializes this record into a canonical `<python_run>...</python_run>` tag block safe to
    /// stream and persist inside assistant reply text.
    ///
    /// Escapes any literal `</python_run>` sequence inside JSON strings so tag parsing never splits
    /// prematurely.
    pub fn to_tag(&self) -> String {
        let json = serde_json::to_string(self)
            .unwrap_or_else(|_| "{}".to_string())
            .replace("</python_run>", "<\\/python_run>");
        format!("{PYTHON_RUN_OPEN_TAG}{json}{PYTHON_RUN_CLOSE_TAG}")
    }

    /// Formats a compact plain-text result summary suitable for feeding into `<tool_response>` or
    /// summarized prior conversation history.
    pub fn summary_text(&self) -> String {
        let mut parts = Vec::new();
        if !self.stdout.trim().is_empty() {
            parts.push(format!("stdout:\n{}", self.stdout.trim_end()));
        }
        if let Some(res) = self.result.as_deref().filter(|s| !s.trim().is_empty()) {
            parts.push(format!("result: {res}"));
        }
        if !self.stderr.trim().is_empty() {
            parts.push(format!("stderr:\n{}", self.stderr.trim_end()));
        }
        if self.truncated {
            parts.push("(output truncated)".to_string());
        }
        if parts.is_empty() {
            match self.status {
                SandboxRunStatus::Completed => "(no output)".to_string(),
                SandboxRunStatus::Failed => "execution failed".to_string(),
                SandboxRunStatus::TimedOut => "execution timed out".to_string(),
                SandboxRunStatus::LimitExceeded => "execution resource limit exceeded".to_string(),
            }
        } else {
            parts.join("\n")
        }
    }

    /// Replaces any `<python_run>...</python_run>` tags in `raw` with concise plain-text output
    /// notes so prior assistant history remains compact and free of UI transport tags.
    pub fn strip_from_history(raw: &str) -> String {
        let mut out = String::with_capacity(raw.len());
        let mut rest = raw;
        while let Some((before, after_open)) = rest.split_once(PYTHON_RUN_OPEN_TAG) {
            out.push_str(before);
            let Some((json, after_close)) = after_open.split_once(PYTHON_RUN_CLOSE_TAG) else {
                // Incomplete tag at end of partial saved message: drop trailing transport markup.
                rest = "";
                break;
            };
            if let Ok(record) = serde_json::from_str::<Self>(json) {
                let note = record.summary_text();
                if !out.is_empty() && !out.ends_with('\n') {
                    out.push('\n');
                }
                out.push_str("[Python output]\n");
                out.push_str(&note);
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
