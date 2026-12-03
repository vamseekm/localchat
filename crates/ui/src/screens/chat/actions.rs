use futures::StreamExt;
use gpui::{Context, Window};
use protocol::{Conversation, SendConversationMessageRequest, SettingsPatch, StreamEvent};

use crate::client;

use super::super::shell::{ActiveStream, AppShell, focus_input};

/// Persists `conversation_id` as `active_conversation_id` via `PATCH /api/settings`.
async fn persist_active_conversation(base_url: &str, conversation_id: String) {
    let _ = client::patch_settings(
        base_url,
        SettingsPatch {
            active_conversation_id: Some(Some(conversation_id)),
            ..Default::default()
        },
    )
    .await;
}

/// Creates a new saved conversation and persists it as `active_conversation_id` on success.
async fn create_and_persist_conversation(base_url: String) -> Result<Conversation, String> {
    let result = client::create_conversation(&base_url, None).await;
    if let Ok(conv) = &result {
        persist_active_conversation(&base_url, conv.id.clone()).await;
    }
    result
}

impl AppShell {
    /// Returns whether the sidebar rail (desktop) or overlay drawer (narrow) is currently visible.
    pub(in crate::screens) fn is_sidebar_visible(&self, narrow: bool) -> bool {
        if narrow {
            self.narrow_drawer_open
        } else {
            self.conversations.sidebar_open
        }
    }

    /// Toggles the desktop sidebar rail or narrow overlay drawer.
    pub(in crate::screens) fn toggle_sidebar(&mut self, narrow: bool, cx: &mut Context<Self>) {
        if narrow {
            self.narrow_drawer_open = !self.narrow_drawer_open;
        } else {
            self.conversations.sidebar_open = !self.conversations.sidebar_open;
        }
        cx.notify();
    }

    /// Fetches `GET /api/conversations` and triggers initial active conversation restore on startup.
    pub(in crate::screens) fn refresh_conversations(&mut self, cx: &mut Context<Self>) {
        let base_url = self.api_base_url.clone();
        self.spawn_in_slot(
            |s| &mut s.conversations_refresh,
            async move { client::fetch_conversations(&base_url).await },
            |view, result, cx| {
                view.conversations.apply_list(result);
                view.try_restore_initial_conversation(cx);
            },
            cx,
        );
    }

    /// Loads full conversation history for `id`, optionally persisting `active_conversation_id`.
    pub(in crate::screens) fn load_conversation_by_id(
        &mut self,
        id: String,
        persist_active: bool,
        cx: &mut Context<Self>,
    ) {
        // Abort any active stream and advance generations so stale responses cannot overwrite state.
        self.reset_chat_session();
        self.conversations.active_id = Some(id.clone());
        cx.notify();

        let base_url = self.api_base_url.clone();
        self.spawn_in_slot(
            |s| &mut s.conversation_detail,
            async move {
                let result = client::fetch_conversation(&base_url, &id).await;
                if persist_active && result.is_ok() {
                    persist_active_conversation(&base_url, id).await;
                }
                result
            },
            |view, result, _| match result {
                Ok(conversation) => {
                    view.conversations.upsert_conversation(&conversation);
                    view.conversations.active_id = Some(conversation.id.clone());
                    view.state.hydrate_conversation(&conversation);
                }
                Err(err) => view.state.error = Some(err),
            },
            cx,
        );
    }

    /// Selects an existing conversation from the sidebar, closes any narrow drawer, and focuses
    /// the composer input.
    pub(super) fn select_conversation(
        &mut self,
        id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.narrow_drawer_open = false;
        focus_input(&self.input, window, cx);
        if self.conversations.active_id.as_deref() == Some(id.as_str()) && !self.state.streaming {
            self.sync_chat_route(true);
            cx.notify();
            return;
        }
        self.load_conversation_by_id(id, true, cx);
        self.sync_chat_route(false);
    }

    /// Inserts a newly created conversation into sidebar state, makes it active, and updates URL.
    fn activate_created_conversation(&mut self, conv: &Conversation) -> String {
        let id = conv.id.clone();
        self.conversations.upsert_conversation(conv);
        self.conversations.active_id = Some(id.clone());
        self.sync_chat_route(false);
        id
    }

