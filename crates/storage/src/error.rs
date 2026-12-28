//! Pure domain error definitions for [`crate::Storage`].

use std::fmt;

/// Pure domain error returned by [`crate::Storage`] operations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StorageError {
    SelectionChanged,
    Conflict(String),
    NotFound(String),
    InvalidInput(String),
    Internal(String),
}

impl StorageError {
    /// Returns a mapper that wraps any displayable error into [`StorageError::Internal`] with
    /// `context`.
    pub(crate) fn db_err<E: fmt::Display>(context: &'static str) -> impl FnOnce(E) -> Self {
        move |err| Self::Internal(format!("{context}: {err}"))
    }

    /// Builds the canonical [`StorageError::NotFound`] message for a missing conversation `id`.
    pub(crate) fn conv_not_found(id: &str) -> Self {
        Self::NotFound(format!("conversation `{id}` was not found"))
    }

    /// Builds the canonical [`StorageError::NotFound`] message for a missing prompt preset `id`.
    pub(crate) fn preset_not_found(id: &str) -> Self {
        Self::NotFound(format!("prompt preset `{id}` was not found"))
    }

    /// Builds the canonical [`StorageError::NotFound`] message for a missing linked local weight
    /// `id`.
    pub(crate) fn local_weight_not_found(id: &str) -> Self {
        Self::NotFound(format!("local weight `{id}` was not found"))
    }

    /// Builds the canonical [`StorageError::NotFound`] message for a missing attachment `id`.
    pub(crate) fn attachment_not_found(id: &str) -> Self {
        Self::NotFound(format!("attachment `{id}` was not found"))
    }

    /// Builds the canonical [`StorageError::NotFound`] message for a missing MCP server `id`.
    pub(crate) fn mcp_server_not_found(id: &str) -> Self {
        Self::NotFound(format!("MCP server `{id}` was not found"))
    }
}

impl fmt::Display for StorageError {
    /// Formats the human-readable storage error message.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::SelectionChanged => {
                f.write_str("The selected conversation changed. Open the chat again.")
            }
            Self::Conflict(msg)
            | Self::NotFound(msg)
            | Self::InvalidInput(msg)
            | Self::Internal(msg) => f.write_str(msg),
        }
    }
}

impl std::error::Error for StorageError {}

impl From<diesel::result::Error> for StorageError {
    /// Maps Diesel database errors into [`StorageError::Internal`] for async transactions.
    fn from(err: diesel::result::Error) -> Self {
        Self::Internal(err.to_string())
    }
}
