use crate::chat::StreamEvent;

/// Decodes one line from a `localchat` SSE stream into an optional [`StreamEvent`].
///
/// Blank lines, SSE comments (`:`-prefixed), non-`data:` fields, and empty `data:` payloads return
/// `Ok(None)`.
///
/// # Errors
/// Returns an error string if a non-empty `data:` payload is not valid JSON for [`StreamEvent`].
pub fn decode_sse_data_line(line: &str) -> Result<Option<StreamEvent>, String> {
    // Skip blank heartbeat lines, SSE comments, and non-data fields.
    let trimmed = line.trim();
    if trimmed.is_empty() || trimmed.starts_with(':') {
        return Ok(None);
    }
    let Some(payload) = trimmed.strip_prefix("data:") else {
        return Ok(None);
    };
    let payload = payload.trim();
    if payload.is_empty() {
        return Ok(None);
    }
    // Decode the JSON payload into a typed StreamEvent.
    serde_json::from_str(payload)
        .map(Some)
        .map_err(|err| format!("invalid stream event JSON: {err}"))
}
