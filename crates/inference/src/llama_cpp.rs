use std::collections::HashSet;
use std::num::NonZeroU32;
use std::sync::OnceLock;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use futures::channel::mpsc::{self, UnboundedReceiver, UnboundedSender};
use llama_cpp_2::context::params::{KvCacheType, LlamaContextParams};
use llama_cpp_2::llama_backend::LlamaBackend;
use llama_cpp_2::llama_batch::LlamaBatch;
use llama_cpp_2::model::LlamaModel;
use llama_cpp_2::model::params::LlamaModelParams;
use llama_cpp_2::sampling::LlamaSampler;
use protocol::{
    CONTEXT_LENGTH_MIN, ChatMessage, GenerationParams, KvCacheQuant, StreamEvent, THINK_CLOSE_TAG,
    THINK_OPEN_TAG, TOOL_CALL_CLOSE_TAG, TOOL_CALL_OPEN_TAG, WeightHealthResponse,
};

use crate::{
    ActivityGuard, BoxFuture, ChatSession, ContextWindow, InferenceEngine, UnloadError,
    WeightsLifecycle, WeightsTarget, state::validate_target, utf8::Utf8StreamDecoder,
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
    max_context_length: u32,
    weights: LlamaModel,
}

/// Deep in-process `llama.cpp` GGUF inference engine with Metal GPU offload on macOS.
pub struct LlamaCppEngine {
    lifecycle: WeightsLifecycle<LoadedWeights>,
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
        self.lifecycle
            .status(|loaded| (&loaded.name, Some(loaded.max_context_length)))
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
            let name = target.name.clone();
            let path = target.path.clone();
            let name_for_load = name.clone();
            self.lifecycle
                .load(
                    name,
                    || validate_target(&target),
                    move || {
                        let backend = global_llama_backend()?;
                        let params = LlamaModelParams::default().with_n_gpu_layers(999);
                        let weights = LlamaModel::load_from_file(backend, &path, &params)
                            .with_context(|| {
                                format!("failed to load GGUF weights `{}`", path.display())
                            })?;
                        let max_context_length = weights.n_ctx_train().max(CONTEXT_LENGTH_MIN);
                        Ok(LoadedWeights {
                            name: name_for_load,
                            max_context_length,
                            weights,
                        })
                    },
                )
                .await
        })
    }

    /// Unloads any currently loaded or failed GGUF weights off the async worker thread, releasing
    /// RAM/VRAM before returning.
    ///
    /// # Errors
    /// Returns [`UnloadError::Busy`] while a chat reply or turn lease is active,
    /// [`UnloadError::Loading`] while a load is running, or [`UnloadError::Internal`] if the
    /// unload worker panics.
    ///
    /// # Panics
    /// Panics if the internal engine state mutex is poisoned.
    fn unload_weights(&self) -> BoxFuture<'_, Result<(), UnloadError>> {
        Box::pin(async move { self.lifecycle.unload().await })
    }

    /// Acquires an RAII [`ActivityGuard`] preventing manual or idle unloading until dropped.
    ///
    /// # Panics
    /// Panics if the internal engine state mutex is poisoned.
    fn acquire_activity_guard(&self) -> ActivityGuard {
        self.lifecycle.acquire_activity_guard()
    }

    /// Sets or disables the idle auto-unload timeout, resetting the countdown from now when
    /// enabled while weights are ready and idle.
    ///
    /// # Panics
    /// Panics if the internal engine state mutex is poisoned.
    fn set_idle_unload(&self, timeout: Option<Duration>) {
        self.lifecycle.set_idle_unload(timeout);
    }

    /// Returns `true` when weights are currently unloaded because the idle timer fired.
    ///
    /// # Panics
    /// Panics if the internal engine state mutex is poisoned.
    fn was_idle_unloaded(&self) -> bool {
        self.lifecycle.was_idle_unloaded()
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
        let (loaded, guard) = self.lifecycle.acquire_ready()?;

        // Run autoregressive decoding on a blocking thread; drop `LlamaContext`, `LoadedWeights`,
        // and `_activity` BEFORE sending the terminal event so an immediate unload after `Done`
        // never races with cleanup.
        let (tx, rx) = mpsc::unbounded();
        tokio::task::spawn_blocking(move || {
            let outcome = {
                let _activity = guard;
                let loaded = loaded;
                run_generation(&loaded.weights, &messages, &params, &tx)
            };
            match outcome {
                Ok(true) => {
                    let _ = tx.unbounded_send(StreamEvent::Done);
                }
                Ok(false) => {}
                Err(err) => {
                    let _ = tx.unbounded_send(StreamEvent::Error(err.to_string()));
                }
            }
        });
        Ok(rx)
    }
}

