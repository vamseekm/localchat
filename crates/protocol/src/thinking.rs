//! Parser for assistant replies containing optional `<think>...</think>` reasoning blocks.

/// Canonical opening tag emitted before assistant thinking text.
pub const THINK_OPEN_TAG: &str = "<think>";

/// Canonical closing tag emitted after assistant thinking text.
pub const THINK_CLOSE_TAG: &str = "</think>";

/// Parsed view of an assistant reply separating optional `<think>...</think>` reasoning text
/// from the visible final answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedMessage {
    /// Non-empty trimmed reasoning text, or `None` when absent or empty (`<think>\n\n</think>`).
    pub thinking: Option<String>,
    /// Visible final answer text outside `<think>...</think>`.
    pub answer: String,
    /// `true` while an opening `<think>` block has not yet received its closing `</think>` tag.
    pub thinking_open: bool,
}

impl ParsedMessage {
    /// Parses `raw` assistant text (complete or mid-stream) into optional thinking text, visible
    /// answer text, and whether a `<think>` block is still open.
    pub fn parse(raw: &str) -> Self {
        // Case 1: Explicit opening <think> tag present (closed or still streaming).
        if let Some((before, after_open)) = raw.split_once(THINK_OPEN_TAG) {
            if let Some((inner, after_close)) = after_open.split_once(THINK_CLOSE_TAG) {
                return Self {
                    thinking: trim_non_empty(inner),
                    answer: combine_answer(before, after_close),
                    thinking_open: false,
                };
            }

            let without_partial = strip_trailing_tag_prefix(after_open, THINK_CLOSE_TAG);
            return Self {
                thinking: trim_non_empty(without_partial),
                answer: before.trim().to_string(),
                thinking_open: true,
            };
        }

        // Case 2: Orphaned closing </think> tag without a leading <think> tag.
        if let Some((before, after_close)) = raw.split_once(THINK_CLOSE_TAG) {
            return Self {
                thinking: trim_non_empty(before),
                answer: after_close.trim_start_matches(['\r', '\n']).to_string(),
                thinking_open: false,
            };
        }

        // Case 3: Partial opening <think> tag prefix while streaming the first few characters.
        let trimmed = raw.trim_start();
        if !trimmed.is_empty() && THINK_OPEN_TAG.starts_with(trimmed) {
            return Self {
                thinking: None,
                answer: String::new(),
                thinking_open: true,
            };
        }

        // Case 4: Plain reply without thinking tags.
        Self {
            thinking: None,
            answer: raw.to_string(),
            thinking_open: false,
        }
    }

    /// Removes every `<think>...</think>` block, leading orphaned `</think>`, and trailing
    /// unclosed `<think>` section from `raw`, returning only the visible answer text suitable for
    /// feeding prior multi-pass assistant turns back into weights chat history.
    pub fn strip_thinking(raw: &str) -> String {
        if !raw.contains(THINK_OPEN_TAG) && !raw.contains(THINK_CLOSE_TAG) {
            let trimmed = raw.trim_start();
            if !trimmed.is_empty() && THINK_OPEN_TAG.starts_with(trimmed) {
                return String::new();
            }
            return raw.to_string();
        }

        // Drop any orphaned leading reasoning ending at `</think>` before the first `<think>`.
        let mut rest = raw;
        let first_open = rest.find(THINK_OPEN_TAG);
        if let Some(first_close) = rest.find(THINK_CLOSE_TAG)
            && first_open.is_none_or(|open| first_close < open)
        {
            rest = rest[first_close + THINK_CLOSE_TAG.len()..].trim_start_matches(['\r', '\n']);
        }

        // Loop across all `<think>...</think>` blocks and drop any unclosed trailing `<think>`.
        let mut answer = String::new();
        while let Some((before, after_open)) = rest.split_once(THINK_OPEN_TAG) {
            append_answer_segment(&mut answer, before, true);
            let Some((_, after_close)) = after_open.split_once(THINK_CLOSE_TAG) else {
                return answer;
            };
            rest = after_close;
        }
        append_answer_segment(&mut answer, rest, false);

        if answer.contains(THINK_CLOSE_TAG) {
            answer = answer.replace(THINK_CLOSE_TAG, "");
        }
        answer
    }

    /// Counts whitespace-separated words in `self.thinking`, returning `0` when absent.
    pub fn thinking_word_count(&self) -> usize {
        self.thinking
            .as_deref()
            .map_or(0, |text| text.split_whitespace().count())
    }
}

/// Trims `text` and returns `None` when empty or whitespace-only.
fn trim_non_empty(text: &str) -> Option<String> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

/// Joins any text before `<think>` and after `</think>`, stripping separating newlines after the
/// closing tag when `<think>` starts the reply.
fn combine_answer(before: &str, after_close: &str) -> String {
    let cleaned_after = after_close.trim_start_matches(['\r', '\n']);
    let cleaned_before = before.trim_end_matches(['\r', '\n']);
    if cleaned_before.trim().is_empty() {
        return cleaned_after.to_string();
    }
    if cleaned_after.is_empty() {
        return cleaned_before.to_string();
    }
    format!("{cleaned_before}\n\n{cleaned_after}")
}

/// Appends a visible answer segment onto `answer`, stripping separating newlines between adjacent
/// segments while keeping non-empty text separated by a blank line.
fn append_answer_segment(answer: &mut String, segment: &str, trim_trailing_newlines: bool) {
    let mut cleaned = segment.trim_start_matches(['\r', '\n']);
    if trim_trailing_newlines {
        cleaned = cleaned.trim_end_matches(['\r', '\n']);
    }
    if cleaned.trim().is_empty() {
        return;
    }
    if answer.is_empty() {
        answer.push_str(cleaned);
    } else {
        let prefix = answer.trim_end_matches(['\r', '\n']).to_string();
        answer.clear();
        answer.push_str(&prefix);
        answer.push_str("\n\n");
        answer.push_str(cleaned);
    }
}

/// Removes a trailing partial `tag` prefix (for example `"</thi"`) from `text` while streaming so
/// incomplete closing tags do not flicker inside the thinking display.
fn strip_trailing_tag_prefix<'a>(text: &'a str, tag: &str) -> &'a str {
    let max_len = text.len().min(tag.len().saturating_sub(1));
    for len in (1..=max_len).rev() {
        let prefix = &tag[..len];
        if let Some(stripped) = text.strip_suffix(prefix) {
            return stripped;
        }
    }
    text
}
