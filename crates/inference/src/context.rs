//! Context-window budgeting, sliding-window history trimming, and dynamic `n_ctx` sizing for
//! embedded GGUF inference.

use anyhow::Result;
use protocol::{
    CONTEXT_LENGTH_MAX, CONTEXT_LENGTH_MIN, ChatMessage, ContextUsage, MAX_OUTPUT_TOKENS_MIN,
    PythonToolCall, Role, TOOL_RESPONSE_CLOSE_TAG, TOOL_RESPONSE_OPEN_TAG,
};

/// Result of fitting a conversation into a [`ContextWindow`] via [`ContextWindow::select_window`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContextSelection<T> {
    /// Rendered payload returned by the caller's render closure for the chosen message window.
    pub rendered: T,
    /// Exact tokenized prompt length of the selected window.
    pub prompt_tokens: u32,
    /// Number of leading messages omitted from the inference prompt (storage remains untouched).
    pub omitted_messages: u32,
}

/// Effective context-window budget derived from configured settings and the loaded weights'
/// training context ceiling (`n_ctx_train`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ContextWindow {
    /// Effective working context window (`min(configured, weights_context_limit)`).
    pub context_limit: u32,
    /// Loaded weights' trained maximum context ceiling (`n_ctx_train.max(512)`).
    pub weights_context_limit: u32,
    /// Output tokens reserved when deciding whether earlier conversation turns must be omitted.
    pub reserved_output: u32,
    /// Target prompt token budget (`context_limit - reserved_output`) before history trimming.
    pub prompt_budget: u32,
}

impl ContextWindow {
    /// Resolves effective context limits and prompt/output budgets from user settings and the
    /// loaded weights' trained context ceiling (`weights_train_ctx`).
    pub fn resolve(
        configured_context_length: u32,
        weights_train_ctx: u32,
        max_output_tokens: Option<u32>,
    ) -> Self {
        let weights_context_limit = weights_train_ctx.max(CONTEXT_LENGTH_MIN);
        let context_limit = configured_context_length
            .clamp(CONTEXT_LENGTH_MIN, CONTEXT_LENGTH_MAX)
            .min(weights_context_limit)
            .max(CONTEXT_LENGTH_MIN);
        let half_ctx = context_limit / 2;
        let reserved_output = match max_output_tokens {
            Some(cap) => cap.min(half_ctx).max(MAX_OUTPUT_TOKENS_MIN),
            None => (context_limit / 4)
                .clamp(MAX_OUTPUT_TOKENS_MIN, 4_096)
                .min(half_ctx)
                .max(MAX_OUTPUT_TOKENS_MIN),
        };
        let prompt_budget = context_limit.saturating_sub(reserved_output);
        Self {
            context_limit,
            weights_context_limit,
            reserved_output,
            prompt_budget,
        }
    }

    /// Selects the longest suffix of `messages` that fits within [`Self::prompt_budget`],
    /// binary-searching clean user-turn boundaries without breaking an active Python tool chain.
    ///
    /// When even the latest active turn exceeds [`Self::prompt_budget`], allows it as long as at
    /// least [`MAX_OUTPUT_TOKENS_MIN`] tokens remain inside [`Self::context_limit`].
    ///
    /// # Errors
    /// Returns an error if `messages` is empty, if `render` returns an error, or if even the
    /// active latest turn exceeds `context_limit - 128` tokens.
    pub fn select_window<T, F>(
        &self,
        messages: &[ChatMessage],
        mut render: F,
    ) -> Result<ContextSelection<T>>
    where
        F: FnMut(&[ChatMessage]) -> Result<(T, u32)>,
    {
        if messages.is_empty() {
            anyhow::bail!("cannot build context window for empty conversation");
        }

        // Fast path: keep the full history when it already fits inside the prompt budget.
        let (full_rendered, full_tokens) = render(messages)?;
        if full_tokens <= self.prompt_budget {
            return Ok(ContextSelection {
                rendered: full_rendered,
                prompt_tokens: full_tokens,
                omitted_messages: 0,
            });
        }

        // Binary-search clean turn boundaries for the earliest start index fitting prompt_budget.
        let candidates = trim_candidates(messages);
        let mut best: Option<(usize, T, u32)> = None;
        let mut smallest_tail: Option<(usize, T, u32)> = None;

        if !candidates.is_empty() {
            let mut lo = 0usize;
            let mut hi = candidates.len();
            while lo < hi {
                let mid = lo + (hi - lo) / 2;
                let start_idx = candidates[mid];
                let (rendered, tokens) = render(&messages[start_idx..])?;
                if tokens <= self.prompt_budget {
                    best = Some((start_idx, rendered, tokens));
                    hi = mid;
                } else {
                    if mid + 1 == candidates.len() {
                        smallest_tail = Some((start_idx, rendered, tokens));
                    }
                    lo = mid + 1;
                }
            }
        }

        if let Some((start_idx, rendered, prompt_tokens)) = best {
            return Ok(ContextSelection {
                rendered,
                prompt_tokens,
                omitted_messages: u32::try_from(start_idx).unwrap_or(u32::MAX),
            });
        }

        // Extreme single-turn overflow: keep the latest turn alone if at least 128 output tokens
        // remain inside `context_limit`, otherwise return an actionable error with exact counts.
        let (tail_start, tail_rendered, tail_tokens) = if let Some(tail) = smallest_tail {
            tail
        } else if let Some(&last_start) = candidates.last() {
            let (rendered, tokens) = render(&messages[last_start..])?;
            (last_start, rendered, tokens)
        } else {
            (0, full_rendered, full_tokens)
        };

        let max_prompt_tokens = self.context_limit.saturating_sub(MAX_OUTPUT_TOKENS_MIN);
        if tail_tokens <= max_prompt_tokens {
            return Ok(ContextSelection {
                rendered: tail_rendered,
                prompt_tokens: tail_tokens,
                omitted_messages: u32::try_from(tail_start).unwrap_or(u32::MAX),
            });
        }

        if self.context_limit < self.weights_context_limit {
            anyhow::bail!(
                "Message is too long for the current context limit ({tail_tokens} tokens; limit is {}, weights support up to {}). Increase Context length in Settings or shorten the message.",
                self.context_limit,
                self.weights_context_limit
            );
        }
        anyhow::bail!(
            "Message is too long for the loaded weights' context limit ({tail_tokens} tokens; limit is {}, max supported is {}). Shorten the message or switch to weights with a larger context window.",
            self.context_limit,
            self.weights_context_limit
        );
    }

