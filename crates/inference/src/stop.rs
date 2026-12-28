//! Incremental visible-text stop-sequence matcher with minimal prefix holdback.

/// Matches caller-supplied stop sequences against streamed visible text while buffering only the
/// longest trailing UTF-8 suffix that could complete a stop sequence.
#[derive(Debug, Default)]
pub(crate) struct StopSequenceFilter {
    stops: Vec<String>,
    max_stop_bytes: usize,
    buffer: String,
    stopped: bool,
}

impl StopSequenceFilter {
    /// Creates a new filter for `stop_sequences`, ignoring any empty entries.
    pub(crate) fn new(stop_sequences: Vec<String>) -> Self {
        let stops: Vec<String> = stop_sequences
            .into_iter()
            .filter(|stop| !stop.is_empty())
            .collect();
        let max_stop_bytes = stops.iter().map(String::len).max().unwrap_or(0);
        Self {
            stops,
            max_stop_bytes,
            buffer: String::new(),
            stopped: false,
        }
    }

    /// Feeds `text` into the stop matcher and returns `(emitted_visible_text, hit_stop)`.
    ///
    /// When `is_final` is `true` and no stop sequence matched, any held trailing prefix flushes
    /// verbatim so no visible characters are lost at end-of-generation.
    pub(crate) fn push(&mut self, text: &str, is_final: bool) -> (String, bool) {
        if self.stopped {
            return (String::new(), true);
        }
        if self.stops.is_empty() {
            return (text.to_string(), false);
        }

        self.buffer.push_str(text);

        // Stop at the earliest matching stop sequence across all configured stops.
        let mut earliest: Option<usize> = None;
        for stop in &self.stops {
            if let Some(idx) = self.buffer.find(stop.as_str()) {
                earliest = Some(earliest.map_or(idx, |best| best.min(idx)));
            }
        }
        if let Some(idx) = earliest {
            let emitted = self.buffer[..idx].to_string();
            self.buffer.clear();
            self.stopped = true;
            return (emitted, true);
        }

        if is_final {
            return (std::mem::take(&mut self.buffer), false);
        }

        // Hold back only the longest valid UTF-8 suffix that is a proper prefix of a stop.
        let hold_bytes = longest_prefix_suffix_len(&self.buffer, &self.stops, self.max_stop_bytes);
        let emit_bytes = self.buffer.len() - hold_bytes;
        if emit_bytes == 0 {
            return (String::new(), false);
        }
        let emitted = self.buffer[..emit_bytes].to_string();
        self.buffer.drain(..emit_bytes);
        (emitted, false)
    }
}

/// Returns the byte length of the longest trailing UTF-8 suffix of `text` that is a prefix of any
/// stop sequence in `stops` (strictly shorter than `max_stop_bytes`).
fn longest_prefix_suffix_len(text: &str, stops: &[String], max_stop_bytes: usize) -> usize {
    let max_hold = text.len().min(max_stop_bytes.saturating_sub(1));
    if max_hold == 0 {
        return 0;
    }
    let start_scan = text.ceil_char_boundary(text.len() - max_hold);
    for (rel, _) in text[start_scan..].char_indices() {
        let suffix = &text[start_scan + rel..];
        if stops.iter().any(|stop| stop.starts_with(suffix)) {
            return suffix.len();
        }
    }
    0
}