    /// Creates a new saved conversation via `POST /api/conversations`, switches to it, persists it
    /// as `active_conversation_id`, and focuses the composer input.
    pub(super) fn start_new_conversation(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Prevent rapid double-clicks from creating duplicate empty conversations.
        if self.creating_conversation {
            return;
        }
        self.reset_chat_session();
        self.creating_conversation = true;
        self.narrow_drawer_open = false;
        self.state.clear();

        focus_input(&self.input, window, cx);
        cx.notify();

        // Create the new conversation in SQLite and persist it as the active conversation ID.
        let base_url = self.api_base_url.clone();
        self.spawn_in_slot(
            |s| &mut s.conversation_detail,
            create_and_persist_conversation(base_url),
            |view, result, cx| {
                view.creating_conversation = false;
                match result {
                    Ok(conv) => {
                        view.activate_created_conversation(&conv);
                        view.state.hydrate_conversation(&conv);
                        view.refresh_settings_counts(cx);
                    }
                    Err(err) => view.conversations.error = Some(err),
                }
            },
            cx,
        );
    }

    /// Enters inline rename mode for conversation `id` and focuses `rename_input` prefilled with
    /// `current_title`.
    pub(super) fn begin_rename(
        &mut self,
        id: String,
        current_title: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.conversations.renaming_id = Some(id);
        self.rename_input.update(cx, |input, cx| {
            input.set_text(current_title, window, cx);
        });
        focus_input(&self.rename_input, window, cx);
        cx.notify();
    }

    /// Cancels inline conversation rename and restores focus to the main prompt input.
    pub(in crate::screens) fn cancel_rename(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.conversations.renaming_id = None;
        focus_input(&self.input, window, cx);
        cx.notify();
    }

    /// Commits the current inline rename value via `PATCH /api/conversations/{id}`.
    pub(in crate::screens) fn commit_rename(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Exit rename mode, restore composer focus, and ignore blank titles.
        let Some(id) = self.conversations.renaming_id.take() else {
            return;
        };
        let title = self.rename_input.read(cx).text().trim().to_string();
        focus_input(&self.input, window, cx);
        if title.is_empty() {
            cx.notify();
            return;
        }
        cx.notify();

        // Persist the new title via PATCH /api/conversations/{id} in its own mutation slot.
        let base_url = self.api_base_url.clone();
        self._conversation_mutation_task = Some(cx.spawn(async move |this, cx| {
            let result = client::rename_conversation(&base_url, &id, title).await;
            let _ = this.update(cx, |view, cx| {
                view.conversations_refresh.invalidate();
                match result {
                    Ok(conv) => view.conversations.upsert_conversation(&conv),
                    Err(err) => view.conversations.error = Some(err),
                }
                cx.notify();
            });
        }));
    }

    /// Deletes conversation `id` via `DELETE /api/conversations/{id}` and selects the next
    /// remaining conversation or clears the active chat thread.
    pub(super) fn delete_conversation(
        &mut self,
        id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Ignore duplicate delete clicks for the same conversation while the request is in flight.
        if self.deleting_conversation_id.as_deref() == Some(id.as_str()) {
            return;
        }
        self.deleting_conversation_id = Some(id.clone());

        // Stop streaming and clear the visible thread right away if deleting the active chat.
        let was_active = self.conversations.active_id.as_deref() == Some(id.as_str());
        if was_active {
            self.cancel_active_stream();
            self.state.clear();
        }
        let base_url = self.api_base_url.clone();
        self._conversation_mutation_task = Some(cx.spawn_in(window, async move |this, cx| {
            // Delete from SQLite, then switch to the next remaining chat or leave composer focused.
            let result = client::delete_conversation(&base_url, &id).await;
            let _ = this.update_in(cx, |view, window, cx| {
                view.deleting_conversation_id = None;
                view.conversations_refresh.invalidate();
                match result {
                    Ok(()) => {
                        view.conversations.remove(&id);
                        view.refresh_settings_counts(cx);
                        if was_active {
                            if let Some(next_id) =
                                view.conversations.items.first().map(|item| item.id.clone())
                            {
                                view.load_conversation_by_id(next_id, true, cx);
                            } else {
                                focus_input(&view.input, window, cx);
                            }
                            view.sync_chat_route(true);
                        }
                    }
                    Err(err) => view.conversations.error = Some(err),
                }
                cx.notify();
            });
        }));
    }

