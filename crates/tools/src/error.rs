use std::fmt;

/// Domain errors returned when validating, resolving, or executing an LLM [`crate::Tool`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToolError {
    /// Caller supplied a blank or invalid tool argument.
    InvalidInput(String),
    /// Requested tool name is not registered in [`crate::ToolRegistry`].
    NotFound(String),
    /// Underlying tool execution failed (for example, network or upstream failure).
    Execution(String),
}

impl fmt::Display for ToolError {
    /// Formats a user-readable description of the tool error.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidInput(msg) | Self::NotFound(msg) | Self::Execution(msg) => {
                f.write_str(msg)
            }
        }
    }
}

impl std::error::Error for ToolError {}
