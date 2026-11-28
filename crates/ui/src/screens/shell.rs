use std::time::Duration;

use gpui::{
    Context, Entity, FocusHandle, Focusable, Subscription, Task, Window, div, prelude::*, rgb,
};
use protocol::EngineStatus;

use crate::{
    client::{self, AbortGuard},
    input::{PromptInput, PromptInputEvent},
    state::{
        ActivePage, ChatState, ConnectionState, ConversationsState, SettingsState, WeightsState,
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
    pub(super) conversations: ConversationsState,
    pub(super) settings: SettingsState,
    pub(super) narrow_drawer_open: bool,
    pub(super) api_base_url: String,
    pub(super) input: Entity<PromptInput>,
    pub(super) rename_input: Entity<PromptInput>,
    pub(super) system_prompt_input: Entity<PromptInput>,
    initial_conversation_hydrated: bool,
    pub(super) active_stream: Option<ActiveStream>,
    _health_task: Option<Task<()>>,
    pub(super) _weights_task: Option<Task<()>>,
    pub(super) _weights_poll_task: Option<Task<()>>,
    pub(super) _conversations_task: Option<Task<()>>,
    pub(super) _conversation_detail_task: Option<Task<()>>,
    pub(super) _settings_task: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl AppShell {
    /// Creates the root [`AppShell`], focuses the prompt input, subscribes to keyboard actions,
    /// and starts initial health, weights, settings, and conversation list fetches.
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

        let mut shell = Self {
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
        shell.refresh_health(cx);
        shell.refresh_weights(cx);
        shell.refresh_settings(window, cx);
        shell.refresh_conversations(cx);
        shell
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
    pub(super) fn refresh_health(&mut self, cx: &mut Context<Self>) {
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

    /// Loads the saved `active_conversation_id` (or the most recent conversation) once on startup
    /// after both settings and conversation summaries have loaded.
    pub(super) fn try_restore_initial_conversation(&mut self, cx: &mut Context<Self>) {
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
