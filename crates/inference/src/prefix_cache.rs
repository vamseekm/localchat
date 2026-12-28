//! KV-cache prefix reuse planner, context-pool sizing, and bounded partial-checkpoint store for
//! embedded `llama.cpp` inference (supporting both pure-text tokens and multimodal image chunks
//! with distinct KV cell counts and M-RoPE position spans).
//!
//! Keeps context compatibility checks, geometric `n_ctx` growth, longest-common-prefix matching,
//! scratch-sequence eligibility (`seq_id = 1`), and bounded `PARTIAL_ONLY` checkpoint eviction
//! deterministic and independent of GPU FFI handles.

use protocol::{CONTEXT_LENGTH_MIN, KvCacheQuant};

use crate::ContextWindow;

/// One decoded unit committed to the `seq_id = 0` prompt KV cache: either a single text token or
/// one encoded image chunk carrying its exact KV cell count (`n_tokens`) and M-RoPE position span
/// (`n_pos`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CachedPrefixUnit {
    /// Single vocabulary token consuming 1 KV cell and advancing `n_past` by 1.
    Token(i32),
    /// Encoded image chunk identified by attachment ID, consuming `n_tokens` KV cells and
    /// advancing `n_past` by `n_pos` (which differs from `n_tokens` under M-RoPE).
    Image {
        id: String,
        n_tokens: usize,
        n_pos: i32,
    },
}

impl CachedPrefixUnit {
    /// Returns the number of KV cache cells consumed by this unit.
    pub fn n_tokens(&self) -> usize {
        match self {
            Self::Token(_) => 1,
            Self::Image { n_tokens, .. } => *n_tokens,
        }
    }

    /// Returns the `llama_pos` (`n_past`) increment consumed by this unit.
    pub fn n_pos(&self) -> i32 {
        match self {
            Self::Token(_) => 1,
            Self::Image { n_pos, .. } => *n_pos,
        }
    }
}

/// Active `llama.cpp` context allocation settings tracked for safe cross-turn reuse.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ContextPoolConfig {
    /// Requested context length passed to `llama.cpp` (`<= window.context_limit` when created).
    pub requested_n_ctx: u32,
    /// Actual KV cell pool size reported back by `ctx.n_ctx()` (may be padded up to 256).
    pub actual_n_ctx: u32,
    /// Actual logical batch limit reported back by `ctx.n_batch()`.
    pub n_batch: u32,
    /// Actual physical micro-batch limit reported back by `ctx.n_ubatch()`.
    pub n_ubatch: u32,
    /// User-requested KV cache quantization format (preserved even if the backend fell back to `F16`).
    pub requested_kv_quant: KvCacheQuant,
    /// Whether the active context allocated a second scratch sequence lane (`seq_id = 1`).
    pub supports_scratch_seq: bool,
}

impl ContextPoolConfig {
    /// Computes the total KV cell count required for one turn (`prompt_tokens + output_cap`
    /// clamped to `window.context_limit`, or the full `window.context_limit` when uncapped).
    pub fn turn_needed(
        window: ContextWindow,
        prompt_tokens: u32,
        max_output_tokens: Option<u32>,
    ) -> u32 {
        match max_output_tokens {
            Some(cap) => prompt_tokens.saturating_add(cap).min(window.context_limit),
            None => window.context_limit,
        }
    }

    /// Computes the geometric `n_ctx` allocation target for a newly created context.
    ///
    /// Allocates the full effective `window.context_limit` when output tokens are uncapped (`None`),
    /// otherwise rounds `window.allocation_ctx(prompt_tokens, max_output_tokens)` up to the next
    /// power of two clamped to `[CONTEXT_LENGTH_MIN, window.context_limit]`.
    pub fn target_ctx(
        window: ContextWindow,
        prompt_tokens: u32,
        max_output_tokens: Option<u32>,
    ) -> u32 {
        if max_output_tokens.is_none() {
            return window.context_limit;
        }
        let base = window.allocation_ctx(prompt_tokens, max_output_tokens);
        base.checked_next_power_of_two()
            .unwrap_or(window.context_limit)
            .clamp(CONTEXT_LENGTH_MIN, window.context_limit)
    }

