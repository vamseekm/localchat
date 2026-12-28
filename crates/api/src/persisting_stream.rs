//! Shared SSE stream wrapper that persists streamed assistant replies to SQLite at most once.

use std::convert::Infallible;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};

use axum::response::sse::Event;
use futures::{FutureExt, Stream};
use protocol::{Role, StreamEvent, WebSource};
use storage::{Storage, StorageError, UserMessageEdit};

use crate::{sse::to_axum_event, state::ChatEventStream};

type SaveFuture = Pin<Box<dyn Future<Output = Result<(), StorageError>> + Send + 'static>>;

/// Persistence target selecting whether [`PersistingStream`] appends a new assistant message,
/// replaces the latest assistant reply, or atomically replaces an edited user message and all
/// later turns via compare-and-swap.
pub(crate) enum PersistTarget {
    Append {
        conversation_id: String,
    },
    ReplaceLastAssistant {
        conversation_id: String,
        expected_message_id: i64,
    },
    ReplaceFromUserMessage {
        conversation_id: String,
        target_message_id: i64,
        expected_last_message_id: i64,
        user_content: String,
        attachment_ids: Option<Vec<String>>,
    },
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
pub(crate) struct PersistingStream {
    rx: Option<ChatEventStream>,
    storage: Arc<Storage>,
    target: PersistTarget,
    weights_name: String,
    weight_id: Option<String>,
    persist: PersistState,
}

impl PersistingStream {
    /// Creates a new [`PersistingStream`] wrapping `rx` and persisting any non-empty assistant
    /// reply according to `target`.
    pub(crate) fn new(
        rx: ChatEventStream,
        storage: Arc<Storage>,
        target: PersistTarget,
        weights_name: String,
        weight_id: Option<String>,
    ) -> Self {
        Self {
            rx: Some(rx),
            storage,
            target,
            weights_name,
            weight_id,
            persist: PersistState::Buffering {
                text: String::new(),
                sources: Vec::new(),
            },
        }
    }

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
        let save: SaveFuture = match &self.target {
            PersistTarget::Append { conversation_id } => Box::pin(
                self.storage
                    .spawn_append_message(
                        conversation_id.clone(),
                        Role::Assistant,
                        buffered,
                        Some(self.weights_name.clone()),
                        self.weight_id.clone(),
                        sources,
                    )
                    .map(|res| res.map(|_| ())),
            ),
            PersistTarget::ReplaceLastAssistant {
                conversation_id,
                expected_message_id,
            } => Box::pin(
                self.storage
                    .spawn_replace_last_assistant_message(
                        conversation_id.clone(),
                        *expected_message_id,
                        buffered,
                        Some(self.weights_name.clone()),
                        self.weight_id.clone(),
                        sources,
                    )
                    .map(|res| res.map(|_| ())),
            ),
            PersistTarget::ReplaceFromUserMessage {
                conversation_id,
                target_message_id,
                expected_last_message_id,
                user_content,
                attachment_ids,
            } => Box::pin(
                self.storage
                    .spawn_replace_from_user_message(UserMessageEdit {
                        conversation_id: conversation_id.clone(),
                        target_message_id: *target_message_id,
                        expected_last_message_id: *expected_last_message_id,
                        user_content: user_content.clone(),
                        assistant_content: buffered,
                        weights_name: Some(self.weights_name.clone()),
                        weight_id: self.weight_id.clone(),
                        sources,
                        attachment_ids: attachment_ids.clone(),
                    })
                    .map(|res| res.map(|_| ())),
            ),
        };
        self.persist = PersistState::Flushing {
            pending_event,
            save,
        };
        true
    }

    /// Polls an active [`PersistState::Flushing`] write, transitioning to [`PersistState::Done`]
    /// and emitting any buffered terminal event once the SQLite write finishes.
    ///
    /// Save failures (such as a concurrent compare-and-swap conflict) replace `StreamEvent::Done`
    /// or clean EOF with `StreamEvent::Error` so persistence failures are never masked.
    fn poll_flushing(
        &mut self,
        cx: &mut Context<'_>,
    ) -> Option<Poll<Option<Result<Event, Infallible>>>> {
        let PersistState::Flushing { save, .. } = &mut self.persist else {
            return None;
        };
        let Poll::Ready(save_result) = save.as_mut().poll(cx) else {
            return Some(Poll::Pending);
        };
        let PersistState::Flushing { pending_event, .. } =
            std::mem::replace(&mut self.persist, PersistState::Done)
        else {
            unreachable!("checked Flushing variant above");
        };
        let outgoing = match (save_result, pending_event) {
            (Err(err), Some(StreamEvent::Done) | None) => Some(StreamEvent::Error(err.to_string())),
            (_, event) => event,
        };
        let item = outgoing.map(|event| Ok(to_axum_event(&event)));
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
            Poll::Ready(Some(StreamEvent::ToolStatus(status))) => {
                Poll::Ready(Some(Ok(to_axum_event(&StreamEvent::ToolStatus(status)))))
            }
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
            Poll::Ready(Some(StreamEvent::Context(usage))) => {
                Poll::Ready(Some(Ok(to_axum_event(&StreamEvent::Context(usage)))))
            }
            Poll::Ready(Some(terminal @ (StreamEvent::Done | StreamEvent::Error(_)))) => {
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
