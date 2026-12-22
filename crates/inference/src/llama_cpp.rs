use std::collections::HashSet;
use std::num::NonZeroU32;
use std::sync::{Arc, OnceLock};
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
    ChatMessage, GenerationParams, StreamEvent, THINK_CLOSE_TAG, THINK_OPEN_TAG,
    TOOL_CALL_CLOSE_TAG, TOOL_CALL_OPEN_TAG, WeightHealthResponse,
};

use crate::{
    BoxFuture, ChatSession, InferenceEngine, WeightsTarget,
    state::{WeightsLifecycle, validate_target},
    utf8::Utf8StreamDecoder,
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
    initialized
        .as_ref()
        .map_err(|err| anyhow::anyhow!("failed to initialize llama backend: {err}"))
}

struct LoadedWeights {
    name: String,
    weights: LlamaModel,
}

/// Deep in-process `llama.cpp` GGUF inference engine with Metal GPU offload on macOS.
pub struct LlamaCppEngine {
    lifecycle: WeightsLifecycle<LoadedWeights>,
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
            lifecycle: WeightsLifecycle::new(),
            switch_lock: Arc::new(tokio::sync::Mutex::new(())),
        }
    }
}

impl InferenceEngine for LlamaCppEngine {
    /// Returns the engine's current readiness, weights name, and error message if unloaded,
    /// loading, or failed.
    ///
    /// # Panics
    /// Panics if the internal engine state mutex is poisoned.
    fn status(&self) -> WeightHealthResponse {
        self.lifecycle.status(|loaded| &loaded.name)
    }

