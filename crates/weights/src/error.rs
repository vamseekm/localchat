use std::fmt;

/// Domain error returned by [`crate::WeightStore`] operations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WeightError {
    /// Requested weights ID does not exist in the configured catalog.
    NotFound(String),
    /// Operation conflicts with the weights' current state (active, downloading, or not downloaded).
    Conflict(String),
    /// Local filesystem, client initialization, or cache operation failed.
    Internal(String),
}

impl fmt::Display for WeightError {
    /// Formats the underlying human-readable domain error message.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotFound(msg) | Self::Conflict(msg) | Self::Internal(msg) => f.write_str(msg),
        }
    }
}

impl std::error::Error for WeightError {}
