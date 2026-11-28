use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;

use anyhow::Result;
use futures::channel::mpsc::UnboundedReceiver;
use protocol::{ChatMessage, GenerationParams, WeightHealthResponse, StreamEvent, WeightsFormat};

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Typed weights descriptor passed to an [`InferenceEngine`] when loading local weights.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WeightsTarget {
    pub name: String,
    pub format: WeightsFormat,
    /// Single `.gguf` file path for [`WeightsFormat::Gguf`], or checkpoint directory for
    /// [`WeightsFormat::Mlx`].
    pub path: PathBuf,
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
        messages: Vec<ChatMessage>,
        params: GenerationParams,
    ) -> Result<UnboundedReceiver<StreamEvent>, String>;
}