    /// Computes the required `n_batch` / `n_ubatch` size for `target_n_ctx`, expanding to fit
    /// non-causal multimodal image chunks (`max_image_tokens.max(512).min(target_n_ctx)`) when
    /// `non_causal_image_tokens > 0`.
    pub fn required_batch(target_n_ctx: u32, non_causal_image_tokens: u32) -> u32 {
        if non_causal_image_tokens > 0 {
            non_causal_image_tokens.max(512).min(target_n_ctx).max(1)
        } else {
            ContextWindow::batch_size(target_n_ctx)
        }
    }

    /// Returns `true` when this context allocation can serve a turn requiring `turn_needed` cells
    /// and at least `required_n_ubatch` physical micro-batch capacity under `window.context_limit`
    /// and `kv_cache_quant` without reallocation.
    pub fn is_compatible(
        self,
        window: ContextWindow,
        turn_needed: u32,
        kv_cache_quant: KvCacheQuant,
        required_n_ubatch: u32,
    ) -> bool {
        self.requested_kv_quant == kv_cache_quant
            && self.requested_n_ctx <= window.context_limit
            && self.actual_n_ctx >= turn_needed
            && self.n_batch >= required_n_ubatch
            && self.n_ubatch >= required_n_ubatch
    }
}

/// Execution plan produced by [`PrefixCacheTracker::plan_turn`] for one generation request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PrefixReusePlan {
    /// Sequence lane (`0` for persistent conversation prefix, `1` for isolated scratch work).
    pub seq_id: i32,
    /// Whether `seq_id = 0` must be cleared before running this turn (scratch pool full or
    /// single-sequence fallback).
    pub clear_primary_before_run: bool,
    /// Maximum reusable [`CachedPrefixUnit`] count on `seq_id = 0`, strictly bounded to
    /// `prompt_units.len() - 1` so the final prompt unit is always decoded to produce fresh
    /// sampling logits.
    pub max_reusable: usize,
    /// Exact `llama_pos` (`n_past`) sum across the first `max_reusable` units.
    pub max_reusable_n_pos: i32,
    /// Number of [`CachedPrefixUnit`]s currently cached on `seq_id = 0` before this turn.
    pub cached_len: usize,
    /// Total KV cells currently occupied on `seq_id = 0` before this turn.
    pub cached_cells: usize,
    /// Total `llama_pos` (`n_past`) currently occupied on `seq_id = 0` before this turn.
    pub cached_n_pos: i32,
    /// Highest stored partial checkpoint unit index `<= max_reusable` usable if partial suffix
    /// removal fails on hybrid or recurrent weights.
    pub best_checkpoint_pos: Option<usize>,
    /// Whether `seq_id` must be cleared on exit (`!cache_prompt`).
    pub clear_seq_on_exit: bool,
}

/// Saved partial sequence snapshot anchored to an exact cached prefix unit length on `seq_id = 0`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PartialCheckpoint<S> {
    /// Exact number of decoded prefix units covered by `state`.
    pub pos: usize,
    /// Serialized snapshot size in bytes used to enforce host RAM caps.
    pub byte_len: usize,
    /// Opaque partial sequence snapshot captured from `llama.cpp`.
    pub state: S,
}

/// Bounded host-RAM store of `PARTIAL_ONLY` sequence checkpoints for hybrid and recurrent weights.
///
/// Enforces both a maximum entry count ([`Self::MAX_ENTRIES`]) and a combined byte ceiling
/// ([`Self::MAX_BYTES`]) by evicting the oldest entries first (FIFO).
#[derive(Debug, Clone)]
pub struct PartialCheckpointStore<S> {
    entries: Vec<PartialCheckpoint<S>>,
    total_bytes: usize,
}

impl<S> Default for PartialCheckpointStore<S> {
    /// Creates an empty [`PartialCheckpointStore`] via [`Self::new`].
    fn default() -> Self {
        Self::new()
    }
}

impl<S> PartialCheckpointStore<S> {
    /// Maximum number of turn-boundary partial checkpoints kept in host RAM (`8`).
    pub const MAX_ENTRIES: usize = 8;

