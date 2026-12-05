use gpui::{Context, Div, FontWeight, MouseButton, Stateful, div, prelude::*, px, rgb, rgba};
use protocol::{ParsedMessage, Role};

use crate::{
    components::{
        ClickExt, DivExt, bold_label, error_banner, hstack, muted_label, outline_button,
        primary_button, secondary_button, status_dot, text_label, vstack,
    },
    state::{
        ActivePage, ConnectionState, DisplayMessage, ToggleSettingField, thinking_tail_preview,
    },
    theme,
};

use super::super::AppShell;

const THINKING_PREVIEW_LINES: usize = 3;
const THINKING_PREVIEW_CHARS_DESKTOP: usize = 112;
const THINKING_PREVIEW_CHARS_NARROW: usize = 52;

impl AppShell {
    /// Renders the Chat page combining the collapsible left history rail (desktop) or drawer +
    /// title strip (narrow) with the scrollable message thread and bottom prompt composer.
    pub(in crate::screens) fn render_chat_body(&self, narrow: bool, cx: &mut Context<Self>) -> Div {
        let needs_weights = matches!(self.state.connection, ConnectionState::NoWeights);
        let inline_error = self
            .state
            .error
            .as_ref()
            .map(|error| format!("Error: {error}"))
            .or_else(|| self.state.connection_error());
        let message_count = self.state.messages.len();
        let streaming = self.state.streaming;

        // Build either the quiet empty state (with Open Weights when unloaded) or the thread.
        let messages_col = vstack(20.0)
            .w_full()
            .max_w(px(720.0))
            .mx_auto()
            .when(self.state.messages.is_empty() && needs_weights, |el| {
                el.child(self.render_empty_weights_action(cx))
            })
            .children(self.state.messages.iter().enumerate().map(|(idx, msg)| {
                let is_last = idx + 1 == message_count;
                match msg.role {
                    Role::User => render_user_message(msg),
                    Role::Assistant => {
                        self.render_assistant_message(idx, msg, streaming && is_last, narrow, cx)
                    }
                }
            }))
            .when_some(inline_error, |el, error| el.child(error_banner(error)));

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

        let composer = self.render_composer(narrow, streaming, inset_x, cx);

        // Assemble desktop sidebar or narrow title bar plus optional mobile overlay drawer.
        let chat_pane = vstack(0.0)
            .flex_1()
            .min_w_0()
            .min_h_0()
            .h_full()
            .when(narrow, |el| {
                el.child(self.render_narrow_conversation_bar(cx))
            })
            .child(chat_scroll)
            .child(composer);

        div()
            .relative()
            .flex()
            .flex_row()
            .flex_1()
            .min_h_0()
            .w_full()
            .when(!narrow && self.conversations.sidebar_open, |el| {
                el.child(self.render_sidebar(false, cx))
            })
            .child(chat_pane)
            .when(narrow && self.narrow_drawer_open, |el| {
                el.child(self.render_narrow_drawer(cx))
            })
    }

