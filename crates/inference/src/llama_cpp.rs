//! Embedded `llama.cpp` GGUF inference engine with persistent worker-owned `LlamaContext`
//! reuse, prompt KV-cache prefix matching, hybrid/recurrent `PARTIAL_ONLY` checkpointing, and
//! isolated scratch-sequence execution.

use std::collections::HashSet;
use std::num::NonZeroU32;
use std::sync::{
    Arc, OnceLock,
    atomic::{AtomicBool, Ordering},
};
use std::thread::JoinHandle;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use futures::channel::mpsc::{self, UnboundedReceiver, UnboundedSender};
use llama_cpp_2::context::LlamaContext;
use llama_cpp_2::context::params::{KvCacheType, LlamaContextParams};
use llama_cpp_2::context::session::{LlamaStateSeqFlags, SeqState};
use llama_cpp_2::llama_backend::LlamaBackend;
use llama_cpp_2::llama_batch::LlamaBatch;
use llama_cpp_2::model::LlamaModel;
use llama_cpp_2::model::params::LlamaModelParams;
use llama_cpp_2::sampling::LlamaSampler;
use llama_cpp_2::token::LlamaToken;
use llama_cpp_2::vocab::LlamaVocab;
use protocol::{
    CONTEXT_LENGTH_MIN, GenerationParams, InferenceEvent, InferenceMessage, KvCacheQuant,
    THINK_CLOSE_TAG, THINK_OPEN_TAG, TOOL_CALL_CLOSE_TAG, TOOL_CALL_OPEN_TAG, ToolCall,
    WeightHealthResponse,
};
use tokio::sync::mpsc as tokio_mpsc;

use crate::{
    ActivityGuard, BoxFuture, ChatSession, ContextPoolConfig, ContextWindow, InferenceEngine,
    PartialCheckpointStore, PrefixCacheTracker, PrefixReusePlan, UnloadError, WeightsLifecycle,
    WeightsTarget, state::validate_target, utf8::Utf8StreamDecoder,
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

/// One generation request dispatched to the loaded weights' dedicated worker thread.
struct GenerationJob {
    messages: Vec<InferenceMessage>,
    params: GenerationParams,
    tx: UnboundedSender<InferenceEvent>,
    activity: ActivityGuard,
}

/// Persistent `LlamaContext` plus its active batch limit owned on the worker thread stack.
struct LiveContext<'a> {
    ctx: LlamaContext<'a>,
    n_batch: u32,
}

/// Active loaded weights handle owning a dedicated OS worker thread that keeps `LlamaModel` and
/// its reusable `LlamaContext` alive across turns without any `unsafe` lifetime erasure.
struct LoadedWeights {
    name: String,
    max_context_length: u32,
    job_tx: Option<tokio_mpsc::UnboundedSender<GenerationJob>>,
    shutdown: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl Drop for LoadedWeights {
    /// Signals shutdown, closes the job queue, and joins the worker thread so `LlamaContext`,
    /// partial checkpoints, and `LlamaModel` release RAM/VRAM synchronously off the async runtime.
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::Release);
        drop(self.job_tx.take());
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

/// Deep in-process `llama.cpp` GGUF inference engine with Metal GPU offload on macOS and
/// cross-turn KV-cache prefix reuse.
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