    /// Maximum combined host RAM budget for partial checkpoints (`128 MiB`).
    pub const MAX_BYTES: usize = 128 * 1024 * 1024;

    /// Creates an empty [`PartialCheckpointStore`].
    pub fn new() -> Self {
        Self {
            entries: Vec::new(),
            total_bytes: 0,
        }
    }

    /// Removes every stored checkpoint and resets byte usage to zero.
    pub fn clear(&mut self) {
        self.entries.clear();
        self.total_bytes = 0;
    }

    /// Returns the stored checkpoint with the highest unit index `<= max_pos`, if any exists.
    pub fn best_at_or_before(&self, max_pos: usize) -> Option<&PartialCheckpoint<S>> {
        self.entries
            .iter()
            .filter(|cp| cp.pos <= max_pos)
            .max_by_key(|cp| cp.pos)
    }

    /// Returns a reference to the stored snapshot at exact prefix unit length `pos`, if present.
    pub fn get(&self, pos: usize) -> Option<&S> {
        self.entries
            .iter()
            .find(|cp| cp.pos == pos)
            .map(|cp| &cp.state)
    }

    /// Reports whether a checkpoint already exists at exact prefix unit length `pos`.
    pub fn contains_pos(&self, pos: usize) -> bool {
        self.entries.iter().any(|cp| cp.pos == pos)
    }

    /// Removes all checkpoints anchored beyond `max_pos` after `seq_id = 0` is rewound.
    pub fn prune_after(&mut self, max_pos: usize) {
        self.entries.retain(|cp| cp.pos <= max_pos);
        self.total_bytes = self.entries.iter().map(|cp| cp.byte_len).sum();
    }

    /// Inserts or replaces a partial checkpoint at `pos` with serialized size `byte_len`.
    ///
    /// Rejects zero-byte snapshots and snapshots exceeding [`Self::MAX_BYTES`] without disturbing
    /// existing entries. Replaces any existing checkpoint at `pos` first, then evicts the oldest
    /// checkpoints until both [`Self::MAX_ENTRIES`] and [`Self::MAX_BYTES`] hold.
    pub fn insert(&mut self, pos: usize, byte_len: usize, state: S) -> bool {
        if byte_len == 0 || byte_len > Self::MAX_BYTES {
            return false;
        }

        // Remove any existing checkpoint at the same position first so duplicate replacement does
        // not over-count bytes or trigger unnecessary FIFO evictions.
        if let Some(existing_idx) = self.entries.iter().position(|cp| cp.pos == pos) {
            let removed = self.entries.remove(existing_idx);
            self.total_bytes = self.total_bytes.saturating_sub(removed.byte_len);
        }

        // Evict oldest checkpoints until both entry-count and host-RAM budgets fit the new item.
        while self.entries.len() >= Self::MAX_ENTRIES
            || self.total_bytes.saturating_add(byte_len) > Self::MAX_BYTES
        {
            if self.entries.is_empty() {
                break;
            }
            let evicted = self.entries.remove(0);
            self.total_bytes = self.total_bytes.saturating_sub(evicted.byte_len);
        }

        self.total_bytes = self.total_bytes.saturating_add(byte_len);
        self.entries.push(PartialCheckpoint {
            pos,
            byte_len,
            state,
        });
        true
    }
}

/// Pure KV-cache state machine tracking the active context pool, decoded token and image history
/// on `seq_id = 0`, and bounded turn-boundary partial checkpoints.
#[derive(Debug, Clone)]
pub struct PrefixCacheTracker<S> {
    context: Option<ContextPoolConfig>,
    cached_units: Vec<CachedPrefixUnit>,
    checkpoints: PartialCheckpointStore<S>,
}

impl<S> Default for PrefixCacheTracker<S> {
    /// Creates an empty [`PrefixCacheTracker`] via [`Self::new`].
    fn default() -> Self {
        Self::new()
    }
}

impl<S> PrefixCacheTracker<S> {
    /// Creates an empty [`PrefixCacheTracker`] with no active context or cached units.
    pub fn new() -> Self {
        Self {
            context: None,
            cached_units: Vec::new(),
            checkpoints: PartialCheckpointStore::new(),
        }
    }

