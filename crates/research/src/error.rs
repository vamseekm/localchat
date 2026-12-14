use std::fmt;

/// Domain errors returned by [`crate::ResearchClient`] search and page-fetch operations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResearchError {
    /// Caller supplied a blank or malformed query or URL.
    InvalidInput(String),
    /// Target URL failed SSRF or scheme checks (for example, localhost or private IP).
    BlockedUrl(String),
    /// Upstream HTTP request, timeout, or response decoding failed.
    Network(String),
}

impl fmt::Display for ResearchError {
    /// Formats a user-readable description of the research error.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidInput(msg) | Self::BlockedUrl(msg) | Self::Network(msg) => {
                f.write_str(msg)
            }
        }
    }
}

impl std::error::Error for ResearchError {}
