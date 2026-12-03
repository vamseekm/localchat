use std::collections::HashMap;
use std::time::Duration;

use futures::StreamExt;
use gpui::{Context, Entity, FocusHandle, Focusable, Subscription, Task, Window, prelude::*, rgb};
use protocol::EngineStatus;

use crate::{
    browser,
    client::{self, AbortGuard},
    components::vstack,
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

/// Generation-guarded GPUI async task slot so newer requests supersede older ones cleanly.
#[derive(Default)]
pub(super) struct TaskSlot {
    generation: u64,
    task: Option<Task<()>>,
}

impl TaskSlot {
    /// Advances the generation counter, drops any active task, and returns the new generation.
    pub(super) fn bump(&mut self) -> u64 {
        self.generation = self.generation.wrapping_add(1);
        self.task = None;
        self.generation
    }

    /// Advances the generation counter without dropping an in-flight task.
    pub(super) fn invalidate(&mut self) {
        self.generation = self.generation.wrapping_add(1);
    }

    /// Advances the generation counter and stores the task produced by `spawn`.
    pub(super) fn replace(&mut self, spawn: impl FnOnce(u64) -> Task<()>) {
        let generation = self.bump();
        self.task = Some(spawn(generation));
    }

    /// Returns `true` when `generation` still matches this slot's latest generation.
    pub(super) fn is_current(&self, generation: u64) -> bool {
        self.generation == generation
    }
}

/// Moves window focus to `input`.
pub(super) fn focus_input(
    input: &Entity<PromptInput>,
    window: &mut Window,
    cx: &mut Context<AppShell>,
) {
    let focus = input.read(cx).focus_handle(cx);
    window.focus(&focus, cx);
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
    weights_status: TaskSlot,
    pub(super) weights_refresh: TaskSlot,
    pub(super) weights_search_slot: TaskSlot,
    pub(super) weights_files: TaskSlot,
    pub(super) _weights_poll_task: Option<Task<()>>,
    pub(super) weight_mutation_tasks: HashMap<String, Task<()>>,
    pub(super) conversations_refresh: TaskSlot,
    pub(super) _conversation_mutation_task: Option<Task<()>>,
    pub(super) creating_conversation: bool,
    pub(super) deleting_conversation_id: Option<String>,
    pub(super) conversation_detail: TaskSlot,
    pub(super) settings_refresh: TaskSlot,
    pub(super) _settings_save_task: Option<Task<()>>,
    pub(super) settings_toggle: TaskSlot,
    _subscriptions: Vec<Subscription>,
}

impl AppShell {
    /// Creates the root [`AppShell`], focuses the prompt input, subscribes to keyboard actions,
    /// and starts initial health, weights, settings, and conversation list fetches.
    pub fn new(api_base_url: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        // Initialize focusable text inputs for chat prompt, inline rename, system prompt, and weights search.
        let mk = |ph: &'static str, cx: &mut Context<Self>| cx.new(|cx| PromptInput::new(ph, cx));
        let input = mk("Type a prompt...", cx);
        let rename_input = mk("Conversation title...", cx);
        let system_prompt_input = mk("Optional default instructions for replies...", cx);
        let search_ph = "Search Hugging Face GGUF models (e.g. gemma-3, qwen3.5, llama)...";
        let weights_search_input = mk(search_ph, cx);

        // Resolve the starting page and optional conversation ID from the browser URL (wasm32).
        let default_route = AppRoute::Chat {
            conversation_id: None,
        };
        let (initial_route, needs_replace) =
            browser::current_path().map_or((default_route, false), |raw| AppRoute::from_path(&raw));
        let initial_page = initial_route.page();
        let pending_url_conversation_id = initial_route.conversation_id().map(str::to_string);
        if needs_replace {
            browser::replace_path(&initial_route.path());
        }
        browser::set_document_title(initial_route.document_title());

        // Focus the active screen's primary input on startup when landing on Chat or Weights.
        match initial_page {
            ActivePage::Chat => focus_input(&input, window, cx),
            ActivePage::Weights => focus_input(&weights_search_input, window, cx),
            ActivePage::Settings => {}
        }

        // Listen for browser Back/Forward history navigation on wasm32.
        let (popstate_guard, route_listener_task) = browser::listen_popstate()
            .map(|(mut rx, guard)| {
                let task = cx.spawn_in(window, async move |this, cx| {
                    while let Some(raw_path) = rx.next().await {
                        if this
                            .update_in(cx, |v, w, cx| v.apply_browser_path(&raw_path, w, cx))
                            .is_err()
                        {
                            return;
                        }
                    }
                });
                (Some(guard), Some(task))
            })
            .unwrap_or((None, None));

        // Subscribe to Enter/Escape events across all text inputs.
        type InputAction = fn(&mut AppShell, &mut Window, &mut Context<AppShell>);
        let bindings: [(&Entity<PromptInput>, InputAction, Option<InputAction>); 4] = [
            (&input, Self::send_current_prompt, None),
            (
                &rename_input,
                Self::commit_rename,
                Some(Self::cancel_rename),
            ),
            (&system_prompt_input, Self::save_settings, None),
            (
                &weights_search_input,
                Self::submit_weights_search,
                Some(Self::clear_weights_search),
            ),
        ];
        let subscriptions = bindings
            .into_iter()
            .map(|(target, on_submit, on_cancel)| {
                cx.subscribe_in(target, window, move |this, _, event, w, cx| match event {
                    PromptInputEvent::Submit => on_submit(this, w, cx),
                    PromptInputEvent::Cancel => {
                        if let Some(cancel) = on_cancel {
                            cancel(this, w, cx);
                        }
                    }
                })
            })
            .collect();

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
            weights_status: TaskSlot::default(),
            weights_refresh: TaskSlot::default(),
            weights_search_slot: TaskSlot::default(),
            weights_files: TaskSlot::default(),
            _weights_poll_task: None,
            weight_mutation_tasks: HashMap::new(),
            conversations_refresh: TaskSlot::default(),
            _conversation_mutation_task: None,
            creating_conversation: false,
            deleting_conversation_id: None,
            conversation_detail: TaskSlot::default(),
            settings_refresh: TaskSlot::default(),
            _settings_save_task: None,
            settings_toggle: TaskSlot::default(),
            _subscriptions: subscriptions,
        };
        // Kick off initial backend fetches to hydrate weights status, catalog, settings, and chats.
        shell.refresh_weights_status(cx);
        shell.refresh_weights(cx);
        shell.refresh_settings(window, cx);
        shell.refresh_conversations(cx);
        shell
    }

    /// Advances the stream generation counter and drops any active SSE stream.
    pub(super) fn cancel_active_stream(&mut self) {
        self.stream_gen = self.stream_gen.wrapping_add(1);
        self.active_stream = None;
    }

    /// Runs an async `fetch` in `slot`, invoking `apply` and notifying GPUI only if still current.
    pub(super) fn spawn_in_slot<T, Fut>(
        &mut self,
        slot: fn(&mut Self) -> &mut TaskSlot,
        fetch: Fut,
        apply: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) where
        T: 'static,
        Fut: std::future::Future<Output = T> + 'static,
    {
        let generation = slot(self).bump();
        let task = cx.spawn(async move |this, cx| {
            let result = fetch.await;
            let _ = this.update(cx, |view, cx| {
                if slot(view).is_current(generation) {
                    apply(view, result, cx);
                    cx.notify();
                }
            });
        });
        slot(self).task = Some(task);
    }

    /// Stops any active stream and resets transient startup/rename session flags.
    pub(super) fn reset_chat_session(&mut self) {
        self.initial_conversation_hydrated = true;
        self.pending_url_conversation_id = None;
        self.creating_conversation = false;
        self.cancel_active_stream();
        self.conversations.renaming_id = None;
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
                focus_input(&self.input, window, cx);
                self.refresh_weights_status(cx);
                self.refresh_conversations(cx);
            }
            ActivePage::Weights => {
                focus_input(&self.weights_search_input, window, cx);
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

    /// Synchronizes the browser URL only when currently viewing the Chat page.
    pub(super) fn sync_chat_route(&self, replace: bool) {
        if self.page == ActivePage::Chat {
            self.sync_browser_route(replace);
        }
    }

    /// Applies a browser `popstate` pathname without pushing a duplicate history entry.
    fn apply_browser_path(&mut self, raw_path: &str, window: &mut Window, cx: &mut Context<Self>) {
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
                    } else {
                        self.open_url_conversation(id, cx);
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

    /// Opens URL-requested conversation `id` when present in the loaded list, or clears with error.
    fn open_url_conversation(&mut self, id: String, cx: &mut Context<Self>) {
        if self.conversations.items.iter().any(|item| item.id == id) {
            self.load_conversation_by_id(id, false, cx);
        } else {
            self.clear_active_conversation(Some("Conversation not found.".to_string()));
            self.sync_chat_route(true);
            cx.notify();
        }
    }

    /// Cancels any active stream or conversation fetch and clears the active chat thread,
    /// optionally showing `error` in the chat error banner.
    fn clear_active_conversation(&mut self, error: Option<String>) {
        self.reset_chat_session();
        self.conversation_detail.bump();
        self.conversations.active_id = None;
        self.state.clear();
        self.state.error = error;
    }

    /// Fetches `GET /api/weights/status` asynchronously and re-polls every 600 ms while the backend
    /// reports [`EngineStatus::Loading`]; transport errors transition state to
    /// [`ConnectionState::Offline`].
    pub(super) fn refresh_weights_status(&mut self, cx: &mut Context<Self>) {
        let base_url = self.api_base_url.clone();
        self.spawn_in_slot(
            |s| &mut s.weights_status,
            async move { client::fetch_weights_status(&base_url).await },
            |view, result, cx| {
                let keep_polling =
                    matches!(&result, Ok(resp) if resp.status == EngineStatus::Loading);
                view.state.apply_weights_status(result);
                // Re-poll while weights are still loading so the badge flips to Ready automatically.
                if keep_polling {
                    let timer = cx.background_executor().timer(Duration::from_millis(600));
                    view.spawn_in_slot(
                        |s| &mut s.weights_status,
                        timer,
                        |view, (), cx| view.refresh_weights_status(cx),
                        cx,
                    );
                }
            },
            cx,
        );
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
            self.open_url_conversation(requested_id, cx);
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
            self.sync_chat_route(true);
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

        vstack(0.0)
            .size_full()
            .bg(rgb(theme::BG_CANVAS))
            .text_color(rgb(theme::TEXT_PRIMARY))
            .child(topbar)
            .child(body)
    }
}
