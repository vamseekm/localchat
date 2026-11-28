use std::time::Duration;

use futures::StreamExt;
use gpui::{
    Context, Entity, FocusHandle, Focusable, Subscription, Task, Window, div, prelude::*, rgb,
};
use protocol::{
    EngineStatus, SendConversationMessageRequest, SettingsPatch, StreamEvent, WeightsResponse,
};

use crate::{
    client::{self, AbortGuard},
    input::{PromptInput, PromptInputEvent},
    state::{
        ActivePage, ChatState, ConnectionState, ConversationsState, SettingsState, WeightsState,
    },
    theme,
};

struct ActiveStream {
    _task: Task<()>,
    _abort: AbortGuard,
}

/// Root GPUI view coordinating the top bar, collapsible conversation sidebar, Chat page, Weights
/// download page, and Settings page.
pub struct ChatView {
    pub(super) page: ActivePage,
    pub(super) state: ChatState,
    pub(super) weights: WeightsState,
    pub(super) conversations: ConversationsState,
    pub(super) settings: SettingsState,
    pub(super) narrow_drawer_open: bool,
    pub(super) api_base_url: String,
    pub(super) input: Entity<PromptInput>,
    pub(super) rename_input: Entity<PromptInput>,
    pub(super) system_prompt_input: Entity<PromptInput>,
    initial_conversation_hydrated: bool,
    active_stream: Option<ActiveStream>,
    _health_task: Option<Task<()>>,
    _weights_task: Option<Task<()>>,
    _weights_poll_task: Option<Task<()>>,
    _conversations_task: Option<Task<()>>,
    _conversation_detail_task: Option<Task<()>>,
    _settings_task: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl ChatView {
    /// Creates the root [`ChatView`], focuses the prompt input, subscribes to keyboard actions,
    /// and triggers initial health, weights, settings, and conversation list fetches.
    pub fn new(api_base_url: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        // Initialize focusable text inputs for chat prompt, inline rename, and system prompt.
        let input = cx.new(|cx| PromptInput::new("Type a prompt...", cx));
        let rename_input = cx.new(|cx| PromptInput::new("Conversation title...", cx));
        let system_prompt_input =
            cx.new(|cx| PromptInput::new("Optional default instructions for replies...", cx));

        // Focus the chat composer on startup so users can type right away.
        let input_focus = input.read(cx).focus_handle(cx);
        window.focus(&input_focus, cx);

        // Subscribe to Enter/Escape events across all three inputs.
        let prompt_sub = cx.subscribe_in(
            &input,
            window,
            |this, _input, event: &PromptInputEvent, window, cx| match event {
                PromptInputEvent::Submit => this.send_current_prompt(window, cx),
                PromptInputEvent::Cancel => {}
            },
        );
        let rename_sub = cx.subscribe_in(
            &rename_input,
            window,
            |this, _input, event: &PromptInputEvent, window, cx| match event {
                PromptInputEvent::Submit => this.commit_rename(window, cx),
                PromptInputEvent::Cancel => this.cancel_rename(window, cx),
            },
        );
        let system_prompt_sub = cx.subscribe_in(
            &system_prompt_input,
            window,
            |this, _input, event: &PromptInputEvent, window, cx| match event {
                PromptInputEvent::Submit => this.save_settings(window, cx),
                PromptInputEvent::Cancel => {}
            },
        );

        let mut view = Self {
            page: ActivePage::Chat,
            state: ChatState::default(),
            weights: WeightsState::default(),
            conversations: ConversationsState::default(),
            settings: SettingsState::default(),
            narrow_drawer_open: false,
            api_base_url,
            input,
            rename_input,
            system_prompt_input,
            initial_conversation_hydrated: false,
            active_stream: None,
            _health_task: None,
            _weights_task: None,
            _weights_poll_task: None,
            _conversations_task: None,
            _conversation_detail_task: None,
            _settings_task: None,
            _subscriptions: vec![prompt_sub, rename_sub, system_prompt_sub],
        };
        // Kick off initial backend fetches to hydrate engine health, weights, settings, and chats.
        view.refresh_health(cx);
        view.refresh_weights(cx);
        view.refresh_settings(window, cx);
        view.refresh_conversations(cx);
        view
    }

    /// Returns whether the sidebar rail (desktop) or overlay drawer (narrow) is currently visible.
    pub(super) fn is_sidebar_visible(&self, narrow: bool) -> bool {
        if narrow {
            self.narrow_drawer_open
        } else {
            self.conversations.sidebar_open
        }
    }

    /// Toggles the desktop sidebar rail or narrow overlay drawer.
    pub(super) fn toggle_sidebar(&mut self, narrow: bool, cx: &mut Context<Self>) {
        if narrow {
            self.narrow_drawer_open = !self.narrow_drawer_open;
        } else {
            self.conversations.sidebar_open = !self.conversations.sidebar_open;
        }
        cx.notify();
    }

    /// Switches between [`ActivePage::Chat`], [`ActivePage::Weights`], and [`ActivePage::Settings`],
    /// restoring focus and refreshing backend state for the selected page.
    pub(super) fn set_page(
        &mut self,
        page: ActivePage,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.page == page {
            return;
        }
        // Switch active tab and dismiss any open narrow drawer before refreshing target page data.
        self.page = page;
        self.narrow_drawer_open = false;
        match page {
            ActivePage::Chat => {
                let focus = self.input.read(cx).focus_handle(cx);
                window.focus(&focus, cx);
                self.refresh_health(cx);
                self.refresh_conversations(cx);
            }
            ActivePage::Weights => {
                self.refresh_weights(cx);
            }
            ActivePage::Settings => {
                self.refresh_weights(cx);
                self.refresh_settings(window, cx);
            }
        }
        cx.notify();
    }

    /// Fetches `GET /api/health` asynchronously and re-polls every 600 ms while the backend
    /// reports [`EngineStatus::Loading`]; transport errors transition state to
    /// [`ConnectionState::Offline`].
    fn refresh_health(&mut self, cx: &mut Context<Self>) {
        let base_url = self.api_base_url.clone();
        self._health_task = Some(cx.spawn(async move |this, cx| {
            // Query backend health and apply the updated connection state to the top bar.
            let result = client::fetch_health(&base_url).await;
            let keep_polling = matches!(&result, Ok(resp) if resp.status == EngineStatus::Loading);
            let _ = this.update(cx, |view, cx| {
                view.state.apply_health(result);
                cx.notify();
            });
            // Re-poll while weights are still loading so the badge flips to Ready automatically.
            if keep_polling {
                cx.background_executor()
                    .timer(Duration::from_millis(600))
                    .await;
                let _ = this.update(cx, |view, cx| {
                    view.refresh_health(cx);
                });
            }
        }));
    }

    /// Fetches `GET /api/weights` asynchronously and applies the resulting snapshot or error banner.
    fn refresh_weights(&mut self, cx: &mut Context<Self>) {
        let base_url = self.api_base_url.clone();
        self._weights_task = Some(cx.spawn(async move |this, cx| {
            let result = client::fetch_weights(&base_url).await;
            let _ = this.update(cx, |view, cx| {
                view.apply_weights_update(result, cx);
            });
        }));
    }

    /// Fetches `GET /api/settings`, syncs editable Settings fields (including `system_prompt_input`),
    /// and attempts initial conversation hydration once conversations are also available.
    fn refresh_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let base_url = self.api_base_url.clone();
        self._settings_task = Some(cx.spawn_in(window, async move |this, cx| {
            let result = client::fetch_settings(&base_url).await;
            let _ = this.update_in(cx, |view, window, cx| {
                let prompt_text = result
                    .as_ref()
                    .ok()
                    .and_then(|s| s.system_prompt.clone())
                    .unwrap_or_default();
                view.settings.apply_response(result, false);
                if !view.settings.dirty {
                    view.system_prompt_input.update(cx, |input, cx| {
                        input.set_text(prompt_text, window, cx);
                    });
                }
                view.try_restore_initial_conversation(cx);
                cx.notify();
            });
        }));
    }

