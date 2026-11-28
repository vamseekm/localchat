use std::convert::Infallible;
use std::sync::Arc;

use axum::{
    Json,
    extract::State,
    http::StatusCode,
    response::{
        IntoResponse, Response,
        sse::{Event, KeepAlive, Sse},
    },
};
use futures::StreamExt;
use protocol::{ChatRequest, StreamEvent};

use crate::state::AppState;

/// Handles `POST /api/chat`, streaming [`StreamEvent`] Server-Sent Events from the embedded
/// in-process inference engine.
///
/// Dropping the SSE response on client disconnect drops the underlying channel receiver and
/// cancels token generation.
///
/// # Error responses
/// - Returns `400 Bad Request` if `req.messages` is empty.
/// - Returns a single SSE [`StreamEvent::Error`] frame if no weights are loaded, a load is in
///   progress, or the last load failed.
pub(crate) async fn handle(
    State(state): State<Arc<AppState>>,
    Json(req): Json<ChatRequest>,
) -> Response {
    if req.messages.is_empty() {
        return (StatusCode::BAD_REQUEST, "messages must not be empty").into_response();
    }

    match state.engine.stream_chat(req.messages) {
        Ok(rx) => {
            // Dropping this SSE stream on client disconnect drops `rx`, cancelling generation.
            let sse_stream = rx.map(|event| Ok::<Event, Infallible>(to_axum_event(&event)));
            Sse::new(sse_stream)
                .keep_alive(KeepAlive::default())
                .into_response()
        }
        Err(message) => single_error_sse(message).into_response(),
    }
}

/// Serializes `event` into an `axum` SSE [`Event`] data frame.
///
/// # Panics
/// Panics if `serde_json` fails to serialize [`StreamEvent`], which should be unreachable.
fn to_axum_event(event: &StreamEvent) -> Event {
    let payload = serde_json::to_string(event).expect("StreamEvent serialization cannot fail");
    Event::default().data(payload)
}

/// Builds a one-event SSE stream emitting a single [`StreamEvent::Error`] with `message`.
fn single_error_sse(
    message: String,
) -> Sse<impl futures::Stream<Item = Result<Event, Infallible>>> {
    let event = to_axum_event(&StreamEvent::Error(message));
    Sse::new(futures::stream::once(async move {
        Ok::<Event, Infallible>(event)
    }))
}
