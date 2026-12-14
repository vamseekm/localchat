use std::future::Future;
use std::pin::Pin;

use futures::channel::mpsc::UnboundedSender;
use protocol::{StreamEvent, WebSource};

use crate::error::ToolError;

/// Boxed async future returned by [`Tool::execute`].
pub type ToolFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// One parsed tool invocation requested by the model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolCall {
    pub name: String,
    pub argument: String,
}

/// Structured result returned by a [`Tool`] execution.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolOutput {
    /// Short summary used when deciding whether a follow-up tool call is needed.
    pub summary: String,
    /// Full textual evidence injected into the final grounded prompt.
    pub content: String,
    /// Optional cited web sources produced by this tool call.
    pub sources: Vec<WebSource>,
}

/// Async tool interface invokable by [`crate::ToolRegistry`] during chat turns.
pub trait Tool: Send + Sync {
    /// Returns the unique lowercase identifier used to invoke this tool (for example, `"web_search"`).
    fn name(&self) -> &'static str;

    /// Returns a concise one-line description shown to the model when routing tool calls.
    fn description(&self) -> &'static str;

    /// Executes the tool for `argument`, optionally emitting live [`StreamEvent`] progress frames
    /// to `status_tx`.
    ///
    /// # Errors
    /// Returns [`ToolError`] if `argument` is invalid or execution fails.
    fn execute<'a>(
        &'a self,
        argument: &'a str,
        status_tx: &'a UnboundedSender<StreamEvent>,
    ) -> ToolFuture<'a, Result<ToolOutput, ToolError>>;
}
