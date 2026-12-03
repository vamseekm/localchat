use futures::channel::mpsc::UnboundedSender;
use protocol::{StreamEvent, sse::decode_sse_data_line};

/// Incrementally splits arbitrary UTF-8 chunks into SSE [`StreamEvent`] items.
#[derive(Default)]
pub struct SseChunkParser {
    buffer: String,
}

impl SseChunkParser {
    /// Appends a UTF-8 `chunk`, splits complete newline-delimited SSE lines, and decodes each
    /// non-empty `data:` line into `Ok(StreamEvent)` or a parse `Err(String)`.
    pub fn push_str(&mut self, chunk: &str) -> Vec<Result<StreamEvent, String>> {
        self.buffer.push_str(chunk);
        let mut events = Vec::new();
        while let Some(pos) = self.buffer.find('\n') {
            let line = self.buffer[..pos].trim_end_matches('\r').to_string();
            self.buffer.drain(..=pos);
            match decode_sse_data_line(&line) {
                Ok(Some(event)) => events.push(Ok(event)),
                Ok(None) => {}
                Err(err) => events.push(Err(err)),
            }
        }
        events
    }

    /// Decodes any trailing partial line remaining in the buffer when the HTTP body stream closes,
    /// returning `Err(String)` if the final `data:` payload contains invalid JSON.
    pub fn finish(&mut self) -> Vec<Result<StreamEvent, String>> {
        if self.buffer.trim().is_empty() {
            self.buffer.clear();
            return Vec::new();
        }
        let line = std::mem::take(&mut self.buffer);
        match decode_sse_data_line(line.trim_end_matches('\r')) {
            Ok(Some(event)) => vec![Ok(event)],
            Ok(None) => Vec::new(),
            Err(err) => vec![Err(err)],
        }
    }
}

/// Builds a request URL from `base_url` and `path`, returning a root-relative path with a leading
/// slash for same-origin browser requests when `base_url` is empty so nested page routes resolve
/// API calls against `/api/*`.
pub fn endpoint_url(base_url: &str, path: &str) -> String {
    let trimmed = base_url.trim_end_matches('/');
    let normalized = path.trim_start_matches('/');
    if trimmed.is_empty() {
        format!("/{normalized}")
    } else {
        format!("{trimmed}/{normalized}")
    }
}

/// Decodes raw UTF-8 SSE chunk bytes via `parser` and forwards events to `tx`.
///
/// Returns `false` when the stream should terminate because a `Done` or `Error` frame arrived, a
/// frame failed to parse, or the receiver was dropped.
pub(super) fn forward_sse_bytes(
    parser: &mut SseChunkParser,
    bytes: &[u8],
    tx: &UnboundedSender<StreamEvent>,
) -> bool {
    let text = String::from_utf8_lossy(bytes);
    for parsed in parser.push_str(&text) {
        match parsed {
            Ok(event) => {
                let is_done = matches!(event, StreamEvent::Done | StreamEvent::Error(_));
                if tx.unbounded_send(event).is_err() || is_done {
                    return false;
                }
            }
            Err(err) => {
                let _ = tx.unbounded_send(StreamEvent::Error(err));
                return false;
            }
        }
    }
    true
}

/// Flushes any trailing unterminated SSE frame remaining in `parser` after EOF and sends it to `tx`.
pub(super) fn flush_sse_tail(parser: &mut SseChunkParser, tx: &UnboundedSender<StreamEvent>) {
    for parsed in parser.finish() {
        match parsed {
            Ok(event) => {
                let _ = tx.unbounded_send(event);
            }
            Err(err) => {
                let _ = tx.unbounded_send(StreamEvent::Error(err));
            }
        }
    }
}
