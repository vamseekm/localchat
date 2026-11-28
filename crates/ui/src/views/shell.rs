use std::time::Duration;

use futures::StreamExt;
use gpui::{
    Context, Entity, FocusHandle, Focusable, Subscription, Task, Window, div, prelude::*, rgb,
};
use protocol::{EngineStatus, StreamEvent, WeightsResponse};

use crate::{
    client::{self, AbortGuard},
    input::{PromptInput, PromptInputEvent},
    state::{ActivePage, ChatState, ConnectionState, WeightsState},
    theme,
};

struct ActiveStream {
    _task: Task<()>,
    _abort: AbortGuard,
}

/// Root GPUI view coordinating the top bar, Chat page, and Weights download page.
pub struct ChatView {
    pub(super) page: ActivePage,
    pub(super) state: ChatState,
    pub(super) weights: WeightsState,
    pub(super) api_base_url: String,
    pub(super) input: Entity<PromptInput>,
    active_stream: Option<ActiveStream>,
    _health_task: Option<Task<()>>,
    _weights_task: Option<Task<()>>,
    _weights_poll_task: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl ChatView {
    /// Creates the root [`ChatView`], focuses the prompt input, subscribes to `Enter` submissions,
    /// and triggers initial `GET /api/health` and `GET /api/weights` fetches against `api_base_url`.
    pub fn new(api_base_url: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| PromptInput::new("Type a prompt...", cx));

        // Focus prompt input on startup so users can type immediately.
        let input_focus = input.read(cx).focus_handle(cx);
        window.focus(&input_focus, cx);

        let subscription = cx.subscribe_in(
            &input,
            window,
            |this, _input, event: &PromptInputEvent, window, cx| match event {
                PromptInputEvent::Submit => this.send_current_prompt(window, cx),
            },
        );

        let mut view = Self {
            page: ActivePage::Chat,
            state: ChatState::default(),
            weights: WeightsState::default(),
            api_base_url,
            input,
            active_stream: None,
            _health_task: None,
            _weights_task: None,
            _weights_poll_task: None,
            _subscriptions: vec![subscription],
        };
        view.refresh_health(cx);
        view.refresh_weights(cx);
        view
    }

    /// Switches between [`ActivePage::Chat`] and [`ActivePage::Weights`], restoring input focus and
    /// refreshing backend health or weights state for the newly selected page.
    pub(super) fn set_page(
        &mut self,
        page: ActivePage,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.page == page {
            return;
        }
        self.page = page;
        match page {
            ActivePage::Chat => {
                let focus = self.input.read(cx).focus_handle(cx);
                window.focus(&focus, cx);
                self.refresh_health(cx);
            }
            ActivePage::Weights => {
                self.refresh_weights(cx);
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
            let result = client::fetch_health(&base_url).await;
            let keep_polling = matches!(&result, Ok(resp) if resp.status == EngineStatus::Loading);
            let _ = this.update(cx, |view, cx| {
                view.state.apply_health(result);
                cx.notify();
            });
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
        if !self.weights.has_active_downloads() {
            self._weights_poll_task = None;
            return;
        }
        if self._weights_poll_task.is_some() {
            return;
        }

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
            });
        }));
    }

    /// Requests `POST /api/weights/{weight_id}/load` to activate downloaded GGUF weights, refreshing
    /// chat health status on success or displaying the error banner on failure.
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
                }
            });
        }));
    }

    /// Submits the current non-blank prompt text to `POST /api/chat`, clears the input box, and
    /// streams incoming [`StreamEvent`] items into [`ChatState`]; ignores blank or concurrent sends.
    ///
    /// Stream errors from the client or backend are surfaced in `self.state.error`.
    pub(super) fn send_current_prompt(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let prompt = self.input.read(cx).text();
        let Some(request) = self.state.begin_send(&prompt) else {
            return;
        };

        self.input.update(cx, |input, cx| input.clear(window, cx));
        cx.notify();

        let base_url = self.api_base_url.clone();
        let (mut rx, abort_guard) = client::stream_chat(base_url, request);
        let task = cx.spawn(async move |this, cx| {
            let mut finished = false;
            while let Some(event) = rx.next().await {
                if matches!(event, StreamEvent::Done | StreamEvent::Error(_)) {
                    finished = true;
                }
                let updated = this.update(cx, |view, cx| {
                    view.state.apply_stream_event(event);
                    if !view.state.streaming {
                        view.active_stream = None;
                    }
                    cx.notify();
                });
                if updated.is_err() {
                    return;
                }
            }
            if !finished {
                let _ = this.update(cx, |view, cx| {
                    if view.state.streaming {
                        view.state.apply_stream_event(StreamEvent::Done);
                    }
                    view.active_stream = None;
                    cx.notify();
                });
            }
        });

        self.active_stream = Some(ActiveStream {
            _task: task,
            _abort: abort_guard,
        });
    }

    /// Cancels any active chat stream by dropping its [`AbortGuard`] and marks streaming stopped.
    pub(super) fn stop_streaming(&mut self, cx: &mut Context<Self>) {
        self.active_stream = None;
        self.state.stop_streaming();
        cx.notify();
    }

    /// Cancels any active chat stream and clears conversation history and errors.
    pub(super) fn clear_chat(&mut self, cx: &mut Context<Self>) {
        self.active_stream = None;
        self.state.clear();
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

impl Render for ChatView {
    /// Renders the full-window application shell combining the top bar with either the Chat or
    /// Weights page body.
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let topbar = self.render_topbar(cx);
        let body = match self.page {
            ActivePage::Chat => self.render_chat_body(cx).into_any_element(),
            ActivePage::Weights => self.render_weights_body(cx).into_any_element(),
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
