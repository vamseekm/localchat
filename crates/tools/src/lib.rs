//! Reusable LLM tools and tool-execution domain crate for `localchat`.
//!
//! Owns the [`Tool`] interface, [`ToolCall`] / [`ToolOutput`] / [`ToolError`] types, the
//! [`ToolRegistry`] multi-step tool-calling runner and its cancellable [`ToolChatStream`],
//! [`ToolPrompt`] parsers and prompt builders, and built-in tools such as [`WebSearchTool`]
//! backed by `crates/research`.
//!
//! Exports only types and traits through a pure facade with zero HTTP server or storage coupling.

mod error;
mod interface;
mod prompt;
mod registry;
mod web_search;

pub use error::ToolError;
pub use interface::{Tool, ToolCall, ToolFuture, ToolOutput};
pub use prompt::ToolPrompt;
pub use registry::{ToolChatStream, ToolRegistry};
pub use web_search::WebSearchTool;
