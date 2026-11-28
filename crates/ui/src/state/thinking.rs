/// Tail preview of an assistant thinking block capped to the last few visual lines.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThinkingPreview {
    /// Preview text to display (prefixed with `"… "` when earlier lines were omitted).
    pub text: String,
    /// `true` when earlier lines were omitted so expanding reveals the full thinking text.
    pub truncated: bool,
}

/// One soft-wrapped thinking line tagged with its source paragraph index.
struct WrappedLine {
    paragraph: usize,
    text: String,
}

/// Returns at most the last `max_lines` soft-wrapped lines of `thinking` using `max_chars_per_line`
/// as the per-line character budget, prefixing `"… "` when earlier lines are omitted.
pub fn thinking_tail_preview(
    thinking: &str,
    max_lines: usize,
    max_chars_per_line: usize,
) -> ThinkingPreview {
    let trimmed = thinking.trim();
    if trimmed.is_empty() || max_lines == 0 || max_chars_per_line == 0 {
        return ThinkingPreview {
            text: trimmed.to_string(),
            truncated: false,
        };
    }

    // Wrap each explicit line into named WrappedLine segments using Unicode char counts.
    let mut wrapped: Vec<WrappedLine> = Vec::new();
    for (paragraph, raw_line) in trimmed.lines().enumerate() {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        let mut current = String::new();
        let mut current_len = 0usize;

        for word in line.split_whitespace() {
            let word_len = word.chars().count();
            if word_len > max_chars_per_line {
                if !current.is_empty() {
                    wrapped.push(WrappedLine {
                        paragraph,
                        text: std::mem::take(&mut current),
                    });
                    current_len = 0;
                }
                let mut chunk = String::new();
                let mut chunk_len = 0usize;
                for ch in word.chars() {
                    if chunk_len == max_chars_per_line {
                        wrapped.push(WrappedLine {
                            paragraph,
                            text: std::mem::take(&mut chunk),
                        });
                        chunk_len = 0;
                    }
                    chunk.push(ch);
                    chunk_len += 1;
                }
                if !chunk.is_empty() {
                    current = chunk;
                    current_len = chunk_len;
                }
                continue;
            }

            if current.is_empty() {
                current.push_str(word);
                current_len = word_len;
            } else if current_len + 1 + word_len <= max_chars_per_line {
                current.push(' ');
                current.push_str(word);
                current_len += 1 + word_len;
            } else {
                wrapped.push(WrappedLine {
                    paragraph,
                    text: std::mem::take(&mut current),
                });
                current.push_str(word);
                current_len = word_len;
            }
        }
        if !current.is_empty() {
            wrapped.push(WrappedLine {
                paragraph,
                text: current,
            });
        }
    }

    if wrapped.len() <= max_lines {
        return ThinkingPreview {
            text: trimmed.to_string(),
            truncated: false,
        };
    }

    // Keep only the trailing `max_lines` wrapped segments, joining same-paragraph lines with spaces
    // so GPUI soft-wraps smoothly and preserving explicit paragraph breaks with `\n`.
    let tail = &wrapped[wrapped.len() - max_lines..];
    let mut out = String::from("… ");
    for (idx, line) in tail.iter().enumerate() {
        if idx > 0 {
            if tail[idx - 1].paragraph == line.paragraph {
                out.push(' ');
            } else {
                out.push('\n');
            }
        }
        out.push_str(&line.text);
    }

    ThinkingPreview {
        text: out,
        truncated: true,
    }
}
