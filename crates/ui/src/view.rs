use futures::StreamExt;
use gpui::{
    Context, Entity, FocusHandle, Focusable, FontWeight, MouseButton, Subscription, Task, Window,
    div, prelude::*, px, rgb,
};
use protocol::{Role, StreamEvent};

use crate::{
    client::{self, AbortGuard},
    input::{PromptInput, PromptInputEvent},
    state::{ChatState, ConnectionState},
    theme,
};

struct ActiveStream {
    _task: Task<()>,
    _abort: AbortGuard,
}

pub struct ChatView {
    state: ChatState,
    api_base_url: String,
    input: Entity<PromptInput>,
    active_stream: Option<ActiveStream>,
    _health_task: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl ChatView {
    pub fn new(api_base_url: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| PromptInput::new("Ask the local model...", cx));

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
            state: ChatState::default(),
            api_base_url,
            input,
            active_stream: None,
            _health_task: None,
            _subscriptions: vec![subscription],
        };
        view.refresh_health(cx);
        view
    }

    fn refresh_health(&mut self, cx: &mut Context<Self>) {
        let base_url = self.api_base_url.clone();
        self._health_task = Some(cx.spawn(async move |this, cx| {
            let result = client::fetch_health(&base_url).await;
            let _ = this.update(cx, |view, cx| {
                view.state.apply_health(result);
                cx.notify();
            });
        }));
    }

    fn send_current_prompt(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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

    fn stop_streaming(&mut self, cx: &mut Context<Self>) {
        self.active_stream = None;
        self.state.stop_streaming();
        cx.notify();
    }

    fn clear_chat(&mut self, cx: &mut Context<Self>) {
        self.active_stream = None;
        self.state.clear();
        cx.notify();
    }

    fn backend_display_label(&self) -> String {
        if self.api_base_url.is_empty() {
            "same-origin".to_string()
        } else {
            self.api_base_url
                .trim_start_matches("http://")
                .trim_start_matches("https://")
                .to_string()
        }
    }

    fn active_model_label(&self) -> Option<&str> {
        match &self.state.connection {
            ConnectionState::Ready { model_name } => Some(model_name.as_str()),
            _ => None,
        }
    }
}

impl Focusable for ChatView {
    fn focus_handle(&self, cx: &gpui::App) -> FocusHandle {
        self.input.read(cx).focus_handle(cx)
    }
}

