use std::convert::Infallible;

use axum::response::sse::{Event, Sse};
use protocol::StreamEvent;

/// Serializes `event` into an `axum` SSE [`Event`] data frame.
///
/// # Panics
/// Panics if `serde_json` fails to serialize [`StreamEvent`], which should be unreachable.
pub(crate) fn to_axum_event(event: &StreamEvent) -> Event {
    let payload = serde_json::to_string(event).expect("StreamEvent serialization cannot fail");
    Event::default().data(payload)
}

/// Builds a one-event SSE stream emitting a single [`StreamEvent::Error`] with `message`.
pub(crate) fn single_error_sse(
    message: String,
) -> Sse<impl futures::Stream<Item = Result<Event, Infallible>>> {
    let event = to_axum_event(&StreamEvent::Error(message));
    Sse::new(futures::stream::once(async move {
        Ok::<Event, Infallible>(event)
    }))
}