    /// Computes the dynamic `n_ctx` allocation for `llama.cpp`, growing in 256-token increments
    /// when a finite output cap is configured or allocating the full effective window for `Max`.
    pub fn allocation_ctx(&self, prompt_tokens: u32, max_output_tokens: Option<u32>) -> u32 {
        let Some(cap) = max_output_tokens else {
            return self.context_limit;
        };
        let needed = prompt_tokens.saturating_add(cap);
        let aligned = align_up(needed, 256);
        let min_needed = prompt_tokens.saturating_add(1).min(self.context_limit);
        aligned
            .clamp(CONTEXT_LENGTH_MIN, self.context_limit)
            .max(min_needed)
    }

    /// Returns a safe `n_batch` size bounded by `alloc_ctx` (`min(512, alloc_ctx)`).
    pub fn batch_size(alloc_ctx: u32) -> u32 {
        alloc_ctx.clamp(1, 512)
    }

    /// Builds a [`ContextUsage`] telemetry payload for the active generation turn.
    pub fn usage(
        &self,
        prompt_tokens: u32,
        output_tokens: u32,
        omitted_messages: u32,
        hit_output_limit: bool,
    ) -> ContextUsage {
        ContextUsage {
            prompt_tokens,
            output_tokens,
            context_limit: self.context_limit,
            weights_context_limit: self.weights_context_limit,
            omitted_messages,
            hit_output_limit,
        }
    }
}

/// Collects candidate slice start indices (`> 0`) for sliding-window trimming.
///
/// Prefers real `Role::User` boundaries (excluding active `<tool_response>` turns) up to the
/// start of the active trailing turn so a Python `<tool_call>` + `<tool_response>` exchange stays
/// bound to its triggering user prompt. Falls back to `1..messages.len()` only for stateless
/// payloads containing no user turn boundaries.
fn trim_candidates(messages: &[ChatMessage]) -> Vec<usize> {
    let user_starts: Vec<usize> = messages
        .iter()
        .enumerate()
        .filter_map(|(idx, msg)| {
            (msg.role == Role::User && !is_active_tool_response(messages, idx)).then_some(idx)
        })
        .collect();

    if let Some(&active_start) = user_starts.last() {
        return user_starts
            .into_iter()
            .filter(|&idx| idx > 0 && idx <= active_start)
            .collect();
    }

    (1..messages.len()).collect()
}

/// Returns `true` when `messages[idx]` is a `<tool_response>` turn paired with an immediately
/// preceding assistant `<tool_call>` message.
fn is_active_tool_response(messages: &[ChatMessage], idx: usize) -> bool {
    if idx == 0 || messages[idx].role != Role::User {
        return false;
    }
    let prev = &messages[idx - 1];
    if prev.role != Role::Assistant {
        return false;
    }
    let trimmed = messages[idx].content.trim();
    trimmed.starts_with(TOOL_RESPONSE_OPEN_TAG)
        && trimmed.ends_with(TOOL_RESPONSE_CLOSE_TAG)
        && PythonToolCall::find_first(&prev.content).is_some()
}

/// Rounds `value` up to the next multiple of `step` without overflowing `u32`.
fn align_up(value: u32, step: u32) -> u32 {
    if step <= 1 {
        return value;
    }
    let rem = value % step;
    if rem == 0 {
        value
    } else {
        value.saturating_add(step - rem)
    }
}
