//! Built-in `run_python` tool backed by [`SandboxRunner`] (embedded pure-Rust Python sandbox).

use std::sync::Arc;

use futures::channel::mpsc::UnboundedSender;
use protocol::{
    PYTHON_TOOL_NAME, PythonRunRecord, SandboxLanguage, SandboxRunRequest, SandboxRunResponse,
    SandboxRunStatus, StreamEvent, ToolDefinition,
};
use sandbox::SandboxRunner;

use crate::{
    error::ToolError,
    interface::{Tool, ToolContext, ToolFuture, ToolOutput, parse_string_argument},
};

const PYTHON_TOOL_DESCRIPTION: &str = "\
Run pure Python code in an isolated sandbox (standard library including math, json, re, datetime, \
collections, itertools, functools, random, hashlib; no external packages, no network or host file \
access). Returns printed output and the final expression value.";

const PYTHON_TOOL_PARAMETERS_JSON: &str = "\
{\"type\":\"object\",\"properties\":{\"code\":{\"type\":\"string\",\"description\":\"Pure Python source code to execute.\"}},\"required\":[\"code\"]}";

/// Built-in `"run_python"` [`Tool`] executing pure Python inside an isolated [`SandboxRunner`].
pub struct PythonTool {
    sandbox: Arc<dyn SandboxRunner>,
}

impl PythonTool {
    /// Creates a [`PythonTool`] wrapping `sandbox`.
    pub fn new(sandbox: Arc<dyn SandboxRunner>) -> Self {
        Self { sandbox }
    }
}

impl Tool for PythonTool {
    /// Returns the JSON Schema [`ToolDefinition`] for `run_python`.
    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: PYTHON_TOOL_NAME.to_string(),
            description: PYTHON_TOOL_DESCRIPTION.to_string(),
            parameters_json: PYTHON_TOOL_PARAMETERS_JSON.to_string(),
        }
    }

    /// Returns [`PYTHON_TOOL_NAME`] (`"run_python"`).
    fn name(&self) -> &'static str {
        PYTHON_TOOL_NAME
    }

    /// Parses the `code` argument, executes it in [`SandboxRunner`] with the turn's mounted
    /// `/attachments/` files, wraps the outcome into a [`PythonRunRecord`], and returns both the
    /// summary text for inference weights and the `<python_run>` stream card.
    ///
    /// # Errors
    /// Returns [`ToolError::InvalidInput`] without emitting a `<python_run>` card when
    /// `arguments_json` is invalid or `code` is missing or blank.
    fn execute<'a>(
        &'a self,
        arguments_json: &'a str,
        ctx: &'a mut ToolContext,
        _status_tx: &'a UnboundedSender<StreamEvent>,
    ) -> ToolFuture<'a, Result<ToolOutput, ToolError>> {
        Box::pin(async move {
            let code = parse_string_argument(arguments_json, "code")?;
            if code.trim().is_empty() {
                return Err(ToolError::InvalidInput(
                    "Python `code` argument must not be empty".to_string(),
                ));
            }

            let request = SandboxRunRequest {
                language: SandboxLanguage::Python,
                code: code.clone(),
                timeout_ms: None,
                conversation_id: None,
            };
            let record = match self
                .sandbox
                .run(request, ctx.sandbox_files().to_vec())
                .await
            {
                Ok(response) => PythonRunRecord::from_response(code, &response),
                Err(err) => {
                    let fallback = SandboxRunResponse {
                        status: SandboxRunStatus::Failed,
                        stdout: String::new(),
                        stderr: err.to_string(),
                        result: None,
                        duration_ms: 0,
                        truncated: false,
                    };
                    PythonRunRecord::from_response(code, &fallback)
                }
            };

            Ok(ToolOutput {
                model_content: record.summary_text(),
                stream_token: Some(format!("{}\n", record.to_tag())),
            })
        })
    }
}
