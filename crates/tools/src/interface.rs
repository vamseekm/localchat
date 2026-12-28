//! Core tool trait, turn-scoped context/citation ledger, structured output, and JSON argument
//! parsing helpers shared across built-in and custom [`Tool`] implementations.

use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;

use futures::channel::mpsc::UnboundedSender;
use protocol::{StreamEvent, ToolDefinition, WebSource};
use sandbox::SandboxFile;

use crate::error::ToolError;

/// Boxed async future returned by [`Tool::execute`].
pub type ToolFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Turn-scoped execution context shared across sequential tool calls in one chat turn.
///
/// Holds read-only mounted `/attachments/` files for sandbox execution and a deduplicated global
/// citation ledger so multiple web search calls share consistent 1-based `[1]`, `[2]`, ... indices.
#[derive(Debug, Default)]
pub struct ToolContext {
    sandbox_files: Vec<SandboxFile>,
    sources: Vec<WebSource>,
    source_indices: HashMap<String, usize>,
}

impl ToolContext {
    /// Creates a new [`ToolContext`] exposing read-only `sandbox_files` and an empty citation
    /// ledger.
    pub fn new(sandbox_files: Vec<SandboxFile>) -> Self {
        Self {
            sandbox_files,
            sources: Vec::new(),
            source_indices: HashMap::new(),
        }
    }

    /// Registers `source` in the turn-wide citation ledger, returning its stable 1-based index.
    ///
    /// Duplicate URLs (ignoring surrounding whitespace and trailing `/`) reuse their existing
    /// index without creating duplicate entries.
    pub fn register_source(&mut self, source: WebSource) -> usize {
        let key = normalize_source_key(&source.url);
        if let Some(&index) = self.source_indices.get(&key) {
            if let Some(existing) = self.sources.get_mut(index - 1)
                && existing.snippet.is_none()
                && source.snippet.is_some()
            {
                existing.snippet = source.snippet;
            }
            return index;
        }
        self.sources.push(source);
        let index = self.sources.len();
        self.source_indices.insert(key, index);
        index
    }

    /// Returns all unique [`WebSource`] citations collected so far in this turn.
    pub fn sources(&self) -> &[WebSource] {
        &self.sources
    }

    /// Returns the read-only `/attachments/` files mounted for this turn.
    pub fn sandbox_files(&self) -> &[SandboxFile] {
        &self.sandbox_files
    }
}

/// Structured output returned by a [`Tool`] execution.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolOutput {
    /// Plain-text result fed back to inference weights inside a native `tool` turn.
    pub model_content: String,
    /// Optional inline stream token emitted immediately to the browser SSE stream (for example, a
    /// `<python_run>...</python_run>\n` card).
    pub stream_token: Option<String>,
}

/// Async tool interface invokable by [`crate::ToolRegistry`] during chat turns.
pub trait Tool: Send + Sync {
    /// Returns the structured [`ToolDefinition`] schema advertised to inference weights.
    fn definition(&self) -> ToolDefinition;

    /// Returns the unique lowercase identifier used to invoke this tool (for example,
    /// `"web_search"`, `"run_python"`, or `"mcp__filesystem__read_file"`).
    fn name(&self) -> &str;

    /// Executes the tool for JSON-encoded `arguments_json` using turn-scoped `ctx`, optionally
    /// emitting live [`StreamEvent`] progress frames to `status_tx`.
    ///
    /// # Errors
    /// Returns [`ToolError`] if `arguments_json` is invalid or tool execution fails.
    fn execute<'a>(
        &'a self,
        arguments_json: &'a str,
        ctx: &'a mut ToolContext,
        status_tx: &'a UnboundedSender<StreamEvent>,
    ) -> ToolFuture<'a, Result<ToolOutput, ToolError>>;
}

/// Parses a JSON object (or double-encoded JSON object string) and extracts the string `field`.
///
/// # Errors
/// Returns [`ToolError::InvalidInput`] if `arguments_json` is not a valid JSON object or does not
/// contain a string value for `field`.
pub(crate) fn parse_string_argument(
    arguments_json: &str,
    field: &str,
) -> Result<String, ToolError> {
    let raw: serde_json::Value = serde_json::from_str(arguments_json)
        .map_err(|err| ToolError::InvalidInput(format!("invalid JSON arguments: {err}")))?;
    let object = match raw {
        serde_json::Value::Object(map) => map,
        serde_json::Value::String(encoded) => {
            match serde_json::from_str::<serde_json::Value>(&encoded) {
                Ok(serde_json::Value::Object(map)) => map,
                _ => {
                    return Err(ToolError::InvalidInput(format!(
                        "tool arguments must be a JSON object containing `{field}`"
                    )));
                }
            }
        }
        _ => {
            return Err(ToolError::InvalidInput(format!(
                "tool arguments must be a JSON object containing `{field}`"
            )));
        }
    };

    object
        .get(field)
        .and_then(serde_json::Value::as_str)
        .map(ToString::to_string)
        .ok_or_else(|| {
            ToolError::InvalidInput(format!("missing required string argument `{field}`"))
        })
}

/// Normalizes a source URL for deduplication across tool calls in one turn.
pub(crate) fn normalize_source_key(url: &str) -> String {
    url.trim().trim_end_matches('/').to_string()
}
