//! Shared wire DTOs, limits, and run-record helpers for embedded Python sandbox execution.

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

/// Canonical opening tag emitted around a serialized [`PythonRunRecord`] in streamed and saved
/// assistant replies.
pub const PYTHON_RUN_OPEN_TAG: &str = "<python_run>";

/// Canonical closing tag emitted after a serialized [`PythonRunRecord`].
pub const PYTHON_RUN_CLOSE_TAG: &str = "</python_run>";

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

    /// Formats a compact plain-text result summary suitable for feeding into native tool response
    /// messages or summarized prior conversation history.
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
