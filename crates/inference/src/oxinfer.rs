use std::sync::{Arc, Mutex};

use anyhow::{Context, Result};
use futures::channel::mpsc::{self, UnboundedReceiver, UnboundedSender};
use oxinfer::engine::{Engine, EngineOptions, Flow, Message, SamplingParams};
use protocol::{
    ChatMessage, DEFAULT_ENABLE_THINKING, DEFAULT_TEMPERATURE, DEFAULT_TOP_P, GenerationParams,
    WeightHealthResponse, ParsedMessage, Role, StreamEvent, THINK_CLOSE_TAG, THINK_OPEN_TAG,
    WeightsFormat,
};

use crate::{
    interface::{BoxFuture, InferenceEngine, WeightsTarget},
    state::{WeightsLifecycle, validate_target},
};

struct LoadedMlx {
    name: String,
    engine: Mutex<Engine>,
}

/// In-process MLX safetensors inference engine powered by `oxinfer` (with runtime Metal GPU
/// acceleration on macOS).
pub struct OxinferEngine {
    lifecycle: WeightsLifecycle<LoadedMlx>,
    switch_lock: Arc<tokio::sync::Mutex<()>>,
}

impl Default for OxinferEngine {
    /// Creates an unloaded [`OxinferEngine`] via [`OxinferEngine::new`].
    fn default() -> Self {
        Self::new()
    }
}

impl OxinferEngine {
    /// Creates a new in-process [`OxinferEngine`] starting in the unloaded state.
    pub fn new() -> Self {
        Self {
            lifecycle: WeightsLifecycle::new(),
            switch_lock: Arc::new(tokio::sync::Mutex::new(())),
        }
    }

    /// Releases any currently loaded MLX weights and resets the engine to the unloaded state.
    ///
    /// # Panics
    /// Panics if the internal engine state mutex is poisoned.
    pub(crate) fn unload(&self) {
        self.lifecycle.unload();
    }
}

impl InferenceEngine for OxinferEngine {
    /// Returns the engine's current readiness, active weights name, and any unloaded, loading, or
    /// failure status message.
    ///
    /// # Panics
    /// Panics if the internal engine state mutex is poisoned.
    fn status(&self) -> WeightHealthResponse {
        self.lifecycle.status(|loaded| &loaded.name)
    }

    /// Serializes weights switches, releases any previously loaded MLX checkpoint, and loads the
    /// MLX directory specified by `target` on a blocking worker thread.
    ///
    /// # Errors
    /// Returns an error if `target.format` is not [`WeightsFormat::Mlx`], the directory or its
    /// `config.json` is missing, `oxinfer` fails to load the checkpoint (recording the failure in
    /// engine state), or the blocking load task panics.
    ///
    /// # Panics
    /// Panics if the internal engine state mutex is poisoned.
    fn load_weights(&self, target: WeightsTarget) -> BoxFuture<'_, Result<String>> {
        Box::pin(async move {
            anyhow::ensure!(
                target.format == WeightsFormat::Mlx,
                "OxinferEngine only supports MLX weights"
            );
            let _guard = self.switch_lock.lock().await;
            validate_target(&target)?;
            let WeightsTarget {
                name, path: dir, ..
            } = target;

            // Release any previously loaded MLX checkpoint before loading the next directory.
            self.lifecycle.begin_loading(name.clone());

            // Load the MLX safetensors checkpoint and set baseline sampling on a blocking thread.
            let dir_for_load = dir.clone();
            let name_for_load = name.clone();
            let loaded = tokio::task::spawn_blocking(move || {
                let dir_str = dir_for_load.to_string_lossy().into_owned();
                let mut engine =
                    Engine::load(&dir_str, &EngineOptions::default()).with_context(|| {
                        format!("failed to load MLX weights `{}`", dir_for_load.display())
                    })?;
                let sampling = SamplingParams {
                    temperature: DEFAULT_TEMPERATURE,
                    top_p: DEFAULT_TOP_P,
                    ..SamplingParams::default()
                };
                engine.set_sampling(sampling);
                engine.config_mut().think = DEFAULT_ENABLE_THINKING;
                Ok::<LoadedMlx, anyhow::Error>(LoadedMlx {
                    name: name_for_load,
                    engine: Mutex::new(engine),
                })
            })
            .await
            .context("MLX weights load worker panicked")?;

            // Commit the Ready or Failed engine state visible to /api/weights/status and chat requests.
            self.lifecycle.finish_loading(name, loaded)
        })
    }

    /// Spawns a blocking `oxinfer` chat generation task for `messages`, streaming
    /// [`StreamEvent::Token`] chunks and a final [`StreamEvent::Done`] over the returned channel.
    ///
    /// Dropping the returned receiver stops generation on the next emitted token via [`Flow::Stop`].
    ///
    /// # Errors
    /// Returns a user-facing error string if the engine is currently loading, failed its last load,
    /// or has no weights loaded.
    ///
    /// # Panics
    /// Panics if the internal engine state mutex is poisoned.
    fn stream_chat(
        &self,
        messages: Vec<ChatMessage>,
        params: GenerationParams,
    ) -> Result<UnboundedReceiver<StreamEvent>, String> {
        let loaded = self.lifecycle.ready_handle()?;

        // Run MLX generation on a blocking worker thread and stream deltas over the channel.
        let (tx, rx) = mpsc::unbounded();
        tokio::task::spawn_blocking(move || {
            if let Err(err) = run_generation(&loaded, &messages, &params, &tx) {
                let _ = tx.unbounded_send(StreamEvent::Error(err.to_string()));
            }
        });
        Ok(rx)
    }
}

