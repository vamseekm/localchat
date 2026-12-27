//! Error types for unloading local GGUF weights from the embedded inference engine.

use std::error::Error;
use std::fmt;

/// Typed failure returned by [`crate::InferenceEngine::unload_weights`] and
/// [`crate::WeightsLifecycle::unload`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UnloadError {
    /// One or more chat streams or turn leases are still using the loaded weights.
    Busy,
    /// A weights load operation is currently in progress.
    Loading,
    /// Unexpected internal error while waiting for blocking unload cleanup.
    Internal(String),
}

impl fmt::Display for UnloadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Busy => f.write_str(
                "Cannot unload weights while a reply is streaming. Stop the reply first.",
            ),
            Self::Loading => {
                f.write_str("Weights are currently loading. Try again once loading finishes.")
            }
            Self::Internal(message) => f.write_str(message),
        }
    }
}

impl Error for UnloadError {}
