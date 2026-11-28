use std::convert::Infallible;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};

use axum::{
    extract::{Path as AxumPath, State},
    response::{
        IntoResponse, Response,
        sse::{Event, KeepAlive, Sse},
    },
};
use futures::Stream;
use futures::channel::mpsc::UnboundedReceiver;
use protocol::{ChatMessage, Role, SendConversationMessageRequest, StoredMessage, StreamEvent};
use storage::{Storage, StorageError};

use crate::{
    http_error::map_storage_error,
    sse::{single_error_sse, to_axum_event},
    state::AppState,
    validated_json::ValidatedJson,
};

type SaveFuture = Pin<Box<dyn Future<Output = Result<StoredMessage, StorageError>> + Send + 'static>>;

/// Handles `POST /api/conversations/{id}/messages`, persisting the user prompt, loading the saved
/// history and generation settings, and streaming assistant [`StreamEvent`] SSE frames while
/// saving the complete or stopped reply back to SQLite.
///
/// # Error responses
/// - `400 Bad Request` if `garde` validation rejects `req` (for example, blank `content`).
/// - `404 Not Found` if conversation `id` does not exist.
/// - Single SSE [`StreamEvent::Error`] frame if inference weights are not ready.
pub(crate) async fn handle(
    State(state): State<Arc<AppState>>,
    AxumPath(id): AxumPath<String>,
    ValidatedJson(req): ValidatedJson<SendConversationMessageRequest>,
) -> Response {
    // Load current settings so sampling defaults and active weight ID stay consistent for this turn.
    let settings = match state.storage.get_settings().await {
        Ok(settings) => settings,
        Err(err) => return map_storage_error(err),
    };

    // Save the user message before inference starts so the prompt is preserved even if generation
    // fails or no weights are loaded.
    if let Err(err) = state
        .storage
        .append_message(
            &id,
            Role::User,
            &req.content,
            None,
            settings.active_weight_id.as_deref(),
        )
        .await
    {
        return map_storage_error(err);
    }

    // Reload the full saved conversation as the single source of truth for weights context.
    let conversation = match state.storage.get_conversation(&id).await {
        Ok(conv) => conv,
        Err(err) => return map_storage_error(err),
    };
    let messages: Vec<ChatMessage> = conversation
        .messages
        .into_iter()
        .map(|msg| ChatMessage {
            role: msg.role,
            content: msg.content,
        })
        .collect();

    // Start streaming and wrap the receiver so complete or stopped non-empty replies save once.
    let weights_name = state
        .active_weights_name()
        .unwrap_or_else(|| state.engine.status().weights_name);
    match state.engine.stream_chat(messages, settings.generation_params()) {
        Ok(rx) => {
            let stream = PersistingStream {
                rx,
                storage: Arc::clone(&state.storage),
                conversation_id: id,
                weights_name,
                weight_id: settings.active_weight_id,
                persist: PersistState::Buffering(String::new()),
            };
            Sse::new(stream)
                .keep_alive(KeepAlive::default())
                .into_response()
        }
        Err(message) => single_error_sse(message).into_response(),
    }
}

/// Discriminated persistence lifecycle for [`PersistingStream`] ensuring at-most-once writes.
enum PersistState {
    Buffering(String),
    Flushing {
        pending_event: Option<StreamEvent>,
        save: SaveFuture,
    },
    Done,
}

/// SSE stream wrapper that forwards [`StreamEvent`] items while persisting the assistant reply
/// once on normal completion, error, stream end, or early client disconnect when non-empty.
struct PersistingStream {
    rx: UnboundedReceiver<StreamEvent>,
    storage: Arc<Storage>,
    conversation_id: String,
    weights_name: String,
    weight_id: Option<String>,
    persist: PersistState,
}

impl PersistingStream {
    /// Transitions from [`PersistState::Buffering`] to [`PersistState::Flushing`] or
    /// [`PersistState::Done`], spawning one uncancellable async SQLite write when text is non-empty.
    fn begin_persist(&mut self, pending_event: Option<StreamEvent>) -> bool {
        let buffered = match std::mem::replace(&mut self.persist, PersistState::Done) {
            PersistState::Buffering(text) => text,
            other => {
                self.persist = other;
                return false;
            }
        };
        if buffered.trim().is_empty() {
            return false;
        }
        let save = self.storage.spawn_append_message(
            self.conversation_id.clone(),
            Role::Assistant,
            buffered,
            Some(self.weights_name.clone()),
            self.weight_id.clone(),
        );
        self.persist = PersistState::Flushing {
            pending_event,
            save,
        };
        true
    }

    /// Polls an active [`PersistState::Flushing`] write, transitioning to [`PersistState::Done`]
    /// and emitting any buffered terminal event once the SQLite write finishes.
    fn poll_flushing(&mut self, cx: &mut Context<'_>) -> Option<Poll<Option<Result<Event, Infallible>>>> {
        let PersistState::Flushing { save, .. } = &mut self.persist else {
            return None;
        };
        if save.as_mut().poll(cx).is_pending() {
            return Some(Poll::Pending);
        }
        let PersistState::Flushing { pending_event, .. } =
            std::mem::replace(&mut self.persist, PersistState::Done)
        else {
            unreachable!("checked Flushing variant above");
        };
        let item = pending_event.map(|event| Ok(to_axum_event(&event)));
        Some(Poll::Ready(item))
    }
}

impl Stream for PersistingStream {
    type Item = Result<Event, Infallible>;

    /// Polls the next inference [`StreamEvent`], buffers token chunks, and awaits async SQLite
    /// persistence before emitting terminal `Done` or `Error` events.
    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let this = self.get_mut();

        // Finish any in-flight SQLite save before delivering the buffered terminal SSE frame.
        if let Some(poll) = this.poll_flushing(cx) {
            return poll;
        }

        match Pin::new(&mut this.rx).poll_next(cx) {
            Poll::Ready(Some(event)) => match &event {
                StreamEvent::Token(chunk) => {
                    if let PersistState::Buffering(acc) = &mut this.persist {
                        acc.push_str(chunk);
                    }
                    Poll::Ready(Some(Ok(to_axum_event(&event))))
                }
                StreamEvent::Done | StreamEvent::Error(_) => {
                    if this.begin_persist(Some(event.clone()))
                        && let Some(poll) = this.poll_flushing(cx)
                    {
                        return poll;
                    }
                    Poll::Ready(Some(Ok(to_axum_event(&event))))
                }
            },
            Poll::Ready(None) => {
                // Flush any remaining accumulated text if the engine closes without a Done event.
                if this.begin_persist(None)
                    && let Some(poll) = this.poll_flushing(cx)
                {
                    return poll;
                }
                Poll::Ready(None)
            }
            Poll::Pending => Poll::Pending,
        }
    }
}

impl Drop for PersistingStream {
    /// Spawns persistence of any partial assistant tokens when the client disconnects early.
    fn drop(&mut self) {
        let _ = self.begin_persist(None);
    }
}
