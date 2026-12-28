//! Pure domain error definitions for [`crate::AttachmentExtractor`].

use std::fmt;

/// Domain error returned when validating or extracting an uploaded local file attachment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AttachmentError {
    InvalidInput(String),
    UnsupportedMediaType(String),
    PayloadTooLarge(String),
    Unprocessable(String),
    Internal(String),
}

impl fmt::Display for AttachmentError {
    /// Formats the human-readable attachment error message.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidInput(msg)
            | Self::UnsupportedMediaType(msg)
            | Self::PayloadTooLarge(msg)
            | Self::Unprocessable(msg)
            | Self::Internal(msg) => f.write_str(msg),
        }
    }
}

impl std::error::Error for AttachmentError {}