/// Executes one `oxinfer` chat turn on `loaded`, streaming non-empty text deltas into `tx` and
/// aborting immediately via [`Flow::Stop`] when the receiver disconnects.
///
/// # Errors
/// Returns an error if the internal `oxinfer` engine mutex is poisoned or `Engine::chat` fails.
fn run_generation(
    loaded: &LoadedMlx,
    messages: &[ChatMessage],
    params: &GenerationParams,
    tx: &UnboundedSender<StreamEvent>,
) -> Result<()> {
    // Build the oxinfer message list, prepending an optional non-empty system prompt.
    let system_text = params
        .system_prompt
        .as_deref()
        .map(str::trim)
        .filter(|text| !text.is_empty());
    let mut ox_messages = Vec::with_capacity(messages.len() + usize::from(system_text.is_some()));
    if let Some(system) = system_text {
        ox_messages.push(Message::system(system.to_string()));
    }
    ox_messages.extend(messages.iter().map(|msg| match msg.role {
        Role::User => Message::user(msg.content.clone()),
        Role::Assistant => Message::assistant(ParsedMessage::strip_thinking(&msg.content)),
    }));

    // Apply current persisted sampling and thinking settings under the engine lock and stream deltas.
    let mut engine = loaded
        .engine
        .lock()
        .map_err(|_| anyhow::anyhow!("MLX engine lock poisoned"))?;
    engine.config_mut().think = params.enable_thinking;
    engine.set_sampling(SamplingParams {
        temperature: params.temperature,
        top_p: params.top_p,
        ..SamplingParams::default()
    });
    let mut disconnected = false;
    let mut in_thinking = false;
    engine
        .chat(&ox_messages, &mut |delta| {
            if tx.is_closed() {
                disconnected = true;
                return Flow::Stop;
            }
            if delta.text.is_empty() {
                return Flow::Continue;
            }

            // Re-wrap oxinfer's separated thinking deltas in `<think>...</think>` so MLX and GGUF
            // produce one consistent stream and persistence format.
            if delta.thinking && !in_thinking {
                in_thinking = true;
                if tx
                    .unbounded_send(StreamEvent::Token(format!("{THINK_OPEN_TAG}\n")))
                    .is_err()
                {
                    disconnected = true;
                    return Flow::Stop;
                }
            } else if !delta.thinking && in_thinking {
                in_thinking = false;
                if tx
                    .unbounded_send(StreamEvent::Token(format!("\n{THINK_CLOSE_TAG}\n\n")))
                    .is_err()
                {
                    disconnected = true;
                    return Flow::Stop;
                }
            }

            if tx
                .unbounded_send(StreamEvent::Token(delta.text.to_string()))
                .is_err()
            {
                disconnected = true;
                return Flow::Stop;
            }
            Flow::Continue
        })
        .context("MLX generation failed")?;

    // Close an open thinking block and emit Done when generation completed without cancellation.
    if !disconnected {
        if in_thinking {
            let _ = tx.unbounded_send(StreamEvent::Token(format!("\n{THINK_CLOSE_TAG}")));
        }
        let _ = tx.unbounded_send(StreamEvent::Done);
    }
    Ok(())
}