    /// Serializes weights switches, releases any previously loaded GGUF weights and context, and
    /// loads the GGUF file specified by `target` on a blocking thread before handing ownership to
    /// a dedicated per-load worker thread.
    ///
    /// # Errors
    /// Returns an error if the GGUF file is missing, `llama.cpp` backend initialization or GGUF
    /// loading fails (recording the failure in engine state), worker thread creation fails, or the
    /// blocking load task panics.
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
                        let (job_tx, job_rx) = tokio_mpsc::unbounded_channel();
                        let shutdown = Arc::new(AtomicBool::new(false));
                        let worker_shutdown = Arc::clone(&shutdown);
                        let worker = std::thread::Builder::new()
                            .name("localchat-weights-worker".to_string())
                            .spawn(move || {
                                weights_worker_loop(weights, job_rx, worker_shutdown);
                            })
                            .context("failed to spawn weights inference worker thread")?;
                        Ok(LoadedWeights {
                            name: name_for_load,
                            max_context_length,
                            job_tx: Some(job_tx),
                            shutdown,
                            worker: Some(worker),
                        })
                    },
                )
                .await
        })
    }

    /// Unloads any currently loaded or failed GGUF weights off the async worker thread, joining
    /// the weights worker so RAM/VRAM is completely released before returning.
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

    /// Dispatches token generation onto the loaded weights' dedicated worker thread and streams
    /// [`InferenceEvent`] frames over an unbounded channel.
    ///
    /// Runtime generation failures after streaming starts are sent as [`InferenceEvent::Error`] on
    /// the channel. Dropping the returned receiver stops generation cleanly while preserving valid
    /// cached prompt prefix state.
    ///
    /// # Errors
    /// Returns an error string if the engine is currently unloaded, loading, in a failed state, or
    /// shutting down.
    ///
    /// # Panics
    /// Panics if the internal engine state mutex is poisoned.
    fn stream_chat(
        &self,
        messages: Vec<InferenceMessage>,
        params: GenerationParams,
    ) -> Result<UnboundedReceiver<InferenceEvent>, String> {
        let (loaded, guard) = self.lifecycle.acquire_ready()?;
        let (tx, rx) = mpsc::unbounded();
        let job = GenerationJob {
            messages,
            params,
            tx,
            activity: guard,
        };

        // Enqueue the job and release `loaded` immediately so weight switches do not wait on a
        // stray reference; if a concurrent switch dropped the lifecycle's copy in the narrow
        // window above, offload the final `LoadedWeights::drop` (which joins the worker) off the
        // async runtime.
        let send_outcome = loaded
            .job_tx
            .as_ref()
            .ok_or_else(|| "Weights worker is shutting down.".to_string())?
            .send(job);
        if let Ok(last) = Arc::try_unwrap(loaded)
            && let Ok(rt) = tokio::runtime::Handle::try_current()
        {
            rt.spawn_blocking(move || drop(last));
        }

        if send_outcome.is_err() {
            return Err("Weights worker is no longer running.".to_string());
        }
        Ok(rx)
    }
}

/// Owns `weights` and its reusable [`LiveContext`] on a dedicated OS thread, serving generation
/// jobs serially until the job channel closes or `shutdown` is set.
fn weights_worker_loop(
    weights: LlamaModel,
    mut job_rx: tokio_mpsc::UnboundedReceiver<GenerationJob>,
    shutdown: Arc<AtomicBool>,
) {
    let mut slot: Option<LiveContext<'_>> = None;
    let mut tracker: PrefixCacheTracker<SeqState> = PrefixCacheTracker::new();

    while let Some(job) = job_rx.blocking_recv() {
        if shutdown.load(Ordering::Acquire) {
            drop(job);
            break;
        }
        let GenerationJob {
            messages,
            params,
            tx,
            activity,
        } = job;
        let outcome = run_generation(
            &weights,
            &mut slot,
            &mut tracker,
            &messages,
            &params,
            &tx,
            &shutdown,
        );

        // Drop `activity` BEFORE sending the terminal event so an immediate `unload_weights()`
        // after `InferenceEvent::Done` or `Error` never races with active lease counts.
        drop(activity);
        match outcome {
            Ok(true) => {
                let _ = tx.unbounded_send(InferenceEvent::Done);
            }
            Ok(false) => {}
            Err(err) => {
                let _ = tx.unbounded_send(InferenceEvent::Error(err.to_string()));
            }
        }
        if shutdown.load(Ordering::Acquire) {
            break;
        }
    }

    drop(slot);
    drop(tracker);
}

