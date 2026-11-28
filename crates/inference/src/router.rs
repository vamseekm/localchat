use std::sync::{Arc, Mutex};

use anyhow::Result;
use futures::channel::mpsc::UnboundedReceiver;
use protocol::{
    ChatMessage, EngineStatus, GenerationParams, HealthResponse, StreamEvent, WeightsFormat,
};

use crate::{
    interface::{BoxFuture, InferenceEngine, WeightsTarget},
    llama_cpp::LlamaCppEngine,
    oxinfer::OxinferEngine,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ActiveEngine {
    None,
    LlamaCpp,
    Oxinfer,
}

/// Multi-engine inference router dispatching GGUF weights to [`LlamaCppEngine`] and MLX weights to
/// [`OxinferEngine`], unloading the inactive engine on every switch so unified memory is freed.
pub struct EngineRouter {
    llama_cpp: LlamaCppEngine,
    oxinfer: OxinferEngine,
    active: Mutex<ActiveEngine>,
    switch_lock: Arc<tokio::sync::Mutex<()>>,
}

impl Default for EngineRouter {
    /// Creates an unloaded [`EngineRouter`] via [`EngineRouter::new`].
    fn default() -> Self {
        Self::new()
    }
}

impl EngineRouter {
    /// Creates a new [`EngineRouter`] owning unloaded [`LlamaCppEngine`] and [`OxinferEngine`]
    /// instances.
    pub fn new() -> Self {
        Self {
            llama_cpp: LlamaCppEngine::new(),
            oxinfer: OxinferEngine::new(),
            active: Mutex::new(ActiveEngine::None),
            switch_lock: Arc::new(tokio::sync::Mutex::new(())),
        }
    }
}

impl InferenceEngine for EngineRouter {
    /// Returns the status of the currently active engine, or an unloaded [`HealthResponse`] before
    /// any weights have been loaded.
    ///
    /// # Panics
    /// Panics if the internal active-engine mutex is poisoned.
    fn status(&self) -> HealthResponse {
        match *self.active.lock().expect("active engine lock poisoned") {
            ActiveEngine::None => HealthResponse {
                status: EngineStatus::Unloaded,
                weights_name: "No weights loaded".to_string(),
                error: Some("Download weights on the Weights page to run locally.".to_string()),
            },
            ActiveEngine::LlamaCpp => self.llama_cpp.status(),
            ActiveEngine::Oxinfer => self.oxinfer.status(),
        }
    }

    /// Serializes engine switches, unloads the inactive backend to reclaim memory, selects the
    /// engine matching `target`, and delegates loading to it.
    ///
    /// # Errors
    /// Propagates any error returned by the selected engine's [`InferenceEngine::load_weights`].
    ///
    /// # Panics
    /// Panics if the internal active-engine mutex is poisoned.
    fn load_weights(&self, target: WeightsTarget) -> BoxFuture<'_, Result<String>> {
        Box::pin(async move {
            // Serialize backend switches and unload the inactive engine first to free unified memory.
            let _guard = self.switch_lock.lock().await;
            match target.format {
                WeightsFormat::Gguf => {
                    self.oxinfer.unload();
                    *self.active.lock().expect("active engine lock poisoned") =
                        ActiveEngine::LlamaCpp;
                    self.llama_cpp.load_weights(target).await
                }
                WeightsFormat::Mlx => {
                    self.llama_cpp.unload();
                    *self.active.lock().expect("active engine lock poisoned") =
                        ActiveEngine::Oxinfer;
                    self.oxinfer.load_weights(target).await
                }
            }
        })
    }

    /// Delegates chat streaming to whichever engine is currently active.
    ///
    /// # Errors
    /// Returns an error message if no weights are loaded or the active engine rejects the request.
    ///
    /// # Panics
    /// Panics if the internal active-engine mutex is poisoned.
    fn stream_chat(
        &self,
        messages: Vec<ChatMessage>,
        params: GenerationParams,
    ) -> Result<UnboundedReceiver<StreamEvent>, String> {
        match *self.active.lock().expect("active engine lock poisoned") {
            ActiveEngine::None => {
                Err("No weights loaded. Download weights on the Weights page.".to_string())
            }
            ActiveEngine::LlamaCpp => self.llama_cpp.stream_chat(messages, params),
            ActiveEngine::Oxinfer => self.oxinfer.stream_chat(messages, params),
        }
    }
}