    /// Refreshes settings counts quietly without overwriting an edited system prompt draft.
    fn refresh_settings_counts(&mut self, cx: &mut Context<Self>) {
        let base_url = self.api_base_url.clone();
        self._settings_task = Some(cx.spawn(async move |this, cx| {
            let result = client::fetch_settings(&base_url).await;
            let _ = this.update(cx, |view, cx| {
                if let Ok(saved) = result {
                    if !view.settings.dirty {
                        view.settings.apply_response(Ok(saved), false);
                    } else {
                        view.settings.saved = Some(saved);
                    }
                    cx.notify();
                }
            });
        }));
    }

    /// Fetches `GET /api/conversations` and triggers initial active conversation restore on startup.
    fn refresh_conversations(&mut self, cx: &mut Context<Self>) {
        let base_url = self.api_base_url.clone();
        self._conversations_task = Some(cx.spawn(async move |this, cx| {
            let result = client::fetch_conversations(&base_url).await;
            let _ = this.update(cx, |view, cx| {
                view.conversations.apply_list(result);
                view.try_restore_initial_conversation(cx);
                cx.notify();
            });
        }));
    }

    /// Loads the saved `active_conversation_id` (or the most recent conversation) once on startup
    /// after both settings and conversation summaries have loaded.
    fn try_restore_initial_conversation(&mut self, cx: &mut Context<Self>) {
        // Wait until both settings and the conversation list have loaded once on startup.
        if self.initial_conversation_hydrated
            || !self.conversations.loaded
            || !self.settings.loaded
        {
            return;
        }
        self.initial_conversation_hydrated = true;

        // Prefer the saved active_conversation_id if it still exists, otherwise open the latest chat.
        let target_id = self
            .settings
            .saved
            .as_ref()
            .and_then(|s| s.active_conversation_id.as_ref())
            .filter(|id| self.conversations.items.iter().any(|item| &item.id == *id))
            .cloned()
            .or_else(|| self.conversations.items.first().map(|item| item.id.clone()));

        if let Some(id) = target_id {
            self.load_conversation_by_id(id, false, cx);
        }
    }

