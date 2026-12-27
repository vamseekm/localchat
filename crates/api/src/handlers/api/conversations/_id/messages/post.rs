use std::convert::Infallible;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};

use axum::{
    extract::{Path as AxumPath, State},
    response::{Response, sse::Event},
};
use futures::Stream;
use protocol::{
    ChatMessage, Role, SendConversationMessageRequest, StoredMessage, StreamEvent, WebSource,
};
use storage::{Storage, StorageError};

use crate::{
    http_error::ApiError,
    sse::{single_error_sse, sse_response, to_axum_event},
    state::AppState,
    tool_loop::ChatEventStream,
    validated_json::ValidatedJson,
};

type SaveFuture =
    Pin<Box<dyn Future<Output = Result<StoredMessage, StorageError>> + Send + 'static>>;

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
) -> Result<Response, ApiError> {
    // Load current settings so sampling defaults and active weight ID stay consistent for this turn.
    let settings = state.storage.get_settings().await?;

    // Save the user message before inference starts so the prompt is preserved even if generation
    // fails or no weights are loaded.
    state
        .storage
        .append_message(
            &id,
            Role::User,
            &req.content,
            None,
            settings.active_weight_id.as_deref(),
        )
        .await?;

    // Reload the full saved conversation as the single source of truth for weights context.
    let conversation = state.storage.get_conversation(&id).await?;
    let messages: Vec<ChatMessage> = conversation
        .messages
        .into_iter()
        .map(|msg| ChatMessage {
            role: msg.role,
            content: msg.content,
        })
        .collect();

    // Hold a turn activity lease across optional idle auto-reload and the full SSE stream.
    let turn_guard = state.engine.acquire_activity_guard();
    if let Err(message) = state
        .ensure_weights_ready_for_chat(settings.active_weight_id.as_deref())
        .await
    {
        return Ok(single_error_sse(message));
    }

    // Start streaming and wrap the receiver so complete or stopped non-empty replies save once.
    let weights_name = state
        .active_weights_name()
        .unwrap_or_else(|| state.engine.status().weights_name);
    let response = match state.start_chat_stream(
        messages,
        settings.generation_params(),
        settings.enable_web_search,
        turn_guard,
    ) {
        Ok(rx) => sse_response(PersistingStream {
            rx: Some(rx),
            storage: Arc::clone(&state.storage),
            conversation_id: id,
            weights_name,
            weight_id: settings.active_weight_id,
            persist: PersistState::Buffering {
                text: String::new(),
                sources: Vec::new(),
            },
        }),
        Err(message) => single_error_sse(message),
    };
    Ok(response)
}

/// Discriminated persistence lifecycle for [`PersistingStream`] ensuring at-most-once writes.
enum PersistState {
    Buffering {
        text: String,
        sources: Vec<WebSource>,
    },
    Flushing {
        pending_event: Option<StreamEvent>,
        save: SaveFuture,
    },
    Done,
}

/// SSE stream wrapper that forwards [`StreamEvent`] items while persisting the assistant reply
/// once on normal completion, error, stream end, or early client disconnect when non-empty.
struct PersistingStream {
    rx: Option<ChatEventStream>,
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
        let (buffered, sources) = match std::mem::replace(&mut self.persist, PersistState::Done) {
            PersistState::Buffering { text, sources } => (text, sources),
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
            sources,
        );
        self.persist = PersistState::Flushing {
            pending_event,
            save,
        };
        true
    }

    /// Polls an active [`PersistState::Flushing`] write, transitioning to [`PersistState::Done`]
    /// and emitting any buffered terminal event once the SQLite write finishes.
    fn poll_flushing(
        &mut self,
        cx: &mut Context<'_>,
    ) -> Option<Poll<Option<Result<Event, Infallible>>>> {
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
    /// Starts persisting any buffered assistant text and polls the save once, or emits
    /// `pending_event` immediately when nothing needs persistence.
    fn flush_or_emit(
        &mut self,
        cx: &mut Context<'_>,
        pending_event: Option<StreamEvent>,
    ) -> Poll<Option<Result<Event, Infallible>>> {
        if self.begin_persist(pending_event.clone())
            && let Some(poll) = self.poll_flushing(cx)
        {
            return poll;
        }
        Poll::Ready(pending_event.map(|event| Ok(to_axum_event(&event))))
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

        let Some(rx) = this.rx.as_mut() else {
            return Poll::Ready(None);
        };

        match Pin::new(rx).poll_next(cx) {
            Poll::Ready(Some(StreamEvent::Token(chunk))) => {
                if let PersistState::Buffering { text, .. } = &mut this.persist {
                    text.push_str(&chunk);
                }
                Poll::Ready(Some(Ok(to_axum_event(&StreamEvent::Token(chunk)))))
            }
            Poll::Ready(Some(StreamEvent::ResearchStatus(status))) => Poll::Ready(Some(Ok(
                to_axum_event(&StreamEvent::ResearchStatus(status)),
            ))),
            Poll::Ready(Some(StreamEvent::Sources(sources))) => {
                if let PersistState::Buffering {
                    sources: saved_sources,
                    ..
                } = &mut this.persist
                {
                    *saved_sources = sources.clone();
                }
                Poll::Ready(Some(Ok(to_axum_event(&StreamEvent::Sources(sources)))))
            }
            Poll::Ready(Some(terminal)) => {
                // Drop the upstream GuardedStream immediately so the turn ActivityGuard releases
                // before the terminal SSE frame reaches the client.
                this.rx = None;
                this.flush_or_emit(cx, Some(terminal))
            }
            Poll::Ready(None) => {
                this.rx = None;
                this.flush_or_emit(cx, None)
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
