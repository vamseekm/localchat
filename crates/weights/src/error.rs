use std::fmt;

/// Domain error returned by [`crate::WeightStore`] operations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WeightError {
    /// Caller provided an invalid search query, repository identifier, or file path.
    InvalidInput(String),
    /// Requested weights ID or remote repository does not exist.
    NotFound(String),
    /// Operation conflicts with the weights' current state (active, downloading, or not downloaded).
    Conflict(String),
    /// Upstream Hugging Face Hub request failed or rejected access.
    Upstream(String),
    /// Local filesystem, client initialization, or cache operation failed.
    Internal(String),
}

impl fmt::Display for WeightError {
    /// Formats the underlying human-readable domain error message.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidInput(msg)
            | Self::NotFound(msg)
            | Self::Conflict(msg)
            | Self::Upstream(msg)
            | Self::Internal(msg) => f.write_str(msg),
        }
    }
}

impl std::error::Error for WeightError {}
