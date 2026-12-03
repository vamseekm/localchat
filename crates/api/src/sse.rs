use std::convert::Infallible;

use axum::response::{
    IntoResponse, Response,
    sse::{Event, KeepAlive, Sse},
};
use protocol::StreamEvent;

/// Serializes `event` into an `axum` SSE [`Event`] data frame.
///
/// # Panics
/// Panics if `serde_json` fails to serialize [`StreamEvent`], which should be unreachable.
pub(crate) fn to_axum_event(event: &StreamEvent) -> Event {
    let payload = serde_json::to_string(event).expect("StreamEvent serialization cannot fail");
    Event::default().data(payload)
}

/// Wraps an SSE event stream with default keep-alive pings as an Axum [`Response`].
pub(crate) fn sse_response(
    stream: impl futures::Stream<Item = Result<Event, Infallible>> + Send + 'static,
) -> Response {
    Sse::new(stream)
        .keep_alive(KeepAlive::default())
        .into_response()
}

/// Builds a one-event SSE response emitting a single [`StreamEvent::Error`] with `message`.
pub(crate) fn single_error_sse(message: String) -> Response {
    let event = to_axum_event(&StreamEvent::Error(message));
    Sse::new(futures::stream::once(async move {
        Ok::<Event, Infallible>(event)
    }))
    .into_response()
}