/// Runs prompt windowing, context reuse/reallocation, prefix rewind, prefill, and autoregressive
/// sampling for `messages`, pushing [`InferenceEvent::Context`], UTF-8-safe
/// [`InferenceEvent::Token`], and optional [`InferenceEvent::ToolCalls`] frames to `tx`.
///
/// Returns `Ok(true)` when generation completed normally or `Ok(false)` when `tx` closed early or
/// worker shutdown was requested.
///
/// # Errors
/// Returns an error if backend initialization fails, chat template rendering fails, the prompt
/// tokenizes to zero tokens or exceeds the configured context window, context creation fails, or
/// batch decoding fails.
fn run_generation<'a>(
    weights: &'a LlamaModel,
    slot: &mut Option<LiveContext<'a>>,
    tracker: &mut PrefixCacheTracker<SeqState>,
    messages: &[InferenceMessage],
    params: &GenerationParams,
    tx: &UnboundedSender<InferenceEvent>,
    shutdown: &AtomicBool,
) -> Result<bool> {
    let cancelled = || tx.is_closed() || shutdown.load(Ordering::Acquire);
    if cancelled() {
        return Ok(false);
    }

    // Phase 1: Resolve vocabulary metadata and fit messages into the active context window.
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

    let selection = window.select_window(messages, |slice| {
        let session = ChatSession::new(
            template_str,
            bos_text.as_deref(),
            eos_text.as_deref(),
            slice,
            params.system_prompt.as_deref(),
            params.enable_thinking,
            &params.tools,
        )?;
        let tokens = tokenize_prompt(&vocab, session.prompt(), bos_text.as_deref());
        if tokens.is_empty() {
            anyhow::bail!("prompt produced zero tokens");
        }
        let token_count = u32::try_from(tokens.len()).unwrap_or(u32::MAX);
        Ok(((session, tokens), token_count))
    })?;
    let (session, prompt_tokens) = selection.rendered;
    let mut session = session.with_stop_sequences(params.stop_sequences.clone());
    let prompt_token_count = selection.prompt_tokens;
    let omitted_messages = selection.omitted_messages;
    let prompt_token_ids: Vec<i32> = prompt_tokens.iter().map(|token| token.0).collect();

    // Collect control tokens and stop strings required by the streaming parser and fallback tools.
    let mut preserved_tokens: HashSet<String> = session
        .preserved_tokens()
        .into_iter()
        .map(ToString::to_string)
        .collect();
    preserved_tokens.insert(THINK_OPEN_TAG.to_string());
    preserved_tokens.insert(THINK_CLOSE_TAG.to_string());
    if !params.tools.is_empty() {
        preserved_tokens.insert(TOOL_CALL_OPEN_TAG.to_string());
        preserved_tokens.insert(TOOL_CALL_CLOSE_TAG.to_string());
    }
    let additional_stops: Vec<String> = session
        .additional_stops()
        .into_iter()
        .map(ToString::to_string)
        .collect();

    if cancelled() {
        return Ok(false);
    }

    // Phase 2: Reuse the active context when compatible, otherwise drop it FIRST so VRAM never
    // overlaps during geometric growth, Settings shrink, or KV quantization switches.
    if let Some(target_n_ctx) = tracker.reallocation_target(
        window,
        prompt_token_count,
        params.max_output_tokens,
        params.kv_cache_quant,
    ) {
        *slot = None;
        tracker.clear_context();
        let (live, config) =
            create_live_context(weights, backend, target_n_ctx, params.kv_cache_quant)?;
        *slot = Some(live);
        tracker.set_context(config);
    }

    let live = slot
        .as_mut()
        .context("inference context missing after allocation")?;
    let plan = tracker.plan_turn(
        window,
        &prompt_token_ids,
        params.max_output_tokens,
        params.cache_prompt,
    );

    // Publish initial prompt token usage and omission count before prefill/token streaming.
    if tx
        .unbounded_send(InferenceEvent::Context(window.usage(
            prompt_token_count,
            0,
            omitted_messages,
            false,
        )))
        .is_err()
    {
        return Ok(false);
    }

    // Phase 3: Prepare the sequence lane (rewind `seq_id = 0` or isolate scratch lane) and compute
    // any hybrid/recurrent turn-boundary checkpoint split once on the final selected window.
    let reused_len = if params.cache_prompt {
        rewind_primary_sequence(&mut live.ctx, tracker, plan)
    } else {
        if plan.clear_primary_before_run {
            clear_primary_cache(&mut live.ctx, tracker);
        }
        if !clear_seq_full(&mut live.ctx, plan.seq_id) {
            live.ctx.clear_kv_cache();
            tracker.clear_primary();
        }
        0
    };

    let selected_start = usize::try_from(omitted_messages)
        .unwrap_or(messages.len())
        .min(messages.len());
    let checkpoint_boundary =
        if params.cache_prompt && (weights.is_hybrid() || weights.is_recurrent()) {
            compute_turn_boundary(
                &vocab,
                template_str,
                bos_text.as_deref(),
                eos_text.as_deref(),
                &messages[selected_start..],
                params,
                &prompt_token_ids,
            )
            .filter(|&boundary| {
                boundary > 0
                    && boundary >= reused_len
                    && boundary < prompt_tokens.len()
                    && !tracker.has_checkpoint_at(boundary)
            })
        } else {
            None
        };

    // Phase 4: Execute prefill and autoregressive generation, then enforce sequence cleanup or
    // error invalidation before returning.
    let turn_ctx = TurnDecodeContext {
        weights,
        vocab: &vocab,
        window,
        params,
        plan,
        prompt_tokens: &prompt_tokens,
        prompt_token_count,
        omitted_messages,
        reused_len,
        checkpoint_boundary,
        preserved_tokens: &preserved_tokens,
        additional_stops: &additional_stops,
        tx,
        shutdown,
    };
    let outcome = execute_turn_decode(live, tracker, &mut session, &turn_ctx);

    if plan.clear_seq_on_exit {
        let cleared = clear_seq_full(&mut live.ctx, plan.seq_id);
        let primary_intact = !plan.clear_primary_before_run
            && live.ctx.kv_cache_seq_pos_max(0) == tracker.expected_primary_pos_max();
        if !cleared || (outcome.is_err() && !primary_intact) {
            live.ctx.clear_kv_cache();
            tracker.clear_primary();
        }
    } else if outcome.is_err() {
        clear_primary_cache(&mut live.ctx, tracker);
    }

    outcome
}

