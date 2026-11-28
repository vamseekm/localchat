/// Buffers incomplete trailing UTF-8 byte sequences across token boundaries.
#[derive(Default)]
pub(crate) struct Utf8StreamDecoder {
    pending: Vec<u8>,
}

impl Utf8StreamDecoder {
    /// Appends raw token `bytes` and emits any complete valid UTF-8 prefix, buffering incomplete
    /// trailing multi-byte sequences until subsequent tokens arrive.
    ///
    /// Invalid byte sequences are replaced with `U+FFFD` so streaming continues without errors.
    /// Returns `None` when no complete characters are ready yet.
    pub(crate) fn push(&mut self, bytes: &[u8]) -> Option<String> {
        self.pending.extend_from_slice(bytes);
        let mut emitted = String::new();
        loop {
            match std::str::from_utf8(&self.pending) {
                Ok(valid) => {
                    emitted.push_str(valid);
                    self.pending.clear();
                    break;
                }
                Err(err) => {
                    // Drain any valid UTF-8 prefix immediately before inspecting the failing tail.
                    let valid_up_to = err.valid_up_to();
                    if valid_up_to > 0 {
                        let valid = std::str::from_utf8(&self.pending[..valid_up_to])
                            .expect("valid UTF-8 prefix");
                        emitted.push_str(valid);
                        self.pending.drain(..valid_up_to);
                    }
                    // Replace truly invalid bytes with U+FFFD, or wait for more bytes on split sequences.
                    match err.error_len() {
                        Some(invalid_len) => {
                            emitted.push('\u{FFFD}');
                            self.pending.drain(..invalid_len);
                        }
                        None => break,
                    }
                }
            }
        }
        (!emitted.is_empty()).then_some(emitted)
    }

    /// Flushes any remaining buffered bytes at end-of-stream using lossy UTF-8 decoding.
    ///
    /// Returns `None` when no trailing bytes remain.
    pub(crate) fn finish(&mut self) -> Option<String> {
        if self.pending.is_empty() {
            return None;
        }
        let lossy = String::from_utf8_lossy(&self.pending).into_owned();
        self.pending.clear();
        Some(lossy)
    }
}
