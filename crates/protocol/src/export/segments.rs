use crate::{
    mcp::{MCP_CALL_CLOSE_TAG, MCP_CALL_OPEN_TAG, McpCallRecord},
    sandbox::{PYTHON_RUN_CLOSE_TAG, PYTHON_RUN_OPEN_TAG, PythonRunRecord},
    thinking::{THINK_CLOSE_TAG, THINK_OPEN_TAG},
};

/// One ordered segment extracted from a stored assistant reply.
///
/// Mirrors the browser reply segment parser (`parseReplySegments`) so exported documents preserve
/// the exact chronological order of multi-step thinking blocks, Python sandbox runs, MCP tool
/// calls, and visible Markdown answers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReplySegment {
    Thinking(String),
    PythonRun(PythonRunRecord),
    McpCall(McpCallRecord),
    Answer(String),
}

#[derive(Clone, Copy)]
enum TagKind {
    Think,
    Python,
    Mcp,
}

impl ReplySegment {
    /// Splits `raw` assistant content into chronological [`ReplySegment`] items.
    ///
    /// Hides empty `<think></think>` blocks, preserves unclosed `<think>` and orphaned leading
    /// `</think>` reasoning, drops malformed or incomplete `<python_run>` and `<mcp_call>` transport
    /// blocks cleanly, and merges adjacent visible answer segments with a blank line.
    pub fn parse_all(raw: &str) -> Vec<Self> {
        let mut segments = Vec::new();
        let mut cursor = 0;

        // Handle prompt-injected thinking where the model emits `</think>` without `<think>`.
        let earliest_open = [
            raw.find(THINK_OPEN_TAG),
            raw.find(PYTHON_RUN_OPEN_TAG),
            raw.find(MCP_CALL_OPEN_TAG),
        ]
        .into_iter()
        .flatten()
        .min()
        .unwrap_or(usize::MAX);

        if let Some(first_close) = raw.find(THINK_CLOSE_TAG)
            && first_close < earliest_open
        {
            let thought = raw[..first_close].trim();
            if !thought.is_empty() {
                segments.push(Self::Thinking(thought.to_string()));
            }
            cursor = skip_leading_newlines(raw, first_close + THINK_CLOSE_TAG.len());
        }

        // Scan forward in chronological order across thinking, Python run, and MCP call tags.
        while cursor < raw.len() {
            let tail = &raw[cursor..];
            let next_tag = [
                tail.find(THINK_OPEN_TAG).map(|idx| (idx, TagKind::Think)),
                tail.find(PYTHON_RUN_OPEN_TAG)
                    .map(|idx| (idx, TagKind::Python)),
                tail.find(MCP_CALL_OPEN_TAG).map(|idx| (idx, TagKind::Mcp)),
            ]
            .into_iter()
            .flatten()
            .min_by_key(|(idx, _)| *idx);

            let Some((rel_start, kind)) = next_tag else {
                let kept = strip_trailing_tag_prefix(
                    tail,
                    &[THINK_OPEN_TAG, PYTHON_RUN_OPEN_TAG, MCP_CALL_OPEN_TAG],
                );
                let cleaned = kept.trim_start_matches(['\r', '\n']);
                if !cleaned.trim().is_empty() {
                    push_answer(&mut segments, cleaned);
                }
                break;
            };

            let tag_start = cursor + rel_start;
            let before = raw[cursor..tag_start].trim_end_matches(['\r', '\n']);
            if !before.trim().is_empty() {
                push_answer(&mut segments, before);
            }

            match kind {
                TagKind::Think => {
                    let body_start = tag_start + THINK_OPEN_TAG.len();
                    if let Some(close_rel) = raw[body_start..].find(THINK_CLOSE_TAG) {
                        let thought = raw[body_start..body_start + close_rel].trim();
                        if !thought.is_empty() {
                            segments.push(Self::Thinking(thought.to_string()));
                        }
                        cursor = skip_leading_newlines(
                            raw,
                            body_start + close_rel + THINK_CLOSE_TAG.len(),
                        );
                    } else {
                        let kept =
                            strip_trailing_tag_prefix(&raw[body_start..], &[THINK_CLOSE_TAG]);
                        let thought = kept.trim();
                        if !thought.is_empty() {
                            segments.push(Self::Thinking(thought.to_string()));
                        }
                        break;
                    }
                }
                TagKind::Python => {
                    let body_start = tag_start + PYTHON_RUN_OPEN_TAG.len();
                    let Some(close_rel) = raw[body_start..].find(PYTHON_RUN_CLOSE_TAG) else {
                        break;
                    };
                    if let Ok(record) = serde_json::from_str::<PythonRunRecord>(
                        &raw[body_start..body_start + close_rel],
                    ) {
                        segments.push(Self::PythonRun(record));
                    }
                    cursor = skip_leading_newlines(
                        raw,
                        body_start + close_rel + PYTHON_RUN_CLOSE_TAG.len(),
                    );
                }
                TagKind::Mcp => {
                    let body_start = tag_start + MCP_CALL_OPEN_TAG.len();
                    let Some(close_rel) = raw[body_start..].find(MCP_CALL_CLOSE_TAG) else {
                        break;
                    };
                    if let Ok(record) = serde_json::from_str::<McpCallRecord>(
                        &raw[body_start..body_start + close_rel],
                    ) {
                        segments.push(Self::McpCall(record));
                    }
                    cursor = skip_leading_newlines(
                        raw,
                        body_start + close_rel + MCP_CALL_CLOSE_TAG.len(),
                    );
                }
            }
        }

        segments
    }
}

/// Advances `index` past any `\r` or `\n` bytes in `raw`.
fn skip_leading_newlines(raw: &str, mut index: usize) -> usize {
    let bytes = raw.as_bytes();
    while index < bytes.len() && matches!(bytes[index], b'\r' | b'\n') {
        index += 1;
    }
    index
}

/// Appends visible answer text onto `segments`, merging adjacent answer segments cleanly with a
/// separating blank line.
fn push_answer(segments: &mut Vec<ReplySegment>, text: &str) {
    if text.trim().is_empty() {
        return;
    }
    if let Some(ReplySegment::Answer(last)) = segments.last_mut() {
        let prefix = last.trim_end_matches(['\r', '\n']).to_string();
        let suffix = text.trim_start_matches(['\r', '\n']);
        last.clear();
        last.push_str(&prefix);
        if !prefix.is_empty() && !suffix.is_empty() {
            last.push_str("\n\n");
        }
        last.push_str(suffix);
    } else {
        segments.push(ReplySegment::Answer(text.to_string()));
    }
}

/// Strips the longest trailing partial prefix of any ASCII transport tag in `tags`.
fn strip_trailing_tag_prefix<'a>(text: &'a str, tags: &[&str]) -> &'a str {
    let mut best = 0;
    for tag in tags {
        let limit = text.len().min(tag.len().saturating_sub(1));
        for len in (best + 1..=limit).rev() {
            if text.ends_with(&tag[..len]) {
                best = len;
                break;
            }
        }
    }
    if best > 0 {
        &text[..text.len() - best]
    } else {
        text
    }
}
