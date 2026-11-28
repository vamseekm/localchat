use std::num::NonZeroU32;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use futures::channel::mpsc::{self, UnboundedReceiver, UnboundedSender};
use llama_cpp_2::context::params::LlamaContextParams;
use llama_cpp_2::llama_backend::LlamaBackend;
use llama_cpp_2::llama_batch::LlamaBatch;
use llama_cpp_2::model::LlamaModel;
use llama_cpp_2::model::params::LlamaModelParams;
use llama_cpp_2::sampling::LlamaSampler;
use protocol::{
    ChatMessage, EngineStatus, GenerationParams, HealthResponse, StreamEvent, WeightsFormat,
};

use crate::{
    BoxFuture, InferenceEngine, WeightsTarget, prompt::format_prompt, utf8::Utf8StreamDecoder,
};

/// Initializes and returns the process-wide `llama.cpp` backend singleton with verbose C logs muted.
///
/// # Errors
/// Returns an error if `LlamaBackend::init` fails on the first initialization attempt; subsequent
/// calls return the cached initialization error.
fn global_llama_backend() -> Result<&'static LlamaBackend> {
    static BACKEND: OnceLock<Result<LlamaBackend, String>> = OnceLock::new();
    let initialized = BACKEND.get_or_init(|| {
        let mut backend = LlamaBackend::init().map_err(|err| err.to_string())?;
        backend.void_logs();
        Ok(backend)
    });
    match initialized {
        Ok(backend) => Ok(backend),
        Err(err) => Err(anyhow::anyhow!("failed to initialize llama backend: {err}")),
    }
}

struct LoadedWeights {
    name: String,
    weights: LlamaModel,
}

enum EngineState {
    Unloaded,
    Loading { weights_name: String },
    Ready(Arc<LoadedWeights>),
    Failed { weights_name: String, error: String },
}

/// Deep in-process `llama.cpp` GGUF inference engine with Metal GPU offload on macOS.
pub struct LlamaCppEngine {
    state: Arc<Mutex<EngineState>>,
    switch_lock: Arc<tokio::sync::Mutex<()>>,
}

impl Default for LlamaCppEngine {
    /// Creates an unloaded [`LlamaCppEngine`] via [`LlamaCppEngine::new`].
    fn default() -> Self {
        Self::new()
    }
}

impl LlamaCppEngine {
    /// Creates a new in-process [`LlamaCppEngine`] starting in the unloaded state.
    pub fn new() -> Self {
        Self {
            state: Arc::new(Mutex::new(EngineState::Unloaded)),
            switch_lock: Arc::new(tokio::sync::Mutex::new(())),
        }
    }

    /// Releases any currently loaded GGUF weights and resets the engine to the unloaded state.
    ///
    /// # Panics
    /// Panics if the internal engine state mutex is poisoned.
    pub(crate) fn unload(&self) {
        let mut state = self.state.lock().expect("inference state lock poisoned");
        *state = EngineState::Unloaded;
    }
}

impl InferenceEngine for LlamaCppEngine {
    /// Returns the engine's current readiness, weights name, and error message if unloaded,
    /// loading, or failed.
    ///
    /// # Panics
    /// Panics if the internal engine state mutex is poisoned.
    fn status(&self) -> HealthResponse {
        let state = self.state.lock().expect("inference state lock poisoned");
        match &*state {
            EngineState::Unloaded => HealthResponse {
                status: EngineStatus::Unloaded,
                weights_name: "No weights loaded".to_string(),
                error: Some("Download weights on the Weights page to run locally.".to_string()),
            },
            EngineState::Loading { weights_name } => HealthResponse {
                status: EngineStatus::Loading,
                weights_name: weights_name.clone(),
                error: Some("Loading weights...".to_string()),
            },
            EngineState::Ready(loaded) => HealthResponse {
                status: EngineStatus::Ready,
                weights_name: loaded.name.clone(),
                error: None,
            },
            EngineState::Failed {
                weights_name,
                error,
            } => HealthResponse {
                status: EngineStatus::Failed,
                weights_name: weights_name.clone(),
                error: Some(error.clone()),
            },
        }
    }