/// Immutable per-turn context bundled for [`execute_turn_decode`].
struct TurnDecodeContext<'a> {
    weights: &'a LlamaModel,
    vocab: &'a LlamaVocab<'a>,
    window: ContextWindow,
    params: &'a GenerationParams,
    plan: PrefixReusePlan,
    prompt_tokens: &'a [LlamaToken],
    prompt_token_count: u32,
    omitted_messages: u32,
    reused_len: usize,
    checkpoint_boundary: Option<usize>,
    preserved_tokens: &'a HashSet<String>,
    additional_stops: &'a [String],
    tx: &'a UnboundedSender<InferenceEvent>,
    shutdown: &'a AtomicBool,
}

/// Runs chunked prompt prefill (with optional turn-boundary `PARTIAL_ONLY` checkpoint capture),
/// sampler setup, autoregressive decoding, and final parser/context flush.
///
/// # Errors
/// Returns an error if batch assembly, `ctx.decode`, or incremental chat parsing fails.
fn execute_turn_decode(
    live: &mut LiveContext<'_>,
    tracker: &mut PrefixCacheTracker<SeqState>,
    session: &mut ChatSession,
    turn: &TurnDecodeContext<'_>,
) -> Result<bool> {
    let cancelled = || turn.tx.is_closed() || turn.shutdown.load(Ordering::Acquire);
    let n_batch = live.n_batch as usize;
    let mut batch = LlamaBatch::new(n_batch, 1);

    // Phase 1: Prefill uncached prompt tokens, optionally pausing once at `checkpoint_boundary`
    // to snapshot recurrent/hybrid partial state before the assistant generation header.
    if let Some(boundary) = turn.checkpoint_boundary {
        if turn.reused_len < boundary
            && !prefill_range(
                live,
                &mut batch,
                turn,
                tracker,
                turn.reused_len..boundary,
                false,
                &cancelled,
            )?
        {
            return Ok(false);
        }
        if cancelled() {
            return Ok(false);
        }
        let state_size = live
            .ctx
            .state_seq_get_size_ext(0, LlamaStateSeqFlags::PARTIAL_ONLY);
        if state_size > 0
            && state_size <= PartialCheckpointStore::<SeqState>::MAX_BYTES
            && let Ok(state) = live.ctx.state_seq_get(0, LlamaStateSeqFlags::PARTIAL_ONLY)
        {
            tracker.record_checkpoint(boundary, state.byte_len(), state);
        }
        if !prefill_range(
            live,
            &mut batch,
            turn,
            tracker,
            boundary..turn.prompt_tokens.len(),
            true,
            &cancelled,
        )? {
            return Ok(false);
        }
    } else if !prefill_range(
        live,
        &mut batch,
        turn,
        tracker,
        turn.reused_len..turn.prompt_tokens.len(),
        true,
        &cancelled,
    )? {
        return Ok(false);
    }

    // Phase 2: Configure optional eager grammar constraint plus greedy or temperature/top-p sampler.
    let seed = turn.params.seed.unwrap_or_else(|| {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.subsec_nanos())
            .unwrap_or(42)
    });
    let mut samplers = Vec::new();
    if let Some(grammar) = session.grammar()
        && !session.grammar_lazy()
        && let Ok(grammar_sampler) = LlamaSampler::grammar(turn.weights, grammar, "root")
    {
        samplers.push(grammar_sampler);
    }
    if turn.params.temperature <= 0.0 {
        samplers.push(LlamaSampler::greedy());
    } else {
        samplers.push(LlamaSampler::top_k(20));
        samplers.push(LlamaSampler::top_p(turn.params.top_p, 1));
        samplers.push(LlamaSampler::temp(turn.params.temperature));
        samplers.push(LlamaSampler::dist(seed));
    }
    let mut sampler = LlamaSampler::chain_simple(samplers);

    // Phase 3: Sample and stream parsed UTF-8 tokens until EOG, stop string, configured output
    // cap, available KV capacity, or client cancellation.
    let mut utf8 = Utf8StreamDecoder::default();
    let mut raw_tail = String::new();
    let max_stop_len = turn
        .additional_stops
        .iter()
        .map(String::len)
        .max()
        .unwrap_or(0);
    let mut last_idx = batch.n_tokens() - 1;
    let mut pos = i32::try_from(turn.prompt_tokens.len()).context("prompt length exceeds i32")?;
    let actual_n_ctx = tracker
        .context()
        .map_or_else(|| live.ctx.n_ctx(), |cfg| cfg.actual_n_ctx);
    let available_cells = if turn.plan.seq_id == 0 {
        actual_n_ctx
    } else {
        let primary_used = u32::try_from(tracker.primary_len()).unwrap_or(u32::MAX);
        actual_n_ctx.saturating_sub(primary_used)
    };
    let max_pos = i32::try_from(available_cells.min(turn.window.context_limit)).unwrap_or(i32::MAX);
    let output_cap = turn.params.max_output_tokens.unwrap_or(u32::MAX);
    let mut generated_tokens: u32 = 0;
    let mut hit_output_limit = false;
    let mut stopped_by_sequence = false;
    let mut pending_tool_calls: Vec<ToolCall> = Vec::new();

    while pos < max_pos {
        if cancelled() {
            return Ok(false);
        }
        // `LlamaSampler::sample` already invokes `llama_sampler_accept` internally.
        let token = sampler.sample(&live.ctx, last_idx);

        if turn.vocab.is_eog(token) {
            break;
        }

        let render_tag = turn.vocab.is_control(token)
            && turn
                .vocab
                .text(token)
                .and_then(|text| text.to_str().ok())
                .is_some_and(|text| turn.preserved_tokens.contains(text));
        let bytes = turn.vocab.token_to_piece(token, render_tag, None);
        if let Some(text) = utf8.push(&bytes)
            && !text.is_empty()
        {
            if max_stop_len > 0 {
                raw_tail.push_str(&text);
                if turn
                    .additional_stops
                    .iter()
                    .any(|stop| raw_tail.ends_with(stop))
                {
                    break;
                }
                if raw_tail.len() > max_stop_len * 2 {
                    let keep_from = raw_tail.len() - max_stop_len;
                    let boundary = raw_tail.ceil_char_boundary(keep_from);
                    raw_tail.drain(..boundary);
                }
            }
            let step = session.feed_formatted(&text, token.0)?;
            if let Some(emitted) = step.token
                && turn
                    .tx
                    .unbounded_send(InferenceEvent::Token(emitted))
                    .is_err()
            {
                return Ok(false);
            }
            if step.stopped {
                generated_tokens = generated_tokens.saturating_add(1);
                stopped_by_sequence = true;
                break;
            }
            if !step.tool_calls.is_empty() {
                // Stop decoding immediately after a fallback `<tool_call>` closes so weights
                // cannot hallucinate a `<tool_response>` turn.
                generated_tokens = generated_tokens.saturating_add(1);
                pending_tool_calls.extend(step.tool_calls);
                break;
            }
        }

        generated_tokens = generated_tokens.saturating_add(1);
        if turn.params.max_output_tokens.is_some() && generated_tokens >= output_cap {
            hit_output_limit = true;
            break;
        }
        if pos + 1 >= max_pos {
            break;
        }
        if cancelled() {
            return Ok(false);
        }

        batch.clear();
        batch
            .add(token, pos, &[turn.plan.seq_id], true)
            .context("failed to queue generated token")?;
        live.ctx
            .decode(&mut batch)
            .context("failed to decode generated token")?;
        if turn.params.cache_prompt {
            tracker.append_decoded_tokens(&[token.0]);
        }
        pos += 1;
        last_idx = 0;
    }

    // Phase 4: Flush remaining buffered UTF-8 bytes, finalize chat parsing, emit structured tool
    // calls before Context and Done, and report final context usage.
    if !stopped_by_sequence && pending_tool_calls.is_empty() {
        if let Some(tail) = utf8.finish()
            && !tail.is_empty()
        {
            let step = session.feed_formatted(&tail, -1)?;
            if let Some(emitted) = step.token
                && turn
                    .tx
                    .unbounded_send(InferenceEvent::Token(emitted))
                    .is_err()
            {
                return Ok(false);
            }
            if step.stopped {
                stopped_by_sequence = true;
            } else {
                pending_tool_calls.extend(step.tool_calls);
            }
        }
        if !stopped_by_sequence && pending_tool_calls.is_empty() {
            let final_step = session.finish_formatted()?;
            if let Some(emitted) = final_step.token
                && turn
                    .tx
                    .unbounded_send(InferenceEvent::Token(emitted))
                    .is_err()
            {
                return Ok(false);
            }
            pending_tool_calls.extend(final_step.tool_calls);
        }
    }
    if !pending_tool_calls.is_empty()
        && turn
            .tx
            .unbounded_send(InferenceEvent::ToolCalls(pending_tool_calls))
            .is_err()
    {
        return Ok(false);
    }
    Ok(turn
        .tx
        .unbounded_send(InferenceEvent::Context(turn.window.usage(
            turn.prompt_token_count,
            generated_tokens,
            turn.omitted_messages,
            hit_output_limit,
        )))
        .is_ok())
}

