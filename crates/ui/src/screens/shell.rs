use std::collections::HashMap;
use std::time::Duration;

use futures::StreamExt;
use gpui::{
    Context, Entity, FocusHandle, Focusable, Subscription, Task, Window, div, prelude::*, rgb,
};
use protocol::EngineStatus;

use crate::{
    browser,
    client::{self, AbortGuard},
    input::{PromptInput, PromptInputEvent},
    state::{
        ActivePage, AppRoute, ChatState, ConnectionState, ConversationsState, LoadStatus,
        SettingsState, WeightsSearchState, WeightsState,
    },
    theme,
};

/// Holds the active SSE reader task and its transport [`AbortGuard`] for the current chat turn.
pub(super) struct ActiveStream {
    pub(super) _task: Task<()>,
    pub(super) _abort: AbortGuard,
}

/// Root GPUI shell owning cross-screen state, shared inputs, background task handles, and top-level
/// page routing for the Chat, Weights, and Settings screens.
pub struct AppShell {
    pub(super) page: ActivePage,
    pub(super) state: ChatState,
    pub(super) weights: WeightsState,
    pub(super) weights_search: WeightsSearchState,
    pub(super) conversations: ConversationsState,
    pub(super) settings: SettingsState,
    pub(super) narrow_drawer_open: bool,
    pub(super) api_base_url: String,
    pub(super) input: Entity<PromptInput>,
    pub(super) rename_input: Entity<PromptInput>,
    pub(super) system_prompt_input: Entity<PromptInput>,
    pub(super) weights_search_input: Entity<PromptInput>,
    pub(super) initial_conversation_hydrated: bool,
    pub(super) pending_url_conversation_id: Option<String>,
    _popstate_guard: Option<browser::PopStateGuard>,
    _route_listener_task: Option<Task<()>>,
    pub(super) active_stream: Option<ActiveStream>,
    pub(super) stream_gen: u64,
    weights_status_gen: u64,
    _weights_status_task: Option<Task<()>>,
    pub(super) weights_refresh_gen: u64,
    pub(super) _weights_refresh_task: Option<Task<()>>,
    pub(super) weights_search_gen: u64,
    pub(super) _weights_search_task: Option<Task<()>>,
    pub(super) weights_files_gen: u64,
    pub(super) _weights_files_task: Option<Task<()>>,
    pub(super) _weights_poll_task: Option<Task<()>>,
    pub(super) weight_mutation_tasks: HashMap<String, Task<()>>,
    pub(super) conversations_refresh_gen: u64,
    pub(super) _conversations_refresh_task: Option<Task<()>>,
    pub(super) _conversation_mutation_task: Option<Task<()>>,
    pub(super) creating_conversation: bool,
    pub(super) deleting_conversation_id: Option<String>,
    pub(super) conversation_detail_gen: u64,
    pub(super) _conversation_detail_task: Option<Task<()>>,
    pub(super) settings_refresh_gen: u64,
    pub(super) _settings_refresh_task: Option<Task<()>>,
    pub(super) _settings_save_task: Option<Task<()>>,
    pub(super) settings_toggle_gen: u64,
    pub(super) _settings_toggle_task: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl AppShell {
    /// Creates the root [`AppShell`], focuses the prompt input, subscribes to keyboard actions,
    /// and starts initial health, weights, settings, and conversation list fetches.
    pub fn new(api_base_url: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        // Initialize focusable text inputs for chat prompt, inline rename, system prompt, and weights search.
        let input = cx.new(|cx| PromptInput::new("Type a prompt...", cx));
        let rename_input = cx.new(|cx| PromptInput::new("Conversation title...", cx));
        let system_prompt_input =
            cx.new(|cx| PromptInput::new("Optional default instructions for replies...", cx));
        let weights_search_input = cx.new(|cx| {
            PromptInput::new(
                "Search Hugging Face GGUF models (e.g. gemma-3, qwen3.5, llama)...",
                cx,
            )
        });

        // Resolve the starting page and optional conversation ID from the browser URL (wasm32).
        let (initial_route, needs_replace) = match browser::current_path() {
            Some(raw_path) => AppRoute::from_path(&raw_path),
            None => (
                AppRoute::Chat {
                    conversation_id: None,
                },
                false,
            ),
        };
        let initial_page = initial_route.page();
        let pending_url_conversation_id = initial_route.conversation_id().map(str::to_string);
        if needs_replace {
            browser::replace_path(&initial_route.path());
        }
        browser::set_document_title(initial_route.document_title());

        // Focus the active screen's primary input on startup when landing on Chat or Weights.
        match initial_page {
            ActivePage::Chat => {
                let focus = input.read(cx).focus_handle(cx);
                window.focus(&focus, cx);
            }
            ActivePage::Weights => {
                let focus = weights_search_input.read(cx).focus_handle(cx);
                window.focus(&focus, cx);
            }
            ActivePage::Settings => {}
        }

        // Listen for browser Back/Forward history navigation on wasm32.
        let (popstate_guard, route_listener_task) = match browser::listen_popstate() {
            Some((mut rx, guard)) => {
                let task = cx.spawn_in(window, async move |this, cx| {
                    while let Some(raw_path) = rx.next().await {
                        let alive = this
                            .update_in(cx, |view, window, cx| {
                                view.apply_browser_path(&raw_path, window, cx);
                            })
                            .is_ok();
                        if !alive {
                            return;
                        }
                    }
                });
                (Some(guard), Some(task))
            }
            None => (None, None),
        };

        // Subscribe to Enter/Escape events across all text inputs.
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
        let weights_search_sub = cx.subscribe_in(
            &weights_search_input,
            window,
            |this, _input, event: &PromptInputEvent, window, cx| match event {
                PromptInputEvent::Submit => this.submit_weights_search(window, cx),
                PromptInputEvent::Cancel => this.clear_weights_search(window, cx),
            },
        );

        let mut shell = Self {
            page: initial_page,
            state: ChatState::default(),
            weights: WeightsState::default(),
            weights_search: WeightsSearchState::default(),
            conversations: ConversationsState::default(),
            settings: SettingsState::default(),
            narrow_drawer_open: false,
            api_base_url,
            input,
            rename_input,
            system_prompt_input,
            weights_search_input,
            initial_conversation_hydrated: false,
            pending_url_conversation_id,
            _popstate_guard: popstate_guard,
            _route_listener_task: route_listener_task,
            active_stream: None,
            stream_gen: 0,
            weights_status_gen: 0,
            _weights_status_task: None,
            weights_refresh_gen: 0,
            _weights_refresh_task: None,
            weights_search_gen: 0,
            _weights_search_task: None,
            weights_files_gen: 0,
            _weights_files_task: None,
            _weights_poll_task: None,
            weight_mutation_tasks: HashMap::new(),
            conversations_refresh_gen: 0,
            _conversations_refresh_task: None,
            _conversation_mutation_task: None,
            creating_conversation: false,
            deleting_conversation_id: None,
            conversation_detail_gen: 0,
            _conversation_detail_task: None,
            settings_refresh_gen: 0,
            _settings_refresh_task: None,
            _settings_save_task: None,
            settings_toggle_gen: 0,
            _settings_toggle_task: None,
            _subscriptions: vec![
                prompt_sub,
                rename_sub,
                system_prompt_sub,
                weights_search_sub,
            ],
        };
        // Kick off initial backend fetches to hydrate weights status, catalog, settings, and chats.
        shell.refresh_weights_status(cx);
        shell.refresh_weights(cx);
        shell.refresh_settings(window, cx);
        shell.refresh_conversations(cx);
        shell
    }

    /// Switches between [`ActivePage::Chat`], [`ActivePage::Weights`], and [`ActivePage::Settings`],
    /// pushing the new canonical browser URL and refreshing backend state for the selected page.
    pub(super) fn set_page(
        &mut self,
        page: ActivePage,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.page == page {
            return;
        }
        self.activate_page(page, window, cx);
        self.sync_browser_route(false);
    }

    /// Updates the active page, dismisses any narrow drawer, restores composer focus on Chat, and
    /// refreshes data for `page` without mutating browser history.
    fn activate_page(&mut self, page: ActivePage, window: &mut Window, cx: &mut Context<Self>) {
        // Switch active tab and dismiss any open narrow drawer before refreshing target page data.
        self.page = page;
        self.narrow_drawer_open = false;
        match page {
            ActivePage::Chat => {
                let focus = self.input.read(cx).focus_handle(cx);
                window.focus(&focus, cx);
                self.refresh_weights_status(cx);
                self.refresh_conversations(cx);
            }
            ActivePage::Weights => {
                let focus = self.weights_search_input.read(cx).focus_handle(cx);
                window.focus(&focus, cx);
                self.refresh_weights(cx);
            }
            ActivePage::Settings => {
                self.refresh_weights(cx);
                self.refresh_settings(window, cx);
            }
        }
        cx.notify();
    }

    /// Synchronizes the browser URL and document title with the current active page and active
    /// conversation, using `replaceState` when `replace` is `true` or `pushState` otherwise.
    pub(super) fn sync_browser_route(&self, replace: bool) {
        let route = AppRoute::for_page(self.page, self.conversations.active_id.as_deref());
        let path = route.path();
        if replace {
            browser::replace_path(&path);
        } else {
            browser::push_path(&path);
        }
        browser::set_document_title(route.document_title());
    }

    /// Applies a browser `popstate` pathname without pushing a duplicate history entry.
    fn apply_browser_path(
        &mut self,
        raw_path: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (route, needs_replace) = AppRoute::from_path(raw_path);
        if needs_replace {
            browser::replace_path(&route.path());
        }
        browser::set_document_title(route.document_title());

        let target_page = route.page();
        if self.page != target_page {
            self.activate_page(target_page, window, cx);
        }

        // Sync conversation selection when Back/Forward targets /chat or /chat/{id}.
        if let AppRoute::Chat { conversation_id } = route {
            match conversation_id {
                Some(id) if self.conversations.active_id.as_deref() != Some(id.as_str()) => {
                    if self.conversations.load_status != LoadStatus::Loaded {
                        self.pending_url_conversation_id = Some(id);
                    } else if self.conversations.items.iter().any(|item| item.id == id) {
                        self.load_conversation_by_id(id, false, cx);
                    } else {
                        self.handle_missing_url_conversation(cx);
                    }
                }
                None if self.conversations.active_id.is_some() => {
                    self.clear_active_conversation(None);
                }
                _ => {}
            }
        }
        cx.notify();
    }

    /// Cancels any active stream or conversation fetch and clears the active chat thread,
    /// optionally showing `error` in the chat error banner.
    fn clear_active_conversation(&mut self, error: Option<String>) {
        self.initial_conversation_hydrated = true;
        self.pending_url_conversation_id = None;
        self.stream_gen = self.stream_gen.wrapping_add(1);
        self.active_stream = None;
        self.conversation_detail_gen = self.conversation_detail_gen.wrapping_add(1);
        self.conversations.active_id = None;
        self.conversations.renaming_id = None;
        self.state.clear();
        self.state.error = error;
    }

    /// Clears chat selection, shows a clear error banner, and normalizes the URL to `/chat` when a
    /// requested `/chat/{id}` conversation does not exist.
    fn handle_missing_url_conversation(&mut self, cx: &mut Context<Self>) {
        self.clear_active_conversation(Some("Conversation not found.".to_string()));
        if self.page == ActivePage::Chat {
            self.sync_browser_route(true);
        }
        cx.notify();
    }

    /// Fetches `GET /api/weights/status` asynchronously and re-polls every 600 ms while the backend
    /// reports [`EngineStatus::Loading`]; transport errors transition state to
    /// [`ConnectionState::Offline`].
    pub(super) fn refresh_weights_status(&mut self, cx: &mut Context<Self>) {
        self.weights_status_gen = self.weights_status_gen.wrapping_add(1);
        let request_gen = self.weights_status_gen;
        let base_url = self.api_base_url.clone();
        self._weights_status_task = Some(cx.spawn(async move |this, cx| {
            // Query loaded-weights status and apply the updated connection state if still current.
            let result = client::fetch_weights_status(&base_url).await;
            let keep_polling = matches!(&result, Ok(resp) if resp.status == EngineStatus::Loading);
            let is_current = this
                .update(cx, |view, cx| {
                    if view.weights_status_gen != request_gen {
                        return false;
                    }
                    view.state.apply_weights_status(result);
                    cx.notify();
                    true
                })
                .unwrap_or(false);
            // Re-poll while weights are still loading so the badge flips to Ready automatically.
            if is_current && keep_polling {
                cx.background_executor()
                    .timer(Duration::from_millis(600))
                    .await;
                let _ = this.update(cx, |view, cx| {
                    if view.weights_status_gen == request_gen {
                        view.refresh_weights_status(cx);
                    }
                });
            }
        }));
    }

    /// Loads the URL-requested conversation (if present), or the saved `active_conversation_id` /
    /// most recent conversation once on startup after both settings and conversations have loaded.
    pub(super) fn try_restore_initial_conversation(&mut self, cx: &mut Context<Self>) {
        // Wait until both settings and the conversation list have loaded once on startup.
        if self.initial_conversation_hydrated
            || self.conversations.load_status != LoadStatus::Loaded
            || self.settings.load_status != LoadStatus::Loaded
        {
            return;
        }
        self.initial_conversation_hydrated = true;

        // Honor a direct /chat/{id} startup URL before falling back to saved settings.
        if let Some(requested_id) = self.pending_url_conversation_id.take() {
            if self.conversations.items.iter().any(|item| item.id == requested_id) {
                self.load_conversation_by_id(requested_id, false, cx);
            } else {
                self.handle_missing_url_conversation(cx);
            }
            return;
        }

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
            // Update the Chat URL in place without overwriting /weights or /settings on direct load.
            if self.page == ActivePage::Chat {
                self.sync_browser_route(true);
            }
        }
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

impl Focusable for AppShell {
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

impl Render for AppShell {
    /// Renders the full-window application shell combining the top bar with the Chat, Weights, or
    /// Settings page body, adapting layout chrome below 760 px and status pill text below 560 px.
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let viewport_width = effective_viewport_width(window);
        let narrow = viewport_width < 760.0;
        let compact_status = viewport_width < 560.0;

        let topbar = self.render_topbar(narrow, compact_status, cx);
        let body = match self.page {
            ActivePage::Chat => self.render_chat_body(narrow, cx).into_any_element(),
            ActivePage::Weights => self
                .render_weights_body(narrow, compact_status, cx)
                .into_any_element(),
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