    /// Serializes weights switches, releases any previously loaded GGUF weights, and loads the
    /// GGUF file specified by `target` on a blocking worker thread with full GPU layer offload
    /// requested.
    ///
    /// # Errors
    /// Returns an error if `target.format` is not [`WeightsFormat::Gguf`], the file is missing,
    /// `llama.cpp` backend initialization or GGUF loading fails (recording the failure in engine
    /// state), or the blocking load task panics.
    ///
    /// # Panics
    /// Panics if the internal engine state mutex is poisoned.
    fn load_weights(&self, target: WeightsTarget) -> BoxFuture<'_, Result<String>> {
        Box::pin(async move {
            // Validate format and file path under the switch lock before unloading current weights.
            anyhow::ensure!(
                target.format == WeightsFormat::Gguf,
                "LlamaCppEngine only supports GGUF weights"
            );
            let WeightsTarget { name, path, .. } = target;

            let _guard = self.switch_lock.lock().await;
            anyhow::ensure!(
                path.is_file(),
                "GGUF weights file does not exist: {}",
                path.display()
            );

            // Release any previously loaded weights before loading the next file.
            {
                let mut state = self.state.lock().expect("inference state lock poisoned");
                *state = EngineState::Loading {
                    weights_name: name.clone(),
                };
            }

            // Load the GGUF checkpoint on a blocking thread with full GPU layer offload.
            let path_for_load = path.clone();
            let name_for_load = name.clone();
            let loaded = tokio::task::spawn_blocking(move || {
                let backend = global_llama_backend()?;
                let params = LlamaModelParams::default().with_n_gpu_layers(999);
                let weights = LlamaModel::load_from_file(backend, &path_for_load, &params)
                    .with_context(|| {
                        format!("failed to load GGUF weights `{}`", path_for_load.display())
                    })?;
                Ok::<LoadedWeights, anyhow::Error>(LoadedWeights {
                    name: name_for_load,
                    weights,
                })
            })
            .await
            .context("weights load worker panicked")?;

            // Commit the Ready or Failed engine state visible to /api/health and chat requests.
            let mut state = self.state.lock().expect("inference state lock poisoned");
            match loaded {
                Ok(weights) => {
                    *state = EngineState::Ready(Arc::new(weights));
                    Ok(name)
                }
                Err(err) => {
                    *state = EngineState::Failed {
                        weights_name: name,
                        error: err.to_string(),
                    };
                    Err(err)
                }
            }
        })
    }

    /// Spawns token generation on a blocking thread for the active weights and streams
    /// [`StreamEvent`] frames over an unbounded channel.
    ///
    /// Runtime generation failures after streaming starts are sent as [`StreamEvent::Error`] on the
    /// channel. Dropping the returned receiver stops generation cleanly.
    ///
    /// # Errors
    /// Returns an error string if the engine is currently unloaded, loading, or in a failed state.
    ///
    /// # Panics
    /// Panics if the internal engine state mutex is poisoned.
    fn stream_chat(
        &self,
        messages: Vec<ChatMessage>,
        params: GenerationParams,
    ) -> Result<UnboundedReceiver<StreamEvent>, String> {
        // Clone the loaded GGUF handle under the state lock so generation runs without holding it.
        let loaded = {
            let state = self.state.lock().expect("inference state lock poisoned");
            match &*state {
                EngineState::Ready(weights) => Arc::clone(weights),
                EngineState::Loading { .. } => {
                    return Err("Weights are still loading. Try again in a moment.".to_string());
                }
                EngineState::Failed { error, .. } => return Err(error.clone()),
                EngineState::Unloaded => {
                    return Err(
                        "No weights loaded. Download weights on the Weights page.".to_string(),
                    );
                }
            }
        };

        // Run autoregressive decoding on a blocking thread and stream events over the channel.
        let (tx, rx) = mpsc::unbounded();
        tokio::task::spawn_blocking(move || {
            if let Err(err) = run_generation(&loaded.weights, &messages, &params, &tx) {
                let _ = tx.unbounded_send(StreamEvent::Error(err.to_string()));
            }
        });
        Ok(rx)
    }
}

