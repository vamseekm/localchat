//! Local stdio Model Context Protocol (MCP) client, process-lifecycle manager, and [`crate::Tool`]
//! adapter.
//!
//! Owns JSON-RPC 2.0 stdio framing (`protocol`), isolated subprocess management with process-group
//! teardown (`process`), single-owner server lifecycle and idle reaping (`manager`), and
//! [`crate::Tool`] integration emitting live status events and `<mcp_call>` disclosures (`tool`).
//!
//! Exports [`McpLimits`], [`McpManager`], [`McpServerConfig`], and [`McpTool`] through a pure
//! facade with zero HTTP server or database coupling.

mod manager;
mod process;
mod protocol;
mod tool;

pub use manager::{McpLimits, McpManager, McpServerConfig};
pub use tool::McpTool;
