//! Pure domain error definitions for [`crate::Storage`].

use std::fmt;

/// Pure domain error returned by [`crate::Storage`] operations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StorageError {
    NotFound(String),
    InvalidInput(String),
    Internal(String),
}

impl fmt::Display for StorageError {
    /// Formats the human-readable storage error message.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotFound(msg) | Self::InvalidInput(msg) | Self::Internal(msg) => {
                f.write_str(msg)
            }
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
