use std::convert::Infallible;
use std::sync::Arc;

use axum::{
    extract::State,
    response::{
        IntoResponse, Response,
        sse::{Event, KeepAlive, Sse},
    },
};
use futures::StreamExt;
use protocol::ChatRequest;

use crate::{
    sse::{single_error_sse, to_axum_event},
    state::AppState,
    validated_json::ValidatedJson,
};

/// Handles `POST /api/chat`, streaming [`protocol::StreamEvent`] Server-Sent Events from the
/// embedded in-process inference engine using current persisted generation defaults.
///
/// Dropping the SSE response on client disconnect drops the underlying channel receiver and
/// cancels token generation.
///
/// # Error responses
/// - Returns `400 Bad Request` if `garde` validation rejects `req` (for example, empty `messages`).
/// - Returns a single SSE [`protocol::StreamEvent::Error`] frame if no weights are loaded, a load
///   is in progress, or the last load failed.
pub(crate) async fn handle(
    State(state): State<Arc<AppState>>,
    ValidatedJson(req): ValidatedJson<ChatRequest>,
) -> Response {
    let params = state
        .storage
        .get_settings()
        .await
        .map(|settings| settings.generation_params())
        .unwrap_or_default();

    match state.engine.stream_chat(req.messages, params) {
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