impl Render for ChatView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let is_ready = matches!(self.state.connection, ConnectionState::Ready { .. });
        let status_dot_color = if is_ready {
            rgb(theme::STATUS_READY)
        } else {
            rgb(theme::STATUS_OFFLINE)
        };
        let status_label = self.state.status_label();
        let model_label = self.active_model_label().map(str::to_string);
        let message_count = self.state.messages.len();
        let streaming = self.state.streaming;

        let topbar = div()
            .h(px(52.0))
            .w_full()
            .px(px(20.0))
            .bg(rgb(theme::BG_SURFACE))
            .border_b_1()
            .border_color(rgb(theme::BORDER_SUBTLE))
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(12.0))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(12.0))
                    .min_w_0()
                    .child(
                        div()
                            .text_size(px(15.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(theme::TEXT_PRIMARY))
                            .child("lchat"),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(7.0))
                            .px(px(10.0))
                            .py(px(4.0))
                            .rounded_full()
                            .bg(rgb(theme::BG_ELEVATED))
                            .border_1()
                            .border_color(rgb(theme::BORDER_SUBTLE))
                            .text_size(px(12.0))
                            .text_color(rgb(theme::TEXT_SECONDARY))
                            .child(div().size(px(6.0)).rounded_full().bg(status_dot_color))
                            .child(status_label),
                    ),
            )
            .child(
                div()
                    .id("clear-button")
                    .h(px(30.0))
                    .px(px(11.0))
                    .rounded(px(7.0))
                    .border_1()
                    .border_color(rgb(theme::BORDER_SUBTLE))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(12.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(rgb(theme::TEXT_MUTED))
                    .cursor_pointer()
                    .hover(|style| {
                        style
                            .bg(rgb(theme::BG_ELEVATED))
                            .text_color(rgb(theme::TEXT_PRIMARY))
                    })
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| this.clear_chat(cx)),
                    )
                    .child("Clear"),
            );

        let mut messages_col = div()
            .w_full()
            .max_w(px(720.0))
            .mx_auto()
            .flex()
            .flex_col()
            .gap(px(20.0));

        if self.state.messages.is_empty() {
            messages_col = messages_col.child(
                div()
                    .pt(px(48.0))
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(
                        div()
                            .text_size(px(15.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(theme::TEXT_PRIMARY))
                            .child("Local model chat"),
                    )
                    .child(
                        div()
                            .text_size(px(13.5))
                            .text_color(rgb(theme::TEXT_MUTED))
                            .child("Type a prompt below and press Enter to stream a reply from your local backend."),
                    ),
            );
        } else {
            for (idx, msg) in self.state.messages.iter().enumerate() {
                let is_last = idx + 1 == message_count;
                let item = match msg.role {
                    Role::User => div()
                        .flex()
                        .flex_col()
                        .gap(px(6.0))
                        .child(
                            div()
                                .text_size(px(12.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(theme::TEXT_PRIMARY))
                                .child("You"),
                        )
                        .child(
                            div()
                                .w_full()
                                .bg(rgb(theme::BG_SURFACE))
                                .border_1()
                                .border_color(rgb(theme::BORDER_SUBTLE))
                                .rounded(px(10.0))
                                .px(px(14.0))
                                .py(px(12.0))
                                .text_size(px(14.0))
                                .line_height(px(22.0))
                                .text_color(rgb(theme::TEXT_PRIMARY))
                                .child(msg.content.clone()),
                        ),
                    Role::Assistant => {
                        let meta = if streaming && is_last {
                            Some("Streaming reply...".to_string())
                        } else {
                            model_label.clone()
                        };
                        let mut header = div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(8.0))
                            .text_size(px(12.0))
                            .child(
                                div()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(theme::TEXT_SECONDARY))
                                    .child("Model"),
                            );
                        if let Some(meta_text) = meta {
                            header = header
                                .child(div().text_color(rgb(theme::TEXT_MUTED)).child("·"))
                                .child(div().text_color(rgb(theme::TEXT_MUTED)).child(meta_text));
                        }
                        let body_text = if msg.content.is_empty() && streaming && is_last {
                            "...".to_string()
                        } else {
                            msg.content.clone()
                        };
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(6.0))
                            .child(header)
                            .child(
                                div()
                                    .w_full()
                                    .px(px(2.0))
                                    .text_size(px(14.0))
                                    .line_height(px(22.0))
                                    .text_color(rgb(theme::TEXT_PRIMARY))
                                    .child(body_text),
                            )
                    }
                };
                messages_col = messages_col.child(item);
            }
        }

        if let Some(error) = &self.state.error {
            messages_col = messages_col.child(
                div()
                    .w_full()
                    .bg(rgb(theme::BG_ELEVATED))
                    .border_1()
                    .border_color(rgb(theme::BORDER_STRONG))
                    .rounded(px(8.0))
                    .px(px(12.0))
                    .py(px(10.0))
                    .text_size(px(13.0))
                    .text_color(rgb(theme::TEXT_SECONDARY))
                    .child(format!("Error: {error}")),
            );
        }

        let chat_scroll = div()
            .id("chat-scroll")
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_y_scroll()
            .px(px(20.0))
            .py(px(24.0))
            .child(messages_col);

        let action_button = if streaming {
            div()
                .id("stop-button")
                .h(px(34.0))
                .px(px(14.0))
                .rounded(px(8.0))
                .bg(rgb(theme::BG_STOP))
                .border_1()
                .border_color(rgb(theme::BORDER_STRONG))
                .flex()
                .flex_row()
                .items_center()
                .gap(px(7.0))
                .text_size(px(13.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(theme::TEXT_PRIMARY))
                .cursor_pointer()
                .hover(|style| style.bg(rgb(theme::BORDER_STRONG)))
                .on_mouse_up(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| this.stop_streaming(cx)),
                )
                .child(div().size(px(8.0)).rounded(px(1.5)).bg(rgb(theme::TEXT_PRIMARY)))
                .child("Stop")
        } else {
            div()
                .id("send-button")
                .h(px(34.0))
                .px(px(14.0))
                .rounded(px(8.0))
                .bg(rgb(theme::PRIMARY_BUTTON_BG))
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(13.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(theme::PRIMARY_BUTTON_TEXT))
                .cursor_pointer()
                .hover(|style| style.bg(rgb(theme::TEXT_SECONDARY)))
                .on_mouse_up(
                    MouseButton::Left,
                    cx.listener(|this, _, window, cx| this.send_current_prompt(window, cx)),
                )
                .child("Send")
        };

        let composer = div()
            .w_full()
            .border_t_1()
            .border_color(rgb(theme::BORDER_SUBTLE))
            .bg(rgb(theme::BG_CANVAS))
            .px(px(20.0))
            .pt(px(14.0))
            .pb(px(16.0))
            .child(
                div()
                    .w_full()
                    .max_w(px(720.0))
                    .mx_auto()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(
                        div()
                            .w_full()
                            .bg(rgb(theme::BG_SURFACE))
                            .border_1()
                            .border_color(rgb(theme::BORDER_STRONG))
                            .rounded(px(12.0))
                            .px(px(12.0))
                            .py(px(8.0))
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(10.0))
                            .child(self.input.clone())
                            .child(action_button),
                    )
                    .child(
                        div()
                            .w_full()
                            .px(px(2.0))
                            .flex()
                            .flex_row()
                            .justify_between()
                            .text_size(px(11.5))
                            .text_color(rgb(theme::TEXT_MUTED))
                            .child("Enter to send · Same GPUI view on desktop and web")
                            .child(self.backend_display_label()),
                    ),
            );

        div()
            .flex()
            .flex_col()
            .size_full()
            .bg(rgb(theme::BG_CANVAS))
            .text_color(rgb(theme::TEXT_PRIMARY))
            .child(topbar)
            .child(chat_scroll)
            .child(composer)
    }
}