/// Allocates a new [`LiveContext`] using the 3-step fallback ladder:
/// 1. `(requested_kv, n_seq_max = 2, kv_unified = true, flash_attn = AUTO)`
/// 2. If `requested_kv != F16`: `(F16, n_seq_max = 2, kv_unified = true, flash_attn = AUTO)`
/// 3. Fallback: `(F16, n_seq_max = 1, kv_unified = false, flash_attn = AUTO)`
///
/// # Errors
/// Returns an error if every context-creation attempt fails.
fn create_live_context<'a>(
    weights: &'a LlamaModel,
    backend: &LlamaBackend,
    target_n_ctx: u32,
    requested_kv_quant: KvCacheQuant,
) -> Result<(LiveContext<'a>, ContextPoolConfig)> {
    let n_batch = ContextWindow::batch_size(target_n_ctx);
    let make_params = |kv: KvCacheType, n_seq_max: u32, kv_unified: bool| {
        LlamaContextParams::default()
            .with_n_ctx(NonZeroU32::new(target_n_ctx))
            .with_n_batch(n_batch)
            .with_n_seq_max(n_seq_max)
            .with_kv_unified(kv_unified)
            .with_type_k(kv)
            .with_type_v(kv)
            .with_flash_attention_policy(llama_cpp_sys_2::LLAMA_FLASH_ATTN_TYPE_AUTO)
    };

    let requested_kv = to_llama_kv_type(requested_kv_quant);
    let (ctx, supports_scratch_seq) =
        match weights.new_context(backend, make_params(requested_kv, 2, true)) {
            Ok(ctx) => (ctx, true),
            Err(_) => {
                let f16_two_seq = if requested_kv_quant != KvCacheQuant::F16 {
                    weights
                        .new_context(backend, make_params(KvCacheType::F16, 2, true))
                        .ok()
                } else {
                    None
                };
                match f16_two_seq {
                    Some(ctx) => (ctx, true),
                    None => {
                        let ctx = weights
                            .new_context(backend, make_params(KvCacheType::F16, 1, false))
                            .context("failed to create inference context")?;
                        (ctx, false)
                    }
                }
            }
        };

    let actual_n_ctx = ctx.n_ctx();
    let actual_n_batch = ctx.n_batch().max(1);
    let config = ContextPoolConfig {
        requested_n_ctx: target_n_ctx,
        actual_n_ctx,
        requested_kv_quant,
        supports_scratch_seq,
    };
    Ok((
        LiveContext {
            ctx,
            n_batch: actual_n_batch,
        },
        config,
    ))
}