/// Runs prompt windowing, prefill, and autoregressive token sampling for `messages`, pushing
/// [`StreamEvent::Context`] and UTF-8-safe [`StreamEvent::Token`] frames to `tx`.
///
/// Returns `Ok(true)` when generation finished normally (caller emits [`StreamEvent::Done`] after
/// releasing the context and activity lease) or `Ok(false)` if `tx` was closed early by the caller.
///
/// # Errors
/// Returns an error if backend initialization fails, chat template initialization fails, the
/// prompt tokenizes to zero tokens or exceeds the configured context window even after sliding
/// earlier turns out, context creation fails, or batch decoding fails.
fn run_generation(
    weights: &LlamaModel,
    messages: &[ChatMessage],
    params: &GenerationParams,
    tx: &UnboundedSender<StreamEvent>,
) -> Result<bool> {
    // Prepare vocabulary metadata and resolve the active context window against n_ctx_train.
    let backend = global_llama_backend()?;
    let vocab = weights.vocab();
    let embedded_template = weights.chat_template(None).ok();
    let template_str = embedded_template
        .as_ref()
        .and_then(|tmpl| tmpl.to_str().ok());
    let bos_text = special_token_text(&vocab, vocab.bos());
    let eos_text = special_token_text(&vocab, vocab.eos());
    let window = ContextWindow::resolve(
        params.context_length,
        weights.n_ctx_train(),
        params.max_output_tokens,
    );

    // Fit the conversation into the prompt budget, dropping oldest complete user turns if needed.
    let selection = window.select_window(messages, |slice| {
        let session = ChatSession::new(
            template_str,
            bos_text.as_deref(),
            eos_text.as_deref(),
            slice,
            params.system_prompt.as_deref(),
            params.enable_thinking,
            params.enable_python,
        )?;
        let prompt = session.prompt();
        let add_special = bos_text
            .as_deref()
            .is_none_or(|bos| bos.is_empty() || !prompt.starts_with(bos));
        let tokens = vocab.tokenize(prompt.as_bytes(), add_special, true);
        if tokens.is_empty() {
            anyhow::bail!("prompt produced zero tokens");
        }
        let token_count = u32::try_from(tokens.len()).unwrap_or(u32::MAX);
        Ok(((session, tokens), token_count))
    })?;
    let (mut session, prompt_tokens) = selection.rendered;
    let prompt_token_count = selection.prompt_tokens;
    let omitted_messages = selection.omitted_messages;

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

    // Allocate the llama.cpp context on demand with Flash Attention auto and configured KV quant,
    // retrying once with FP16 KV cache if the loaded architecture rejects quantized K/V tensors.
    let alloc_ctx = window.allocation_ctx(prompt_token_count, params.max_output_tokens);
    let n_batch = ContextWindow::batch_size(alloc_ctx);
    let make_ctx_params = |kv: KvCacheType| {
        LlamaContextParams::default()
            .with_n_ctx(NonZeroU32::new(alloc_ctx))
            .with_n_batch(n_batch)
            .with_type_k(kv)
            .with_type_v(kv)
            .with_flash_attention_policy(llama_cpp_sys_2::LLAMA_FLASH_ATTN_TYPE_AUTO)
    };
    let requested_kv = to_llama_kv_type(params.kv_cache_quant);
    let mut ctx = match weights.new_context(backend, make_ctx_params(requested_kv)) {
        Ok(ctx) => ctx,
        Err(_) if params.kv_cache_quant != KvCacheQuant::F16 => weights
            .new_context(backend, make_ctx_params(KvCacheType::F16))
            .context("failed to create inference context")?,
        Err(err) => return Err(err).context("failed to create inference context"),
    };

    // Publish initial prompt token usage and omission count before prefill/token streaming.
    if tx
        .unbounded_send(StreamEvent::Context(window.usage(
            prompt_token_count,
            0,
            omitted_messages,
            false,
        )))
        .is_err()
    {
        return Ok(false);
    }

    let mut batch = LlamaBatch::new(n_batch as usize, 1);

    // Prefill prompt tokens in bounded chunks so cancellation stops work promptly.
    let mut pos: i32 = 0;
    for chunk in prompt_tokens.chunks(n_batch as usize) {
        if tx.is_closed() {
            return Ok(false);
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

    // Sample and stream parsed UTF-8 chunks until end-of-generation, stop string, configured
    // output limit, allocated context limit, or client cancellation.
    let mut utf8 = Utf8StreamDecoder::default();
    let mut raw_tail = String::new();
    let max_stop_len = additional_stops.iter().map(String::len).max().unwrap_or(0);
    let mut last_idx = batch.n_tokens() - 1;
    let max_pos = alloc_ctx as i32;
    let output_cap = params.max_output_tokens.unwrap_or(u32::MAX);
    let mut generated_tokens: u32 = 0;
    let mut hit_output_limit = false;

    while pos < max_pos {
        if tx.is_closed() {
            return Ok(false);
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
                return Ok(false);
            }
        }

        generated_tokens = generated_tokens.saturating_add(1);
        if params.max_output_tokens.is_some() && generated_tokens >= output_cap {
            hit_output_limit = true;
            break;
        }
        if pos + 1 >= max_pos {
            break;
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

    // Flush any remaining buffered UTF-8 bytes, finalize the chat parser, and emit final usage.
    if let Some(tail) = utf8.finish()
        && !tail.is_empty()
        && let Some(emitted) = session.feed_formatted(&tail, -1)?
        && tx.unbounded_send(StreamEvent::Token(emitted)).is_err()
    {
        return Ok(false);
    }
    if let Some(emitted) = session.finish_formatted()?
        && tx.unbounded_send(StreamEvent::Token(emitted)).is_err()
    {
        return Ok(false);
    }
    Ok(tx
        .unbounded_send(StreamEvent::Context(window.usage(
            prompt_token_count,
            generated_tokens,
            omitted_messages,
            hit_output_limit,
        )))
        .is_ok())
}

/// Maps a protocol [`KvCacheQuant`] option into its `llama.cpp` [`KvCacheType`].
fn to_llama_kv_type(quant: KvCacheQuant) -> KvCacheType {
    match quant {
        KvCacheQuant::F16 => KvCacheType::F16,
        KvCacheQuant::Q8_0 => KvCacheType::Q8_0,
        KvCacheQuant::Q4_0 => KvCacheType::Q4_0,
    }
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
