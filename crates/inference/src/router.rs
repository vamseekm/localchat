use std::sync::{Arc, Mutex};

use anyhow::Result;
use futures::channel::mpsc::UnboundedReceiver;
use protocol::{ChatMessage, GenerationParams, WeightHealthResponse, StreamEvent, WeightsFormat};

use crate::{
    gguf::requires_oxinfer_gguf,
    interface::{BoxFuture, InferenceEngine, WeightsTarget},
    llama_cpp::LlamaCppEngine,
    oxinfer::OxinferEngine,
    state::{UNLOADED_STREAM_ERROR, unloaded_health, validate_target},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ActiveEngine {
    None,
    LlamaCpp,
    Oxinfer,
}

/// Multi-engine inference router dispatching MLX weights and `inkling2`/`inkling2_loop` GGUF
/// weights to [`OxinferEngine`] and other GGUF weights to [`LlamaCppEngine`], unloading the
/// inactive engine on every switch so unified memory is freed.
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
    /// Returns the status of the currently active engine, or an unloaded [`WeightHealthResponse`] before
    /// any weights have been loaded.
    ///
    /// # Panics
    /// Panics if the internal active-engine mutex is poisoned.
    fn status(&self) -> WeightHealthResponse {
        match *self.active.lock().expect("active engine lock poisoned") {
            ActiveEngine::None => unloaded_health(),
            ActiveEngine::LlamaCpp => self.llama_cpp.status(),
            ActiveEngine::Oxinfer => self.oxinfer.status(),
        }
    }

    /// Validates `target`, serializes engine switches, unloads the inactive backend to reclaim
    /// memory, selects the engine matching `target`, and delegates loading to it.
    ///
    /// # Errors
    /// Returns an error if `target` fails preflight path validation or if the selected engine's
    /// [`InferenceEngine::load_weights`] fails.
    ///
    /// # Panics
    /// Panics if the internal active-engine mutex is poisoned.
    fn load_weights(&self, target: WeightsTarget) -> BoxFuture<'_, Result<String>> {
        Box::pin(async move {
            // Validate target paths before unloading any active engine so invalid requests never
            // drop working weights.
            let _guard = self.switch_lock.lock().await;
            validate_target(&target)?;

            // Route MLX checkpoints and architectures not yet in llama-cpp-2 (`inkling2`/`inkling2_loop`)
            // to OxinferEngine; route all other GGUF checkpoints to LlamaCppEngine.
            let use_oxinfer = match target.format {
                WeightsFormat::Mlx => true,
                WeightsFormat::Gguf => requires_oxinfer_gguf(&target.path),
            };

            if use_oxinfer {
                self.llama_cpp.unload();
                *self.active.lock().expect("active engine lock poisoned") = ActiveEngine::Oxinfer;
                self.oxinfer.load_weights(target).await
            } else {
                self.oxinfer.unload();
                *self.active.lock().expect("active engine lock poisoned") = ActiveEngine::LlamaCpp;
                self.llama_cpp.load_weights(target).await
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
            ActiveEngine::None => Err(UNLOADED_STREAM_ERROR.to_string()),
            ActiveEngine::LlamaCpp => self.llama_cpp.stream_chat(messages, params),
            ActiveEngine::Oxinfer => self.oxinfer.stream_chat(messages, params),
        }
    }
}