    /// Renders a single direct `Open Weights` action on an empty chat when no weights are loaded.
    fn render_empty_weights_action(&self, cx: &mut Context<Self>) -> Div {
        div().pt(px(48.0)).flex().items_start().child(
            outline_button("empty-open-weights", "Open Weights", 12.0)
                .bg(rgb(theme::BG_SURFACE))
                .border_color(rgb(theme::BORDER_STRONG))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(theme::TEXT_PRIMARY))
                .on_press_win(cx, |this, window, cx| {
                    this.set_page(ActivePage::Weights, window, cx)
                }),
        )
    }

    /// Renders one assistant message with an optional thinking block and answer text.
    fn render_assistant_message(
        &self,
        idx: usize,
        msg: &DisplayMessage,
        is_streaming_last: bool,
        narrow: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let parsed = ParsedMessage::parse(&msg.content);
        let is_live_thinking = is_streaming_last && parsed.thinking_open;
        let has_thinking = parsed.thinking.is_some() || is_live_thinking;

        let body_text = if !parsed.answer.is_empty() {
            Some(parsed.answer.clone())
        } else if is_streaming_last && !has_thinking {
            Some("...".to_string())
        } else {
            None
        };

        vstack(8.0)
            .when(has_thinking, |el| {
                el.child(self.render_thinking_block(
                    idx,
                    &parsed,
                    msg.thinking_expanded,
                    is_live_thinking,
                    narrow,
                    cx,
                ))
            })
            .when_some(body_text, |el, text| {
                el.child(
                    text_label(14.0, theme::TEXT_PRIMARY, text)
                        .w_full()
                        .px(px(2.0))
                        .line_height(px(22.0)),
                )
            })
    }

    /// Renders the minimal left-rail thinking block showing the last few lines by default with
    /// click-to-expand for the full reasoning text.
    fn render_thinking_block(
        &self,
        idx: usize,
        parsed: &ParsedMessage,
        thinking_expanded: bool,
        is_live_thinking: bool,
        narrow: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let preview_chars = if narrow {
            THINKING_PREVIEW_CHARS_NARROW
        } else {
            THINKING_PREVIEW_CHARS_DESKTOP
        };
        let preview = parsed
            .thinking
            .as_deref()
            .map(|thought| thinking_tail_preview(thought, THINKING_PREVIEW_LINES, preview_chars));
        let can_expand = preview.as_ref().is_some_and(|p| p.truncated);
        let expanded = thinking_expanded && can_expand;

        let indicator = if is_live_thinking {
            status_dot(theme::STATUS_READY, 6.0)
        } else if can_expand {
            let (color, sym) = if expanded {
                (theme::TEXT_SECONDARY, "−")
            } else {
                (theme::TEXT_MUTED, "+")
            };
            bold_label(12.0, color, sym)
                .w(px(12.0))
                .flex()
                .items_center()
                .justify_center()
        } else {
            status_dot(theme::TEXT_MUTED, 5.0)
        };
        let label_color = if expanded || is_live_thinking {
            theme::TEXT_SECONDARY
        } else {
            theme::TEXT_MUTED
        };
        let label_text = if is_live_thinking {
            "Thinking..."
        } else {
            "Thinking"
        };

        let trigger = hstack(6.0)
            .id(("thinking-toggle", idx))
            .h(px(24.0))
            .px(px(4.0))
            .rounded(px(6.0))
            .when(can_expand, |el| {
                el.cursor_pointer()
                    .hover(|style| style.bg(rgb(theme::BG_SURFACE)))
                    .on_press(cx, move |this, cx| this.toggle_message_thinking(idx, cx))
            })
            .child(indicator)
            .child(bold_label(12.5, label_color, label_text));

        vstack(6.0).items_start().child(trigger).when_some(
            parsed.thinking.as_ref().zip(preview),
            |el, (full, preview)| {
                let shown_text = if expanded { full.clone() } else { preview.text };
                el.child(
                    muted_label(12.5, shown_text)
                        .id(("thinking-body", idx))
                        .w_full()
                        .ml(px(6.0))
                        .pl(px(12.0))
                        .py(px(2.0))
                        .border_l_2()
                        .border_color(rgb(if is_live_thinking {
                            theme::BORDER_STRONG
                        } else {
                            theme::BORDER_SUBTLE
                        }))
                        .line_height(px(19.0))
                        .when(can_expand && !expanded, |body| {
                            body.cursor_pointer()
                                .on_press(cx, move |this, cx| this.toggle_message_thinking(idx, cx))
                        }),
                )
            },
        )
    }

    /// Renders the bottom prompt composer with `PromptInput`, `Think` toggle, and `Send`/`Stop`.
    fn render_composer(
        &self,
        narrow: bool,
        streaming: bool,
        inset_x: gpui::Pixels,
        cx: &mut Context<Self>,
    ) -> Div {
        let action_button = if streaming {
            secondary_button("stop-button")
                .gap(px(7.0))
                .on_press(cx, |this, cx| this.stop_streaming(cx))
                .child(
                    div()
                        .size(px(8.0))
                        .rounded(px(1.5))
                        .bg(rgb(theme::TEXT_PRIMARY)),
                )
                .child("Stop")
        } else {
            primary_button("send-button", "Send")
                .on_press_win(cx, |this, window, cx| this.send_current_prompt(window, cx))
        };

        let think_on = self.settings.enable_thinking;
        let think_pill = hstack(6.0)
            .id("composer-think-toggle")
            .h(px(30.0))
            .px(px(10.0))
            .rounded(px(7.0))
            .flex_shrink_0()
            .text_size(px(12.0))
            .font_weight(FontWeight::SEMIBOLD)
            .cursor_pointer()
            .when(think_on, |el| {
                el.bg(rgb(theme::BG_ELEVATED))
                    .border_rgb(theme::BORDER_STRONG)
                    .text_color(rgb(theme::TEXT_PRIMARY))
                    .hover(|s| s.bg(rgb(theme::BG_STOP)))
            })
            .when(!think_on, |el| {
                el.border_rgb(theme::BORDER_SUBTLE)
                    .text_color(rgb(theme::TEXT_MUTED))
                    .hover(|s| {
                        s.bg(rgb(theme::BG_ELEVATED))
                            .text_color(rgb(theme::TEXT_SECONDARY))
                    })
            })
            .on_press(cx, |this, cx| {
                this.toggle_setting(ToggleSettingField::EnableThinking, cx)
            })
            .child(status_dot(
                if think_on {
                    theme::STATUS_READY
                } else {
                    theme::STATUS_OFFLINE
                },
                6.0,
            ))
            .child("Think");

        let loaded_weights = self.state.composer_weights_label();
        let composer_box = hstack(8.0)
            .w_full()
            .px(px(12.0))
            .py(px(8.0))
            .box_style(theme::BG_SURFACE, theme::BORDER_STRONG, 12.0)
            .child(self.input.clone())
            .child(think_pill)
            .child(action_button);

        div()
            .w_full()
            .border_t_1()
            .border_color(rgb(theme::BORDER_SUBTLE))
            .bg(rgb(theme::BG_CANVAS))
            .px(inset_x)
            .pt(if narrow { px(12.0) } else { px(14.0) })
            .pb(if loaded_weights.is_some() {
                if narrow { px(10.0) } else { px(12.0) }
            } else if narrow {
                px(14.0)
            } else {
                px(16.0)
            })
            .child(
                vstack(8.0)
                    .w_full()
                    .max_w(px(720.0))
                    .mx_auto()
                    .child(composer_box)
                    .when_some(loaded_weights, |col, label| {
                        col.child(
                            hstack(6.0)
                                .id("composer-loaded-weights")
                                .w_full()
                                .min_w_0()
                                .px(px(4.0))
                                .text_size(px(12.0))
                                .text_color(rgb(theme::TEXT_MUTED))
                                .cursor_pointer()
                                .hover(|s| s.text_color(rgb(theme::TEXT_SECONDARY)))
                                .on_press_win(cx, |this, window, cx| {
                                    this.set_page(ActivePage::Weights, window, cx)
                                })
                                .child(status_dot(
                                    if label.ready {
                                        theme::STATUS_READY
                                    } else {
                                        theme::STATUS_OFFLINE
                                    },
                                    6.0,
                                ))
                                .child(div().min_w_0().flex_1().truncate().child(label.text)),
                        )
                    }),
            )
    }

    /// Renders the dimmed full-screen backdrop hosting the narrow conversation sidebar drawer.
    fn render_narrow_drawer(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        div()
            .id("narrow-drawer-backdrop")
            .absolute()
            .inset_0()
            .bg(rgba(0x0000008c))
            .flex()
            .flex_row()
            .on_press(cx, |this, cx| {
                this.narrow_drawer_open = false;
                cx.notify();
            })
            .child(
                div()
                    .h_full()
                    .on_mouse_up(MouseButton::Left, |_, _, cx| {
                        cx.stop_propagation();
                    })
                    .child(self.render_sidebar(true, cx)),
            )
    }
}

/// Renders one user message card in the conversation thread.
fn render_user_message(msg: &DisplayMessage) -> Div {
    text_label(14.0, theme::TEXT_PRIMARY, msg.content.clone())
        .w_full()
        .px(px(14.0))
        .py(px(12.0))
        .line_height(px(22.0))
        .box_style(theme::BG_SURFACE, theme::BORDER_SUBTLE, 10.0)
}
