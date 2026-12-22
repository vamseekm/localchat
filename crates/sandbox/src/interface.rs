//! Minimal asynchronous sandbox runner trait consumed by `crates/api`.

use std::future::Future;
use std::pin::Pin;

use protocol::{SandboxRunRequest, SandboxRunResponse};

use crate::error::SandboxError;

/// Boxed `Send` future returned by [`SandboxRunner`] trait methods.
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Minimal code execution interface used by `crates/api`.
pub trait SandboxRunner: Send + Sync {
    /// Validates and executes `request` inside an isolated sandbox, returning captured output,
    /// final return value, and execution status.
    ///
    /// # Errors
    /// Returns [`SandboxError::InvalidInput`] if request validation fails, or
    /// [`SandboxError::Internal`] if the host execution worker fails unexpectedly.
    fn run(
        &self,
        request: SandboxRunRequest,
    ) -> BoxFuture<'_, Result<SandboxRunResponse, SandboxError>>;
}
