use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::time::Duration;

use anyhow::Result;
use futures::channel::mpsc::UnboundedReceiver;
use protocol::{
    GenerationParams, InferenceEvent, InferenceMessage, WeightHealthResponse, WeightsFormat,
};

use crate::{ActivityGuard, UnloadError};

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Typed weights descriptor passed to an [`InferenceEngine`] when loading local weights.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WeightsTarget {
    pub name: String,
    pub format: WeightsFormat,
    /// Single `.gguf` file path for [`WeightsFormat::Gguf`].
    pub path: PathBuf,
    /// Optional paired Vision (`mmproj`) projector `.gguf` path.
    pub mmproj_path: Option<PathBuf>,
}

/// Minimal inference interface used by `crates/api`.
pub trait InferenceEngine: Send + Sync {
    /// Returns the current engine readiness, active weights display name, and any status or load error.
    fn status(&self) -> WeightHealthResponse;

    /// Loads `target` into memory, replacing any previously loaded weights, and returns the loaded
    /// weights display name.
    ///
    /// # Errors
    /// Returns an error if the target format is unsupported by this engine, required files are
    /// missing, backend initialization fails, or the checkpoint cannot be loaded.
    fn load_weights(&self, target: WeightsTarget) -> BoxFuture<'_, Result<String>>;

    /// Unloads any currently loaded or failed weights from memory, returning cleanly if already
    /// unloaded.
    ///
    /// # Errors
    /// Returns [`UnloadError::Busy`] while any chat stream or [`ActivityGuard`] is active,
    /// [`UnloadError::Loading`] while a load is in progress, or [`UnloadError::Internal`] if
    /// blocking unload cleanup fails.
    fn unload_weights(&self) -> BoxFuture<'_, Result<(), UnloadError>>;

    /// Acquires an RAII [`ActivityGuard`] lease that prevents manual or idle unloading until the
    /// guard drops, restarting any configured idle countdown once all leases release.
    fn acquire_activity_guard(&self) -> ActivityGuard;

    /// Configures or disables the idle auto-unload timeout, resetting any active countdown from
    /// the current moment when `Some(timeout)` is supplied.
    fn set_idle_unload(&self, timeout: Option<Duration>);

    /// Returns `true` when the engine is unloaded specifically because the idle timer fired
    /// (never after startup, manual unload, or a load failure).
    fn was_idle_unloaded(&self) -> bool;

    /// Starts streaming chat completion events for `messages` using `params` on the currently
    /// loaded weights.
    ///
    /// Dropping the returned receiver cancels in-flight generation promptly.
    ///
    /// # Errors
    /// Returns a human-readable error string if no weights are loaded, a load is still in progress,
    /// or the previous load failed.
    fn stream_chat(
        &self,
        messages: Vec<InferenceMessage>,
        params: GenerationParams,
    ) -> Result<UnboundedReceiver<InferenceEvent>, String>;
}