    /// Toggles the expanded/collapsed state of the thinking block on message `index`.
    pub(super) fn toggle_message_thinking(&mut self, index: usize, cx: &mut Context<Self>) {
        self.state.toggle_message_thinking(index);
        cx.notify();
    }

    /// Submits the current non-blank prompt text to the active persisted conversation (auto-creating
    /// one first when none exists), clears the input box, and streams incoming [`StreamEvent`]
    /// items into [`ChatState`](crate::state::ChatState).
    pub(in crate::screens) fn send_current_prompt(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Validate non-blank prompt and append optimistic user/assistant rows before clearing input.
        let prompt = self.input.read(cx).text();
        let Some(request) = self.state.begin_send(&prompt) else {
            return;
        };

        self.input.update(cx, |input, cx| input.clear(window, cx));
        cx.notify();

        // Stream directly when a conversation is already active.
        if let Some(conv_id) = self.conversations.active_id.clone() {
            self.begin_conversation_stream(conv_id, request, cx);
            return;
        }

        // First prompt with no active conversation: create a saved conversation first, then stream.
        self.creating_conversation = false;
        let base_url = self.api_base_url.clone();
        self.spawn_in_slot(
            |s| &mut s.conversation_detail,
            create_and_persist_conversation(base_url),
            move |view, result, cx| match result {
                Ok(conv) => {
                    let conv_id = view.activate_created_conversation(&conv);
                    view.begin_conversation_stream(conv_id, request, cx);
                }
                Err(err) => {
                    view.state.apply_stream_event(StreamEvent::Error(err));
                    view.active_stream = None;
                }
            },
            cx,
        );
    }

    /// Opens the SSE stream for `POST /api/conversations/{conversation_id}/messages`, forwarding
    /// tokens into [`ChatState`](crate::state::ChatState) and refreshing conversation titles/counts
    /// when streaming ends.
    fn begin_conversation_stream(
        &mut self,
        conversation_id: String,
        request: SendConversationMessageRequest,
        cx: &mut Context<Self>,
    ) {
        // Advance stream generation so stale callbacks from a prior stream cannot touch state.
        self.stream_gen = self.stream_gen.wrapping_add(1);
        let stream_gen = self.stream_gen;
        let base_url = self.api_base_url.clone();
        let (mut rx, abort_guard) =
            client::stream_conversation_message(base_url, conversation_id, request);
        let task = cx.spawn(async move |this, cx| {
            // Forward incoming StreamEvents into ChatState and refresh sidebar/counts on completion.
            let mut finished = false;
            while let Some(event) = rx.next().await {
                if matches!(event, StreamEvent::Done | StreamEvent::Error(_)) {
                    finished = true;
                }
                let keep_reading = this
                    .update(cx, |view, cx| {
                        if view.stream_gen != stream_gen {
                            return false;
                        }
                        view.state.apply_stream_event(event);
                        if !view.state.streaming {
                            view.finish_stream_refresh(cx);
                        }
                        cx.notify();
                        true
                    })
                    .unwrap_or(false);
                if !keep_reading {
                    return;
                }
            }
            // Synthesize Done if the transport closed cleanly without sending a trailing Done frame.
            if !finished {
                let _ = this.update(cx, |view, cx| {
                    if view.stream_gen != stream_gen {
                        return;
                    }
                    if view.state.streaming {
                        view.state.apply_stream_event(StreamEvent::Done);
                    }
                    view.finish_stream_refresh(cx);
                    cx.notify();
                });
            }
        });

        self.active_stream = Some(ActiveStream {
            _task: task,
            _abort: abort_guard,
        });
    }

    /// Clears the active stream handle and refreshes sidebar summaries and storage counts.
    fn finish_stream_refresh(&mut self, cx: &mut Context<Self>) {
        self.active_stream = None;
        self.refresh_conversations(cx);
        self.refresh_settings_counts(cx);
    }

    /// Cancels any active chat stream by dropping its [`AbortGuard`](crate::client::AbortGuard),
    /// preserves received tokens, and refreshes saved conversation summaries.
    pub(super) fn stop_streaming(&mut self, cx: &mut Context<Self>) {
        self.cancel_active_stream();
        self.state.stop_streaming();
        self.finish_stream_refresh(cx);
        cx.notify();
    }
}
