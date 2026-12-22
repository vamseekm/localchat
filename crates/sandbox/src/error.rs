//! Typed domain errors returned by [`crate::SandboxRunner`] when a request is invalid or the
//! sandbox runtime itself cannot execute code.

use std::fmt;

/// Host-level sandbox failure distinct from Python script exceptions (which return an `Ok`
/// [`protocol::SandboxRunResponse`] with a non-completed status).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SandboxError {
    InvalidInput(String),
    Internal(String),
}

impl fmt::Display for SandboxError {
    /// Formats this sandbox error as a human-readable message.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidInput(msg) | Self::Internal(msg) => f.write_str(msg),
        }
    }
}

impl std::error::Error for SandboxError {}