/// Rewinds `seq_id = 0` to the longest reusable prefix permitted by `plan`, falling back from
/// direct partial suffix removal to `PARTIAL_ONLY` checkpoint restore and finally a full clear.
fn rewind_primary_sequence(
    ctx: &mut LlamaContext<'_>,
    tracker: &mut PrefixCacheTracker<SeqState>,
    plan: PrefixReusePlan,
) -> usize {
    if plan.cached_len == 0 {
        return 0;
    }
    if plan.max_reusable == 0 {
        clear_primary_cache(ctx, tracker);
        return 0;
    }
    if plan.max_reusable == plan.cached_len {
        let expected = i32::try_from(plan.max_reusable - 1).unwrap_or(-1);
        if ctx.kv_cache_seq_pos_max(0) == expected {
            return plan.max_reusable;
        }
        clear_primary_cache(ctx, tracker);
        return 0;
    }

    // Attempt 1: Direct suffix removal on `seq_id = 0` (always succeeds on pure attention weights).
    if let Ok(p0) = u32::try_from(plan.max_reusable)
        && ctx.clear_kv_cache_seq(Some(0), Some(p0), None).ok() == Some(true)
        && ctx.kv_cache_seq_pos_max(0) == i32::try_from(plan.max_reusable - 1).unwrap_or(-1)
    {
        tracker.apply_rewind(plan.max_reusable);
        return plan.max_reusable;
    }

    // Attempt 2: Restore the highest `PARTIAL_ONLY` checkpoint <= `max_reusable`, trim attention
    // cells >= `cp_pos`, and confirm `llama.cpp` reports exact `pos_max == cp_pos - 1`.
    if let Some(cp_pos) = plan.best_checkpoint_pos
        && cp_pos > 0
        && let Some(cp_state) = tracker.checkpoint_at(cp_pos)
        && let Ok(p0) = u32::try_from(cp_pos)
        && ctx.state_seq_set(cp_state, 0).is_ok()
        && ctx.clear_kv_cache_seq(Some(0), Some(p0), None).ok() == Some(true)
        && ctx.kv_cache_seq_pos_max(0) == i32::try_from(cp_pos - 1).unwrap_or(-1)
    {
        tracker.apply_rewind(cp_pos);
        return cp_pos;
    }

    // Fallback: Clear `seq_id = 0` completely so the next prefill starts from clean state.
    clear_primary_cache(ctx, tracker);
    0
}

