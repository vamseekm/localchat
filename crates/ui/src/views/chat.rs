use gpui::{Context, Div, FontWeight, MouseButton, div, prelude::*, px, rgb, rgba};
use protocol::Role;

use crate::{
    state::{ActivePage, ConnectionState},
    theme,
};

use super::ChatView;

impl ChatView {
    /// Renders the Chat page combining the collapsible left history rail (desktop) or drawer +
    /// title strip (narrow) with the scrollable message thread and bottom prompt composer.
    pub(super) fn render_chat_body(&self, narrow: bool, cx: &mut Context<Self>) -> Div {
        let is_ready = matches!(self.state.connection, ConnectionState::Ready { .. });
        let weights_label = self.active_weights_label().map(str::to_string);
        let message_count = self.state.messages.len();
        let streaming = self.state.streaming;

        // Build either the empty/no-weights guide or the chronological message thread.
        let mut messages_col = div()
            .w_full()
            .max_w(px(720.0))
            .mx_auto()
            .flex()
            .flex_col()
            .gap(px(20.0));

        if self.state.messages.is_empty() {
            let mut empty = div()
                .pt(px(48.0))
                .flex()
                .flex_col()
                .items_start()
                .gap(px(8.0))
                .child(
                    div()
                        .text_size(px(15.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(theme::TEXT_PRIMARY))
                        .child("Local chat"),
                )
                .child(
                    div()
                        .text_size(px(13.5))
                        .text_color(rgb(theme::TEXT_MUTED))
                        .child(if is_ready {
                            "Type a prompt below and press Enter. Conversations are saved automatically on this device."
                        } else {
                            "No local weights are loaded yet. Open Weights to download from Hugging Face."
                        }),
                );

            if !is_ready {
                empty = empty.child(
                    div()
                        .id("empty-open-weights")
                        .mt(px(4.0))
                        .h(px(32.0))
                        .px(px(12.0))
                        .rounded(px(8.0))
                        .bg(rgb(theme::BG_SURFACE))
                        .border_1()
                        .border_color(rgb(theme::BORDER_STRONG))
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px(12.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(theme::TEXT_PRIMARY))
                        .cursor_pointer()
                        .hover(|style| style.bg(rgb(theme::BG_ELEVATED)))
                        .on_mouse_up(
                            MouseButton::Left,
                            cx.listener(|this, _, window, cx| {
                                this.set_page(ActivePage::Weights, window, cx)
                            }),
                        )
                        .child("Open Weights"),
                );
            }
            messages_col = messages_col.child(empty);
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
                            msg.weights_name.clone().or_else(|| weights_label.clone())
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
                                    .child("Assistant"),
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

        let inset_x = if narrow { px(14.0) } else { px(20.0) };
        let chat_scroll = div()
            .id("chat-scroll")
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_y_scroll()
            .px(inset_x)
            .py(if narrow { px(18.0) } else { px(24.0) })
            .child(messages_col);

        // Build the bottom composer bar with Send or Stop depending on stream state.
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

        let composer_hint = if narrow {
            "Enter to send"
        } else {
            "Enter to send · Saved automatically"
        };

        let composer = div()
            .w_full()
            .border_t_1()
            .border_color(rgb(theme::BORDER_SUBTLE))
            .bg(rgb(theme::BG_CANVAS))
            .px(inset_x)
            .pt(if narrow { px(12.0) } else { px(14.0) })
            .pb(if narrow { px(14.0) } else { px(16.0) })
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
                            .child(composer_hint)
                            .child(self.backend_display_label()),
                    ),
            );

        // Assemble desktop sidebar or narrow title bar plus optional mobile overlay drawer.
        let mut chat_pane = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .h_full();
        if narrow {
            chat_pane = chat_pane.child(self.render_narrow_conversation_bar(cx));
        }
        chat_pane = chat_pane.child(chat_scroll).child(composer);

        let mut row = div()
            .relative()
            .flex()
            .flex_row()
            .flex_1()
            .min_h_0()
            .w_full();

        if !narrow && self.conversations.sidebar_open {
            row = row.child(self.render_sidebar(false, cx));
        }
        row = row.child(chat_pane);

        if narrow && self.narrow_drawer_open {
            row = row.child(
                div()
                    .id("narrow-drawer-backdrop")
                    .absolute()
                    .inset_0()
                    .bg(rgba(0x0000008c))
                    .flex()
                    .flex_row()
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            this.narrow_drawer_open = false;
                            cx.notify();
                        }),
                    )
                    .child(
                        div()
                            .h_full()
                            .on_mouse_up(MouseButton::Left, |_, _, cx| {
                                cx.stop_propagation();
                            })
                            .child(self.render_sidebar(true, cx)),
                    ),
            );
        }

        row
    }
}
