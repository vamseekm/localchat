//! Minimal asynchronous sandbox runner trait consumed by `crates/api`.

use std::future::Future;
use std::pin::Pin;

use protocol::{SandboxRunRequest, SandboxRunResponse};

use crate::error::SandboxError;

/// Boxed `Send` future returned by [`SandboxRunner`] trait methods.
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// One read-only in-memory file exposed to a sandbox execution under `/attachments/<name>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SandboxFile {
    pub path: String,
    pub content: String,
}

/// Minimal code execution interface used by `crates/api`.
pub trait SandboxRunner: Send + Sync {
    /// Validates and executes `request` inside an isolated sandbox with optional read-only
    /// mounted `files`, returning captured output, final return value, and execution status.
    ///
    /// # Errors
    /// Returns [`SandboxError::InvalidInput`] if request validation fails, or
    /// [`SandboxError::Internal`] if the host execution worker fails unexpectedly.
    fn run(
        &self,
        request: SandboxRunRequest,
        files: Vec<SandboxFile>,
    ) -> BoxFuture<'_, Result<SandboxRunResponse, SandboxError>>;
}