    /// Returns the longest matching prefix unit count between `lhs` and `rhs`.
    pub fn common_prefix_len(lhs: &[CachedPrefixUnit], rhs: &[CachedPrefixUnit]) -> usize {
        lhs.iter()
            .zip(rhs.iter())
            .take_while(|(a, b)| a == b)
            .count()
    }

    /// Returns the total KV cell count across `units`.
    pub fn units_total_tokens(units: &[CachedPrefixUnit]) -> usize {
        units
            .iter()
            .fold(0usize, |acc, unit| acc.saturating_add(unit.n_tokens()))
    }

    /// Returns the total `llama_pos` (`n_past`) span across `units`.
    pub fn units_total_pos(units: &[CachedPrefixUnit]) -> i32 {
        units
            .iter()
            .fold(0i32, |acc, unit| acc.saturating_add(unit.n_pos()))
    }

    /// Returns the active [`ContextPoolConfig`], if a live context is currently allocated.
    pub fn context(&self) -> Option<ContextPoolConfig> {
        self.context
    }

    /// Drops tracked context metadata, cached units, and checkpoints before freeing a context.
    pub fn clear_context(&mut self) {
        self.context = None;
        self.cached_units.clear();
        self.checkpoints.clear();
    }

    /// Registers a freshly created context configuration and resets cached units and checkpoints.
    pub fn set_context(&mut self, config: ContextPoolConfig) {
        self.context = Some(config);
        self.cached_units.clear();
        self.checkpoints.clear();
    }

    /// Returns `Some(target_n_ctx)` when no context exists or the active context must be
    /// reallocated to satisfy `window`, `prompt_tokens` (KV cells), `max_output_tokens`,
    /// `kv_cache_quant`, and `required_n_ubatch`.
    pub fn reallocation_target(
        &self,
        window: ContextWindow,
        prompt_tokens: u32,
        max_output_tokens: Option<u32>,
        kv_cache_quant: KvCacheQuant,
        required_n_ubatch: u32,
    ) -> Option<u32> {
        let turn_needed = ContextPoolConfig::turn_needed(window, prompt_tokens, max_output_tokens);
        if let Some(config) = self.context
            && config.is_compatible(window, turn_needed, kv_cache_quant, required_n_ubatch)
        {
            return None;
        }
        Some(ContextPoolConfig::target_ctx(
            window,
            prompt_tokens,
            max_output_tokens,
        ))
    }

    /// Computes the [`PrefixReusePlan`] for one turn against the active context and `seq_id = 0`
    /// prefix history.
    pub fn plan_turn(
        &self,
        window: ContextWindow,
        prompt_units: &[CachedPrefixUnit],
        max_output_tokens: Option<u32>,
        cache_prompt: bool,
    ) -> PrefixReusePlan {
        let cached_len = self.cached_units.len();
        let cached_cells = Self::units_total_tokens(&self.cached_units);
        let cached_n_pos = Self::units_total_pos(&self.cached_units);

        // Primary persistent conversation turn (`seq_id = 0`).
        if cache_prompt {
            let max_reusable = Self::common_prefix_len(&self.cached_units, prompt_units)
                .min(prompt_units.len().saturating_sub(1));
            let max_reusable_n_pos = Self::units_total_pos(&self.cached_units[..max_reusable]);
            let best_checkpoint_pos = self
                .checkpoints
                .best_at_or_before(max_reusable)
                .map(|cp| cp.pos);
            return PrefixReusePlan {
                seq_id: 0,
                clear_primary_before_run: false,
                max_reusable,
                max_reusable_n_pos,
                cached_len,
                cached_cells,
                cached_n_pos,
                best_checkpoint_pos,
                clear_seq_on_exit: false,
            };
        }

        // Scratch pass (`cache_prompt == false`): run on `seq_id = 1` alongside `seq_id = 0` when
        // supported and enough free KV cells remain; otherwise clear `seq_id = 0` first.
        let prompt_cells =
            u32::try_from(Self::units_total_tokens(prompt_units)).unwrap_or(u32::MAX);
        let turn_needed = ContextPoolConfig::turn_needed(window, prompt_cells, max_output_tokens);
        let cached_cells_u32 = u32::try_from(cached_cells).unwrap_or(u32::MAX);
        let (supports_scratch, actual_n_ctx) = self.context.map_or((false, 0), |cfg| {
            (cfg.supports_scratch_seq, cfg.actual_n_ctx)
        });
        let fits_alongside_primary =
            supports_scratch && cached_cells_u32.saturating_add(turn_needed) <= actual_n_ctx;

        PrefixReusePlan {
            seq_id: if supports_scratch { 1 } else { 0 },
            clear_primary_before_run: !fits_alongside_primary && cached_len > 0,
            max_reusable: 0,
            max_reusable_n_pos: 0,
            cached_len,
            cached_cells,
            cached_n_pos,
            best_checkpoint_pos: None,
            clear_seq_on_exit: true,
        }
    }

