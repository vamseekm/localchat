//! Reusable LLM tools, local stdio MCP server runtime, and native multi-step tool-execution domain
//! crate for `localchat`.
//!
//! Owns the [`Tool`] interface, [`ToolContext`] / [`ToolOutput`] / [`ToolError`] / [`ToolFuture`]
//! types, the [`ToolRegistry`] bounded multi-step tool-calling runner and its cancellable
//! [`ToolChatStream`], local stdio MCP support ([`McpLimits`], [`McpManager`],
//! [`McpServerConfig`], [`McpTool`]), and built-in [`WebSearchTool`] and [`PythonTool`]
//! implementations backed by `crates/research` and `crates/sandbox`.
//!
//! Exports only types and traits through a pure facade with zero HTTP server, storage, weights, or
//! inference engine coupling.

mod error;
mod interface;
mod mcp;
mod python;
mod registry;
mod web_search;

pub use error::ToolError;
pub use interface::{Tool, ToolContext, ToolFuture, ToolOutput};
pub use mcp::{McpLimits, McpManager, McpServerConfig, McpTool};
pub use python::PythonTool;
pub use registry::{ToolChatStream, ToolRegistry};
pub use web_search::WebSearchTool;
