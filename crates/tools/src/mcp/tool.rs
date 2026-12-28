//! [`Tool`] adapter wrapping one discovered local MCP tool inside the unified native tool loop.

use std::sync::Arc;

use futures::channel::mpsc::UnboundedSender;
use protocol::{
    McpCallRecord, McpCallStatus, McpToolInfo, StreamEvent, ToolActivityStatus, ToolDefinition,
};

use crate::{
    error::ToolError,
    interface::{Tool, ToolContext, ToolFuture, ToolOutput},
    mcp::{manager::McpManager, protocol::parse_tool_arguments},
};

/// Turn-snapshotted [`Tool`] backed by one tool exposed by a local stdio MCP server.
pub struct McpTool {
    manager: Arc<McpManager>,
    server_id: String,
    server_name: String,
    remote_tool_name: String,
    definition: ToolDefinition,
}

impl McpTool {
    /// Creates an [`McpTool`] targeting `info` on `server_id` via `manager`.
    pub(crate) fn new(
        manager: Arc<McpManager>,
        server_id: String,
        server_name: String,
        info: McpToolInfo,
    ) -> Self {
        let definition = ToolDefinition {
            name: info.exposed_name,
            description: info.description,
            parameters_json: info.parameters_json,
        };
        Self {
            manager,
            server_id,
            server_name,
            remote_tool_name: info.name,
            definition,
        }
    }
}

impl Tool for McpTool {
    /// Returns the normalized JSON Schema [`ToolDefinition`] advertised to inference weights.
    fn definition(&self) -> ToolDefinition {
        self.definition.clone()
    }

    /// Returns the collision-free wire tool name (`mcp__<server>__<tool>`).
    fn name(&self) -> &str {
        &self.definition.name
    }

    /// Emits a live [`StreamEvent::ToolStatus`], executes the MCP `tools/call` through
    /// [`McpManager`], and returns both the bounded result for inference weights and a
    /// `<mcp_call>{...}</mcp_call>\n` disclosure token (including for failed and timed-out calls).
    ///
    /// # Errors
    /// Returns [`ToolError::InvalidInput`] without invoking the child process when
    /// `arguments_json` is not valid JSON or not a JSON object.
    fn execute<'a>(
        &'a self,
        arguments_json: &'a str,
        _ctx: &'a mut ToolContext,
        status_tx: &'a UnboundedSender<StreamEvent>,
    ) -> ToolFuture<'a, Result<ToolOutput, ToolError>> {
        Box::pin(async move {
            let args_map = parse_tool_arguments(arguments_json).map_err(ToolError::InvalidInput)?;
            let normalized_args =
                serde_json::to_string(&serde_json::Value::Object(args_map.clone()))
                    .unwrap_or_else(|_| "{}".to_string());

            let _ = status_tx.unbounded_send(StreamEvent::ToolStatus(ToolActivityStatus {
                server_name: self.server_name.clone(),
                tool_name: self.remote_tool_name.clone(),
            }));

            let outcome = self
                .manager
                .call_tool(&self.server_id, &self.remote_tool_name, args_map)
                .await;

            let record = McpCallRecord {
                server_name: self.server_name.clone(),
                tool_name: self.remote_tool_name.clone(),
                arguments_json: normalized_args,
                status: outcome.status,
                output: outcome.ui_output,
                duration_ms: outcome.duration_ms,
                truncated: outcome.truncated,
            };

            let model_content = match outcome.status {
                McpCallStatus::Completed => {
                    if outcome.model_output.trim().is_empty() {
                        "(no output)".to_string()
                    } else if outcome.truncated {
                        format!("{}\n(output truncated)", outcome.model_output)
                    } else {
                        outcome.model_output
                    }
                }
                McpCallStatus::Failed | McpCallStatus::TimedOut => {
                    let trimmed = outcome.model_output.trim();
                    if trimmed.is_empty() {
                        format!("Error: {}", record.summary_text())
                    } else if trimmed.starts_with("Error:") {
                        trimmed.to_string()
                    } else {
                        format!("Error: {trimmed}")
                    }
                }
            };

            Ok(ToolOutput {
                model_content,
                stream_token: Some(format!("{}\n", record.to_tag())),
            })
        })
    }
}