    /// Returns the total `llama_pos` (`n_past`) span of the first `unit_len` cached units.
    pub fn prefix_n_pos(&self, unit_len: usize) -> i32 {
        let clamped = unit_len.min(self.cached_units.len());
        Self::units_total_pos(&self.cached_units[..clamped])
    }

    /// Records that `seq_id = 0` was rewound to `reused_len` units and prunes any checkpoints
    /// beyond `reused_len`.
    pub fn apply_rewind(&mut self, reused_len: usize) {
        self.cached_units.truncate(reused_len);
        self.checkpoints.prune_after(reused_len);
    }

    /// Clears `seq_id = 0` prefix history and partial checkpoints while preserving the active
    /// [`ContextPoolConfig`].
    pub fn clear_primary(&mut self) {
        self.cached_units.clear();
        self.checkpoints.clear();
    }

    /// Returns the stored partial checkpoint snapshot at exact prefix unit length `pos`, if any.
    pub fn checkpoint_at(&self, pos: usize) -> Option<&S> {
        self.checkpoints.get(pos)
    }

    /// Reports whether a partial checkpoint is already stored at exact prefix unit length `pos`.
    pub fn has_checkpoint_at(&self, pos: usize) -> bool {
        self.checkpoints.contains_pos(pos)
    }

    /// Stores a `PARTIAL_ONLY` checkpoint anchored at `pos` units when `0 < pos <= primary_len()`
    /// and `byte_len` satisfies the store's byte limits.
    pub fn record_checkpoint(&mut self, pos: usize, byte_len: usize, state: S) -> bool {
        if pos == 0 || pos > self.cached_units.len() {
            return false;
        }
        self.checkpoints.insert(pos, byte_len, state)
    }

    /// Appends decoded [`CachedPrefixUnit`] entries committed to `seq_id = 0`.
    pub fn append_decoded_units(&mut self, units: &[CachedPrefixUnit]) {
        self.cached_units.extend_from_slice(units);
    }

    /// Appends decoded text tokens committed to `seq_id = 0` immediately after `ctx.decode`
    /// succeeds.
    pub fn append_decoded_tokens(&mut self, tokens: &[i32]) {
        self.cached_units
            .extend(tokens.iter().copied().map(CachedPrefixUnit::Token));
    }

    /// Returns the number of [`CachedPrefixUnit`]s currently cached on `seq_id = 0`.
    pub fn primary_len(&self) -> usize {
        self.cached_units.len()
    }

    /// Returns the total KV cells currently occupied on `seq_id = 0`.
    pub fn primary_cells(&self) -> usize {
        Self::units_total_tokens(&self.cached_units)
    }

    /// Returns the total `llama_pos` (`n_past`) currently occupied on `seq_id = 0`.
    pub fn primary_n_pos(&self) -> i32 {
        Self::units_total_pos(&self.cached_units)
    }

    /// Returns the expected `llama_memory_seq_pos_max(0)` value matching [`Self::primary_n_pos`]
    /// (`-1` when empty, otherwise `primary_n_pos - 1`).
    pub fn expected_primary_pos_max(&self) -> i32 {
        let total_pos = self.primary_n_pos();
        if total_pos <= 0 { -1 } else { total_pos - 1 }
    }
}
