use protocol::{StreamEvent, sse::decode_sse_data_line};

/// Incrementally splits arbitrary UTF-8 chunks into SSE `StreamEvent` items.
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

/// Builds a request URL from `base_url` and `path`, returning a relative path without a leading
/// slash for same-origin browser requests when `base_url` is empty.
pub fn endpoint_url(base_url: &str, path: &str) -> String {
    let trimmed = base_url.trim_end_matches('/');
    if trimmed.is_empty() {
        path.trim_start_matches('/').to_string()
    } else {
        format!("{trimmed}{path}")
    }
}