/// Runs prompt prefill and autoregressive token sampling for `messages`, pushing UTF-8-safe
/// [`StreamEvent::Token`] chunks and a trailing [`StreamEvent::Done`] to `tx`.
///
/// Exits early with `Ok(())` if `tx` is closed by the caller.
///
/// # Errors
/// Returns an error if backend initialization fails, the prompt tokenizes to zero tokens or
/// exceeds the configured context window, context creation fails, or batch decoding fails.
fn run_generation(
    weights: &LlamaModel,
    messages: &[ChatMessage],
    params: &GenerationParams,
    tx: &UnboundedSender<StreamEvent>,
) -> Result<()> {
    // Format the conversation history and tokenize it against the loaded vocabulary.
    let backend = global_llama_backend()?;
    let formatted = format_prompt(
        weights,
        messages,
        params.system_prompt.as_deref(),
        params.enable_thinking,
    );
    let vocab = weights.vocab();
    let prompt_tokens = vocab.tokenize(formatted.prompt.as_bytes(), true, true);
    if prompt_tokens.is_empty() {
        anyhow::bail!("prompt produced zero tokens");
    }

    // Size the inference context window to fit the prompt plus headroom without exceeding n_ctx_train.
    let train_ctx = weights.n_ctx_train().max(512);
    let target_ctx = train_ctx
        .min(4096)
        .max((prompt_tokens.len() as u32).saturating_add(512).min(train_ctx));
    if prompt_tokens.len() >= target_ctx as usize {
        anyhow::bail!(
            "prompt ({} tokens) exceeds context window ({target_ctx} tokens)",
            prompt_tokens.len()
        );
    }

    let n_batch: u32 = 512;
    let ctx_params = LlamaContextParams::default()
        .with_n_ctx(NonZeroU32::new(target_ctx))
        .with_n_batch(n_batch);
    let mut ctx = weights
        .new_context(backend, ctx_params)
        .context("failed to create inference context")?;

    let mut batch = LlamaBatch::new(n_batch as usize, 1);

    // Prefill prompt tokens in bounded chunks so cancellation stops work promptly.
    let mut pos: i32 = 0;
    for chunk in prompt_tokens.chunks(n_batch as usize) {
        if tx.is_closed() {
            return Ok(());
        }
        batch.clear();
        for &token in chunk {
            let is_last = (pos as usize) + 1 == prompt_tokens.len();
            batch
                .add(token, pos, &[0], is_last)
                .context("failed to add prompt token to batch")?;
            pos += 1;
        }
        ctx.decode(&mut batch)
            .context("failed to evaluate prompt batch")?;
    }

    // Configure greedy or temperature/top-p sampling from persisted generation settings.
    // Small thinking models (such as Qwen3.5 0.8B) need presence penalty + top-k to avoid
    // repetition loops inside `<think>` blocks.
    let seed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(42);
    let mut sampler = if params.temperature <= 0.0 {
        LlamaSampler::greedy()
    } else if formatted.thinking_prefilled {
        LlamaSampler::chain_simple([
            LlamaSampler::penalties(vocab.n_tokens(), 256, 1.0, 0.0, 1.5),
            LlamaSampler::top_k(20),
            LlamaSampler::top_p(params.top_p, 1),
            LlamaSampler::temp(params.temperature),
            LlamaSampler::dist(seed),
        ])
    } else {
        LlamaSampler::chain_simple([
            LlamaSampler::top_k(20),
            LlamaSampler::top_p(params.top_p, 1),
            LlamaSampler::temp(params.temperature),
            LlamaSampler::dist(seed),
        ])
    };

    // Sample and stream UTF-8-safe token pieces until end-of-generation, context limit, or cancel.
    let mut utf8 = Utf8StreamDecoder::default();
    let mut emitted_think_open = false;
    let mut last_idx = batch.n_tokens() - 1;
    let max_pos = target_ctx as i32;

    while pos < max_pos {
        if tx.is_closed() {
            return Ok(());
        }
        let token = sampler.sample(&ctx, last_idx);
        sampler.accept(token);

        if vocab.is_eog(token) {
            break;
        }

        let bytes = vocab.token_to_piece(token, false, None);
        if let Some(text) = utf8.push(&bytes)
            && !text.is_empty()
        {
            // Mirror the prompt-prefilled `<think>\n` opener into the stream before the first chunk
            // so callers and persisted messages see balanced `<think>...</think>` blocks.
            if formatted.thinking_prefilled && !emitted_think_open {
                emitted_think_open = true;
                if tx.unbounded_send(StreamEvent::Token("<think>\n".to_string())).is_err() {
                    return Ok(());
                }
            }
            if tx.unbounded_send(StreamEvent::Token(text)).is_err() {
                return Ok(());
            }
        }

        batch.clear();
        batch
            .add(token, pos, &[0], true)
            .context("failed to queue generated token")?;
        pos += 1;
        ctx.decode(&mut batch)
            .context("failed to decode generated token")?;
        last_idx = 0;
    }

    // Flush any remaining buffered UTF-8 bytes and emit the terminal Done event.
    if let Some(tail) = utf8.finish()
        && !tail.is_empty()
    {
        let _ = tx.unbounded_send(StreamEvent::Token(tail));
    }
    let _ = tx.unbounded_send(StreamEvent::Done);
    Ok(())
}
