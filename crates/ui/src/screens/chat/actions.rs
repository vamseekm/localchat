use futures::StreamExt;
use gpui::{Context, Focusable, Window};
use protocol::{SendConversationMessageRequest, SettingsPatch, StreamEvent};

use crate::{client, state::ActivePage};

use super::super::shell::{ActiveStream, AppShell};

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
        self.conversations_refresh_gen = self.conversations_refresh_gen.wrapping_add(1);
        let request_gen = self.conversations_refresh_gen;
        let base_url = self.api_base_url.clone();
        self._conversations_refresh_task = Some(cx.spawn(async move |this, cx| {
            let result = client::fetch_conversations(&base_url).await;
            let _ = this.update(cx, |view, cx| {
                if view.conversations_refresh_gen != request_gen {
                    return;
                }
                view.conversations.apply_list(result);
                view.try_restore_initial_conversation(cx);
                cx.notify();
            });
        }));
    }

    /// Loads full conversation history for `id`, optionally persisting `active_conversation_id`.
    pub(in crate::screens) fn load_conversation_by_id(
        &mut self,
        id: String,
        persist_active: bool,
        cx: &mut Context<Self>,
    ) {
        // Abort any active stream and advance generations so stale responses cannot overwrite state.
        self.initial_conversation_hydrated = true;
        self.pending_url_conversation_id = None;
        self.stream_gen = self.stream_gen.wrapping_add(1);
        self.active_stream = None;
        self.creating_conversation = false;
        self.conversation_detail_gen = self.conversation_detail_gen.wrapping_add(1);
        let detail_gen = self.conversation_detail_gen;
        self.conversations.active_id = Some(id.clone());
        self.conversations.renaming_id = None;
        cx.notify();

        let base_url = self.api_base_url.clone();
        self._conversation_detail_task = Some(cx.spawn(async move |this, cx| {
            // Fetch the conversation messages and optionally persist it as active in SQLite.
            let result = client::fetch_conversation(&base_url, &id).await;
            if persist_active && result.is_ok() {
                let _ = client::patch_settings(
                    &base_url,
                    SettingsPatch {
                        active_conversation_id: Some(Some(id.clone())),
                        ..Default::default()
                    },
                )
                .await;
            }
            // Hydrate ChatState with the loaded messages if this request is still current.
            let _ = this.update(cx, |view, cx| {
                if view.conversation_detail_gen != detail_gen {
                    return;
                }
                match result {
                    Ok(conversation) => {
                        view.conversations.upsert_conversation(&conversation);
                        view.conversations.active_id = Some(conversation.id.clone());
                        view.state.hydrate_conversation(&conversation);
                    }
                    Err(err) => {
                        view.state.error = Some(err);
                    }
                }
                cx.notify();
            });
        }));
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
        let focus = self.input.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
        if self.conversations.active_id.as_deref() == Some(id.as_str()) && !self.state.streaming {
            if self.page == ActivePage::Chat {
                self.sync_browser_route(true);
            }
            cx.notify();
            return;
        }
        self.load_conversation_by_id(id, true, cx);
        if self.page == ActivePage::Chat {
            self.sync_browser_route(false);
        }
    }

    /// Creates a new saved conversation via `POST /api/conversations`, switches to it, persists it
    /// as `active_conversation_id`, and focuses the composer input.
    pub(super) fn start_new_conversation(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Prevent rapid double-clicks from creating duplicate empty conversations.
        if self.creating_conversation {
            return;
        }
        self.creating_conversation = true;
        self.initial_conversation_hydrated = true;
        self.pending_url_conversation_id = None;
        self.stream_gen = self.stream_gen.wrapping_add(1);
        self.active_stream = None;
        self.narrow_drawer_open = false;
        self.conversations.renaming_id = None;
        self.state.clear();
        self.conversation_detail_gen = self.conversation_detail_gen.wrapping_add(1);
        let detail_gen = self.conversation_detail_gen;

        let focus = self.input.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
        cx.notify();

        // Create the new conversation in SQLite and persist it as the active conversation ID.
        let base_url = self.api_base_url.clone();
        self._conversation_detail_task = Some(cx.spawn(async move |this, cx| {
            let result = client::create_conversation(&base_url, None).await;
            if let Ok(conv) = &result {
                let _ = client::patch_settings(
                    &base_url,
                    SettingsPatch {
                        active_conversation_id: Some(Some(conv.id.clone())),
                        ..Default::default()
                    },
                )
                .await;
            }
            // Insert the created conversation into the sidebar and refresh Settings counts.
            let _ = this.update(cx, |view, cx| {
                view.creating_conversation = false;
                if view.conversation_detail_gen != detail_gen {
                    return;
                }
                match result {
                    Ok(conv) => {
                        view.conversations.upsert_conversation(&conv);
                        view.conversations.active_id = Some(conv.id.clone());
                        view.state.hydrate_conversation(&conv);
                        if view.page == ActivePage::Chat {
                            view.sync_browser_route(false);
                        }
                        view.refresh_settings_counts(cx);
                    }
                    Err(err) => {
                        view.conversations.error = Some(err);
                    }
                }
                cx.notify();
            });
        }));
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
        let focus = self.rename_input.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
        cx.notify();
    }

    /// Cancels inline conversation rename and restores focus to the main prompt input.
    pub(in crate::screens) fn cancel_rename(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.conversations.renaming_id = None;
        let focus = self.input.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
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
        let focus = self.input.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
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
                view.conversations_refresh_gen = view.conversations_refresh_gen.wrapping_add(1);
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
            self.stream_gen = self.stream_gen.wrapping_add(1);
            self.active_stream = None;
            self.state.clear();
        }
        let base_url = self.api_base_url.clone();
        self._conversation_mutation_task = Some(cx.spawn_in(window, async move |this, cx| {
            // Delete from SQLite, then switch to the next remaining chat or leave composer focused.
            let result = client::delete_conversation(&base_url, &id).await;
            let _ = this.update_in(cx, |view, window, cx| {
                view.deleting_conversation_id = None;
                view.conversations_refresh_gen = view.conversations_refresh_gen.wrapping_add(1);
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
                                let focus = view.input.read(cx).focus_handle(cx);
                                window.focus(&focus, cx);
                            }
                            if view.page == ActivePage::Chat {
                                view.sync_browser_route(true);
                            }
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
        self.conversation_detail_gen = self.conversation_detail_gen.wrapping_add(1);
        let detail_gen = self.conversation_detail_gen;
        let base_url = self.api_base_url.clone();
        let create_task = cx.spawn(async move |this, cx| {
            match client::create_conversation(&base_url, None).await {
                Ok(conv) => {
                    let _ = client::patch_settings(
                        &base_url,
                        SettingsPatch {
                            active_conversation_id: Some(Some(conv.id.clone())),
                            ..Default::default()
                        },
                    )
                    .await;
                    let conv_id = conv.id.clone();
                    let _ = this.update(cx, |view, cx| {
                        if view.conversation_detail_gen != detail_gen {
                            return;
                        }
                        view.conversations.upsert_conversation(&conv);
                        view.conversations.active_id = Some(conv_id.clone());
                        if view.page == ActivePage::Chat {
                            view.sync_browser_route(false);
                        }
                        view.begin_conversation_stream(conv_id, request, cx);
                        cx.notify();
                    });
                }
                Err(err) => {
                    let _ = this.update(cx, |view, cx| {
                        if view.conversation_detail_gen != detail_gen {
                            return;
                        }
                        view.state.apply_stream_event(StreamEvent::Error(err));
                        view.active_stream = None;
                        cx.notify();
                    });
                }
            }
        });
        self._conversation_detail_task = Some(create_task);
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
                            view.active_stream = None;
                            view.refresh_conversations(cx);
                            view.refresh_settings_counts(cx);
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
                    view.active_stream = None;
                    view.refresh_conversations(cx);
                    view.refresh_settings_counts(cx);
                    cx.notify();
                });
            }
        });

        self.active_stream = Some(ActiveStream {
            _task: task,
            _abort: abort_guard,
        });
    }

    /// Cancels any active chat stream by dropping its [`AbortGuard`](crate::client::AbortGuard),
    /// preserves received tokens, and refreshes saved conversation summaries.
    pub(super) fn stop_streaming(&mut self, cx: &mut Context<Self>) {
        self.stream_gen = self.stream_gen.wrapping_add(1);
        self.active_stream = None;
        self.state.stop_streaming();
        self.refresh_conversations(cx);
        self.refresh_settings_counts(cx);
        cx.notify();
    }
}