/// Evaluates `turn.prompt_tokens[range]` in chunks of `live.n_batch`, appending committed
/// tokens to `tracker` immediately after each successful `ctx.decode` when `cache_prompt` is
/// enabled.
///
/// # Errors
/// Returns an error if batch indexing overflows `i32`, adding a token fails, or `ctx.decode` fails.
fn prefill_range(
    live: &mut LiveContext<'_>,
    batch: &mut LlamaBatch<'_>,
    turn: &TurnDecodeContext<'_>,
    tracker: &mut PrefixCacheTracker<SeqState>,
    range: std::ops::Range<usize>,
    logits_on_last: bool,
    cancelled: &impl Fn() -> bool,
) -> Result<bool> {
    if range.is_empty() {
        return Ok(true);
    }

    let end = range.end;
    let n_batch = live.n_batch as usize;
    let mut pos = i32::try_from(range.start).context("prefill start offset exceeds i32")?;
    let mut chunk_ids = Vec::with_capacity(n_batch);
    for chunk in turn.prompt_tokens[range].chunks(n_batch) {
        if cancelled() {
            return Ok(false);
        }
        batch.clear();
        chunk_ids.clear();
        for &token in chunk {
            let is_last = logits_on_last && (pos as usize) + 1 == end;
            batch
                .add(token, pos, &[turn.plan.seq_id], is_last)
                .context("failed to add prompt token to batch")?;
            chunk_ids.push(token.0);
            pos += 1;
        }
        live.ctx
            .decode(batch)
            .context("failed to evaluate prompt batch")?;
        if turn.params.cache_prompt {
            tracker.append_decoded_tokens(&chunk_ids);
        }
    }
    Ok(true)
}