    /// Loads full conversation history for `id`, optionally persisting `active_conversation_id`.
    fn load_conversation_by_id(
        &mut self,
        id: String,
        persist_active: bool,
        cx: &mut Context<Self>,
    ) {
        // Abort any active stream before switching threads so old tokens never leak across chats.
        self.active_stream = None;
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
            // Hydrate ChatState with the loaded messages or surface any fetch error.
            let _ = this.update(cx, |view, cx| {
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
            cx.notify();
            return;
        }
        self.load_conversation_by_id(id, true, cx);
    }

    /// Creates a new saved conversation via `POST /api/conversations`, switches to it, persists it
    /// as `active_conversation_id`, and focuses the composer input.
    pub(super) fn start_new_conversation(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Abort any active stream, clear the visible thread, and refocus the composer immediately.
        self.active_stream = None;
        self.narrow_drawer_open = false;
        self.conversations.renaming_id = None;
        self.state.clear();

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
                match result {
                    Ok(conv) => {
                        view.conversations.upsert_conversation(&conv);
                        view.conversations.active_id = Some(conv.id.clone());
                        view.state.hydrate_conversation(&conv);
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
    pub(super) fn cancel_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.conversations.renaming_id = None;
        let focus = self.input.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
        cx.notify();
    }

    /// Commits the current inline rename value via `PATCH /api/conversations/{id}`.
    pub(super) fn commit_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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

        // Persist the new title via PATCH /api/conversations/{id} and refresh the sidebar row.
        let base_url = self.api_base_url.clone();
        self._conversations_task = Some(cx.spawn(async move |this, cx| {
            let result = client::rename_conversation(&base_url, &id, title).await;
            let _ = this.update(cx, |view, cx| {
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
        // Stop streaming and clear the visible thread right away if deleting the active chat.
        let was_active = self.conversations.active_id.as_deref() == Some(id.as_str());
        if was_active {
            self.active_stream = None;
            self.state.clear();
        }
        let base_url = self.api_base_url.clone();
        self._conversations_task = Some(cx.spawn_in(window, async move |this, cx| {
            // Delete from SQLite, then switch to the next remaining chat or leave composer focused.
            let result = client::delete_conversation(&base_url, &id).await;
            let _ = this.update_in(cx, |view, window, cx| {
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

    /// Toggles `auto_load_last_weights` and immediately persists the toggle via `PATCH /api/settings`.
    pub(super) fn toggle_auto_load_setting(&mut self, cx: &mut Context<Self>) {
        self.settings.toggle_auto_load();
        self.patch_setting_toggle(
            SettingsPatch {
                auto_load_last_weights: Some(self.settings.auto_load_last_weights),
                ..Default::default()
            },
            cx,
        );
    }

    /// Toggles `enable_thinking` from the Chat composer pill or Settings switch and persists it
    /// immediately via `PATCH /api/settings`.
    pub(super) fn toggle_enable_thinking_setting(&mut self, cx: &mut Context<Self>) {
        self.settings.toggle_enable_thinking();
        self.patch_setting_toggle(
            SettingsPatch {
                enable_thinking: Some(self.settings.enable_thinking),
                ..Default::default()
            },
            cx,
        );
    }

    /// Persists an immediate boolean toggle patch via `PATCH /api/settings` and refreshes state.
    fn patch_setting_toggle(&mut self, patch: SettingsPatch, cx: &mut Context<Self>) {
        self.settings.saving = true;
        cx.notify();

        let base_url = self.api_base_url.clone();
        self._settings_task = Some(cx.spawn(async move |this, cx| {
            let result = client::patch_settings(&base_url, patch).await;
            let _ = this.update(cx, |view, cx| {
                view.settings.apply_response(result, true);
                cx.notify();
            });
        }));
    }

    /// Persists the Settings form (`auto_load_last_weights`, `system_prompt`, `temperature`,
    /// `top_p`) via `PATCH /api/settings`.
    pub(super) fn save_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Guard against overlapping saves and snapshot the current Settings form patch.
        if self.settings.saving {
            return;
        }
        let prompt_text = self.system_prompt_input.read(cx).text();
        let patch = self.settings.build_patch(&prompt_text);
        self.settings.saving = true;
        self.settings.just_saved = false;
        self.settings.error = None;
        cx.notify();

        // Persist via PATCH /api/settings and sync normalized values back into the form inputs.
        let base_url = self.api_base_url.clone();
        self._settings_task = Some(cx.spawn_in(window, async move |this, cx| {
            let result = client::patch_settings(&base_url, patch).await;
            let _ = this.update_in(cx, |view, window, cx| {
                let saved_prompt = result
                    .as_ref()
                    .ok()
                    .and_then(|s| s.system_prompt.clone())
                    .unwrap_or_default();
                let ok = result.is_ok();
                view.settings.apply_response(result, true);
                if ok {
                    view.system_prompt_input.update(cx, |input, cx| {
                        input.set_text(saved_prompt, window, cx);
                    });
                }
                cx.notify();
            });
        }));
    }

    /// Resets the editable Settings controls back to defaults (`temperature = 0.70`, `top_p = 0.90`,
    /// empty system prompt, auto-load enabled) and saves them immediately.
    pub(super) fn reset_settings_defaults(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.settings.reset_defaults();
        self.system_prompt_input.update(cx, |input, cx| {
            input.clear(window, cx);
        });
        self.save_settings(window, cx);
    }

    /// Applies a weights API `result` to [`WeightsState`], starts or stops background download
    /// polling accordingly, and schedules a GPUI re-render.
    fn apply_weights_update(
        &mut self,
        result: Result<WeightsResponse, String>,
        cx: &mut Context<Self>,
    ) {
        self.weights.apply_response(result);
        self.sync_download_polling(cx);
        cx.notify();
    }

    /// Runs a 400 ms polling loop against `GET /api/weights` only while at least one weights
    /// download is active, cancelling the loop automatically once no active downloads remain.
    fn sync_download_polling(&mut self, cx: &mut Context<Self>) {
        // Cancel polling when idle or skip spawning a duplicate loop if one is already running.
        if !self.weights.has_active_downloads() {
            self._weights_poll_task = None;
            return;
        }
        if self._weights_poll_task.is_some() {
            return;
        }

        // Poll GET /api/weights every 400 ms until all active downloads complete, fail, or cancel.
        let base_url = self.api_base_url.clone();
        self._weights_poll_task = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(400))
                    .await;
                let result = client::fetch_weights(&base_url).await;
                let keep_going = this
                    .update(cx, |view, cx| {
                        view.weights.apply_response(result);
                        cx.notify();
                        view.weights.has_active_downloads()
                    })
                    .unwrap_or(false);
                if !keep_going {
                    let _ = this.update(cx, |view, _| {
                        view._weights_poll_task = None;
                    });
                    return;
                }
            }
        }));
    }

    /// Requests `POST /api/weights/{weight_id}/download` and updates state or displays any API error.
    pub(super) fn start_download(&mut self, weight_id: String, cx: &mut Context<Self>) {
        let base_url = self.api_base_url.clone();
        self.weights.error = None;
        cx.notify();
        self._weights_task = Some(cx.spawn(async move |this, cx| {
            let result = client::start_weight_download(&base_url, &weight_id).await;
            let _ = this.update(cx, |view, cx| {
                view.apply_weights_update(result, cx);
            });
        }));
    }

    /// Requests `POST /api/weights/{weight_id}/cancel` to abort an in-progress download and updates
    /// state or displays any API error.
    pub(super) fn cancel_download(&mut self, weight_id: String, cx: &mut Context<Self>) {
        let base_url = self.api_base_url.clone();
        self.weights.error = None;
        cx.notify();
        self._weights_task = Some(cx.spawn(async move |this, cx| {
            let result = client::cancel_weight_download(&base_url, &weight_id).await;
            let _ = this.update(cx, |view, cx| {
                view.apply_weights_update(result, cx);
            });
        }));
    }

    /// Requests `DELETE /api/weights/{weight_id}` and updates state or displays any API error (such
    /// as `409 Conflict` when deleting active weights).
    pub(super) fn delete_weight(&mut self, weight_id: String, cx: &mut Context<Self>) {
        let base_url = self.api_base_url.clone();
        self.weights.error = None;
        cx.notify();
        self._weights_task = Some(cx.spawn(async move |this, cx| {
            let result = client::delete_weight(&base_url, &weight_id).await;
            let _ = this.update(cx, |view, cx| {
                view.apply_weights_update(result, cx);
                view.refresh_settings_counts(cx);
            });
        }));
    }

    /// Requests `POST /api/weights/{weight_id}/load` to activate downloaded weights, refreshing
    /// chat health status and persisted settings on success.
    pub(super) fn load_weight(&mut self, weight_id: String, cx: &mut Context<Self>) {
        let base_url = self.api_base_url.clone();
        self.weights.error = None;
        self.weights.switching_weight_id = Some(weight_id.clone());
        cx.notify();
        self._weights_task = Some(cx.spawn(async move |this, cx| {
            let result = client::load_weight(&base_url, &weight_id).await;
            let ok = result.is_ok();
            let _ = this.update(cx, |view, cx| {
                view.weights.switching_weight_id = None;
                view.apply_weights_update(result, cx);
                if ok {
                    view.refresh_health(cx);
                    view.refresh_settings_counts(cx);
                }
            });
        }));
    }

    /// Submits the current non-blank prompt text to the active persisted conversation (auto-creating
    /// one first when none exists), clears the input box, and streams incoming [`StreamEvent`]
    /// items into [`ChatState`].
    pub(super) fn send_current_prompt(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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
                        view.conversations.upsert_conversation(&conv);
                        view.conversations.active_id = Some(conv_id.clone());
                        view.begin_conversation_stream(conv_id, request, cx);
                        cx.notify();
                    });
                }
                Err(err) => {
                    let _ = this.update(cx, |view, cx| {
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
    /// tokens into [`ChatState`] and refreshing conversation titles/counts when streaming ends.
    fn begin_conversation_stream(
        &mut self,
        conversation_id: String,
        request: SendConversationMessageRequest,
        cx: &mut Context<Self>,
    ) {
        // Open the SSE stream and keep its AbortGuard alive until Done, Error, or Stop.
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
                let updated = this.update(cx, |view, cx| {
                    view.state.apply_stream_event(event);
                    if !view.state.streaming {
                        view.active_stream = None;
                        view.refresh_conversations(cx);
                        view.refresh_settings_counts(cx);
                    }
                    cx.notify();
                });
                if updated.is_err() {
                    return;
                }
            }
            // Synthesize Done if the transport closed cleanly without sending a trailing Done frame.
            if !finished {
                let _ = this.update(cx, |view, cx| {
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

    /// Cancels any active chat stream by dropping its [`AbortGuard`], preserves received tokens,
    /// and refreshes saved conversation summaries.
    pub(super) fn stop_streaming(&mut self, cx: &mut Context<Self>) {
        self.active_stream = None;
        self.state.stop_streaming();
        self.refresh_conversations(cx);
        self.refresh_settings_counts(cx);
        cx.notify();
    }

    /// Formats `self.api_base_url` without scheme prefix for the composer footer, or `"same-origin"`
    /// when targeting the browser's current origin.
    pub(super) fn backend_display_label(&self) -> String {
        if self.api_base_url.is_empty() {
            "same-origin".to_string()
        } else {
            self.api_base_url
                .trim_start_matches("http://")
                .trim_start_matches("https://")
                .to_string()
        }
    }

    /// Returns the loaded weights name when connected and ready, or `None` otherwise.
    pub(super) fn active_weights_label(&self) -> Option<&str> {
        match &self.state.connection {
            ConnectionState::Ready { weights_name } => Some(weights_name.as_str()),
            _ => None,
        }
    }
}

impl Focusable for ChatView {
    /// Delegates window focus to the embedded [`PromptInput`].
    fn focus_handle(&self, cx: &gpui::App) -> FocusHandle {
        self.input.read(cx).focus_handle(cx)
    }
}

/// Returns the effective logical viewport width in CSS/logical pixels.
///
/// On `wasm32`, `gpui_web` can report the supersampled canvas backing width from
/// `window.viewport_size()`, so reading `window.innerWidth` directly keeps responsive breakpoints
/// accurate across narrow browser panes.
fn effective_viewport_width(window: &Window) -> f32 {
    #[cfg(target_family = "wasm")]
    {
        if let Some(width) = web_sys::window()
            .and_then(|win| win.inner_width().ok())
            .and_then(|val| val.as_f64())
        {
            return width as f32;
        }
    }
    f32::from(window.viewport_size().width)
}

impl Render for ChatView {
    /// Renders the full-window application shell combining the top bar with the Chat, Weights, or
    /// Settings page body, adapting layout chrome below 760 px and status pill text below 560 px.
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let viewport_width = effective_viewport_width(window);
        let narrow = viewport_width < 760.0;
        let compact_status = viewport_width < 560.0;

        let topbar = self.render_topbar(narrow, compact_status, cx);
        let body = match self.page {
            ActivePage::Chat => self.render_chat_body(narrow, cx).into_any_element(),
            ActivePage::Weights => self.render_weights_body(cx).into_any_element(),
            ActivePage::Settings => self.render_settings_body(cx).into_any_element(),
        };

        div()
            .flex()
            .flex_col()
            .size_full()
            .bg(rgb(theme::BG_CANVAS))
            .text_color(rgb(theme::TEXT_PRIMARY))
            .child(topbar)
            .child(body)
    }
}