    /// Serializes weights switches, releases any previously loaded GGUF weights, and loads the
    /// GGUF file specified by `target` on a blocking worker thread with full GPU layer offload
    /// requested.
    ///
    /// # Errors
    /// Returns an error if the GGUF file is missing, `llama.cpp` backend initialization or GGUF
    /// loading fails (recording the failure in engine state), or the blocking load task panics.
    ///
    /// # Panics
    /// Panics if the internal engine state mutex is poisoned.
    fn load_weights(&self, target: WeightsTarget) -> BoxFuture<'_, Result<String>> {
        Box::pin(async move {
            // Validate file path under the switch lock before unloading current weights.
            let _guard = self.switch_lock.lock().await;
            validate_target(&target)?;
            let WeightsTarget { name, path, .. } = target;

            // Release any previously loaded weights before loading the next file.
            self.lifecycle.begin_loading(name.clone());

            // Load the GGUF checkpoint on a blocking thread with full GPU layer offload.
            let name_for_load = name.clone();
            let loaded = tokio::task::spawn_blocking(move || {
                let backend = global_llama_backend()?;
                let params = LlamaModelParams::default().with_n_gpu_layers(999);
                let weights = LlamaModel::load_from_file(backend, &path, &params)
                    .with_context(|| format!("failed to load GGUF weights `{}`", path.display()))?;
                Ok::<LoadedWeights, anyhow::Error>(LoadedWeights {
                    name: name_for_load,
                    weights,
                })
            })
            .await
            .context("weights load worker panicked")?;

            // Commit the Ready or Failed engine state visible to /api/weights/status and chat requests.
            self.lifecycle.finish_loading(name, loaded)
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
        let loaded = self.lifecycle.ready_handle()?;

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
/// Returns an error if backend initialization fails, chat template initialization fails, the
/// prompt tokenizes to zero tokens or exceeds the configured context window, context creation
/// fails, or batch decoding fails.
fn run_generation(
    weights: &LlamaModel,
    messages: &[ChatMessage],
    params: &GenerationParams,
    tx: &UnboundedSender<StreamEvent>,
) -> Result<()> {
    // Initialize the model-agnostic `llama.cpp` chat template and streaming parser session.
    let backend = global_llama_backend()?;
    let vocab = weights.vocab();
    let embedded_template = weights.chat_template(None).ok();
    let template_str = embedded_template
        .as_ref()
        .and_then(|tmpl| tmpl.to_str().ok());
    let bos_text = special_token_text(&vocab, vocab.bos());
    let eos_text = special_token_text(&vocab, vocab.eos());
    let mut session = ChatSession::new(
        template_str,
        bos_text.as_deref(),
        eos_text.as_deref(),
        messages,
        params.system_prompt.as_deref(),
        params.enable_thinking,
        params.enable_python,
    )?;

    // Tokenize the rendered prompt without duplicating BOS when the template already emitted it.
    let prompt = session.prompt();
    let add_special = bos_text
        .as_deref()
        .is_none_or(|bos| bos.is_empty() || !prompt.starts_with(bos));
    let prompt_tokens = vocab.tokenize(prompt.as_bytes(), add_special, true);
    if prompt_tokens.is_empty() {
        anyhow::bail!("prompt produced zero tokens");
    }

    // Collect control token texts that must be preserved verbatim during detokenization so the
    // streaming parser and Python tool loop see structural boundaries.
    let mut preserved_tokens: HashSet<String> = session
        .preserved_tokens()
        .into_iter()
        .map(ToString::to_string)
        .collect();
    preserved_tokens.insert(THINK_OPEN_TAG.to_string());
    preserved_tokens.insert(THINK_CLOSE_TAG.to_string());
    if params.enable_python {
        preserved_tokens.insert(TOOL_CALL_OPEN_TAG.to_string());
        preserved_tokens.insert(TOOL_CALL_CLOSE_TAG.to_string());
    }
    let additional_stops: Vec<String> = session
        .additional_stops()
        .into_iter()
        .map(ToString::to_string)
        .collect();

    // Size the inference context window to fit the prompt plus headroom without exceeding n_ctx_train.
    let train_ctx = weights.n_ctx_train().max(512);
    let target_ctx = train_ctx.min(4096).max(
        (prompt_tokens.len() as u32)
            .saturating_add(512)
            .min(train_ctx),
    );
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

    // Configure optional grammar constraint plus greedy or temperature/top-p sampling.
    let seed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(42);
    let mut samplers = Vec::new();
    if let Some(grammar) = session.grammar()
        && !session.grammar_lazy()
        && let Ok(grammar_sampler) = LlamaSampler::grammar(weights, grammar, "root")
    {
        samplers.push(grammar_sampler);
    }
    if params.temperature <= 0.0 {
        samplers.push(LlamaSampler::greedy());
    } else {
        samplers.push(LlamaSampler::top_k(20));
        samplers.push(LlamaSampler::top_p(params.top_p, 1));
        samplers.push(LlamaSampler::temp(params.temperature));
        samplers.push(LlamaSampler::dist(seed));
    }
    let mut sampler = LlamaSampler::chain_simple(samplers);

    // Sample and stream parsed UTF-8 chunks until end-of-generation, stop string, context limit,
    // or client cancellation.
    let mut utf8 = Utf8StreamDecoder::default();
    let mut raw_tail = String::new();
    let max_stop_len = additional_stops.iter().map(String::len).max().unwrap_or(0);
    let mut last_idx = batch.n_tokens() - 1;
    let max_pos = target_ctx as i32;

    while pos < max_pos {
        if tx.is_closed() {
            return Ok(());
        }
        // `LlamaSampler::sample` already invokes `llama_sampler_accept` internally.
        let token = sampler.sample(&ctx, last_idx);

        if vocab.is_eog(token) {
            break;
        }

        let render_tag = vocab.is_control(token)
            && vocab
                .text(token)
                .and_then(|text| text.to_str().ok())
                .is_some_and(|text| preserved_tokens.contains(text));
        let bytes = vocab.token_to_piece(token, render_tag, None);
        if let Some(text) = utf8.push(&bytes)
            && !text.is_empty()
        {
            if max_stop_len > 0 {
                raw_tail.push_str(&text);
                if additional_stops.iter().any(|stop| raw_tail.ends_with(stop)) {
                    break;
                }
                if raw_tail.len() > max_stop_len * 2 {
                    let keep_from = raw_tail.len() - max_stop_len;
                    let boundary = raw_tail.ceil_char_boundary(keep_from);
                    raw_tail.drain(..boundary);
                }
            }
            if let Some(emitted) = session.feed_formatted(&text, token.0)?
                && tx.unbounded_send(StreamEvent::Token(emitted)).is_err()
            {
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

    // Flush any remaining buffered UTF-8 bytes, finalize the chat parser, and emit Done.
    if let Some(tail) = utf8.finish()
        && !tail.is_empty()
        && let Some(emitted) = session.feed_formatted(&tail, -1)?
        && tx.unbounded_send(StreamEvent::Token(emitted)).is_err()
    {
        return Ok(());
    }
    if let Some(emitted) = session.finish_formatted()? {
        let _ = tx.unbounded_send(StreamEvent::Token(emitted));
    }
    let _ = tx.unbounded_send(StreamEvent::Done);
    Ok(())
}

/// Decodes a single special vocabulary token to its UTF-8 piece when valid (`token.0 >= 0`).
fn special_token_text(
    vocab: &llama_cpp_2::vocab::LlamaVocab<'_>,
    token: llama_cpp_2::token::LlamaToken,
) -> Option<String> {
    if token.0 < 0 {
        return None;
    }
    let bytes = vocab.token_to_piece(token, true, None);
    let text = String::from_utf8(bytes).ok()?;
    (!text.is_empty()).then_some(text)
}