/// Computes the exact token boundary ending the completed conversation history before the
/// assistant generation header, guaranteed to be a prefix of `prompt_token_ids` and strictly
/// shorter than `prompt_token_ids.len()`.
fn compute_turn_boundary(
    vocab: &LlamaVocab<'_>,
    template_str: Option<&str>,
    bos_text: Option<&str>,
    eos_text: Option<&str>,
    selected_messages: &[InferenceMessage],
    params: &GenerationParams,
    prompt_token_ids: &[i32],
) -> Option<usize> {
    let prefix_str = ChatSession::render_history_prefix(
        template_str,
        bos_text,
        eos_text,
        selected_messages,
        params.system_prompt.as_deref(),
        params.enable_thinking,
        &params.tools,
    )
    .ok()?;
    let prefix_tokens = tokenize_prompt(vocab, &prefix_str, bos_text);
    let prefix_ids: Vec<i32> = prefix_tokens.iter().map(|token| token.0).collect();
    let boundary = PrefixCacheTracker::<SeqState>::common_prefix_len(&prefix_ids, prompt_token_ids)
        .min(prompt_token_ids.len().saturating_sub(1));
    (boundary > 0).then_some(boundary)
}

/// Clears the entire `seq_id = 0` KV cache and resets the primary tracker state.
fn clear_primary_cache(ctx: &mut LlamaContext<'_>, tracker: &mut PrefixCacheTracker<SeqState>) {
    if !clear_seq_full(ctx, 0) {
        ctx.clear_kv_cache();
    }
    tracker.clear_primary();
}

/// Removes all cells belonging to `seq_id`, returning `true` on success.
fn clear_seq_full(ctx: &mut LlamaContext<'_>, seq_id: i32) -> bool {
    u32::try_from(seq_id)
        .ok()
        .and_then(|seq| ctx.clear_kv_cache_seq(Some(seq), None, None).ok())
        .unwrap_or(false)
}

/// Tokenizes `prompt` while avoiding duplicate BOS insertion when the rendered template already
/// starts with the vocabulary's BOS piece.
fn tokenize_prompt(
    vocab: &LlamaVocab<'_>,
    prompt: &str,
    bos_text: Option<&str>,
) -> Vec<LlamaToken> {
    let add_special = bos_text.is_none_or(|bos| bos.is_empty() || !prompt.starts_with(bos));
    vocab.tokenize(prompt.as_bytes(), add_special, true)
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
fn special_token_text(vocab: &LlamaVocab<'_>, token: LlamaToken) -> Option<String> {
    if token.0 < 0 {
        return None;
    }
    let bytes = vocab.token_to_piece(token, true, None);
    let text = String::from_utf8(bytes).ok()?;
    (!text.is_empty()).then_some(text)
}
