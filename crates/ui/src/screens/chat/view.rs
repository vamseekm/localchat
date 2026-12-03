use gpui::{Context, Div, FontWeight, MouseButton, Stateful, div, prelude::*, px, rgb, rgba};
use protocol::{ParsedMessage, Role};

use crate::{
    components::{
        ClickExt, DivExt, bold_label, error_banner, hstack, muted_label, outline_button,
        primary_button, secondary_button, status_dot, text_label, titled_block, vstack,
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

/// Appends a muted `·` separator and a 12 px label to an inline metadata row.
fn append_meta_item<P: ParentElement>(
    row: P,
    color: u32,
    text: impl Into<gpui::SharedString>,
) -> P {
    row.child(muted_label(12.0, "·"))
        .child(text_label(12.0, color, text))
}

impl AppShell {
    /// Renders the Chat page combining the collapsible left history rail (desktop) or drawer +
    /// title strip (narrow) with the scrollable message thread and bottom prompt composer.
    pub(in crate::screens) fn render_chat_body(&self, narrow: bool, cx: &mut Context<Self>) -> Div {
        let is_ready = matches!(self.state.connection, ConnectionState::Ready { .. });
        let weights_label = self.active_weights_label().map(str::to_string);
        let message_count = self.state.messages.len();
        let streaming = self.state.streaming;

        // Build either the empty/no-weights guide or the chronological message thread.
        let messages_col = vstack(20.0)
            .w_full()
            .max_w(px(720.0))
            .mx_auto()
            .when(self.state.messages.is_empty(), |el| {
                el.child(self.render_empty_chat(is_ready, cx))
            })
            .children(self.state.messages.iter().enumerate().map(|(idx, msg)| {
                let is_last = idx + 1 == message_count;
                match msg.role {
                    Role::User => render_user_message(msg),
                    Role::Assistant => self.render_assistant_message(
                        idx,
                        msg,
                        streaming && is_last,
                        narrow,
                        weights_label.as_deref(),
                        cx,
                    ),
                }
            }))
            .when_some(self.state.error.as_ref(), |el, error| {
                el.child(error_banner(format!("Error: {error}")))
            });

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

    /// Renders the empty-thread prompt guide and optional `Open Weights` shortcut when unloaded.
    fn render_empty_chat(&self, is_ready: bool, cx: &mut Context<Self>) -> Div {
        let subtitle = if is_ready {
            "Type a prompt below and press Enter. Conversations are saved automatically on this device."
        } else {
            "No local weights are loaded yet. Open Weights to download from Hugging Face."
        };
        let mut empty = titled_block("Local chat", subtitle, 15.0, 13.5, 8.0)
            .pt(px(48.0))
            .items_start();

        if !is_ready {
            empty = empty.child(
                outline_button("empty-open-weights", "Open Weights", 12.0)
                    .mt(px(4.0))
                    .bg(rgb(theme::BG_SURFACE))
                    .border_color(rgb(theme::BORDER_STRONG))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(theme::TEXT_PRIMARY))
                    .on_press_win(cx, |this, window, cx| {
                        this.set_page(ActivePage::Weights, window, cx)
                    }),
            );
        }
        empty
    }

    /// Renders one assistant message with header metadata, optional thinking block, and answer text.
    fn render_assistant_message(
        &self,
        idx: usize,
        msg: &DisplayMessage,
        is_streaming_last: bool,
        narrow: bool,
        weights_label: Option<&str>,
        cx: &mut Context<Self>,
    ) -> Div {
        let parsed = ParsedMessage::parse(&msg.content);
        let is_live_thinking = is_streaming_last && parsed.thinking_open;
        let has_thinking = parsed.thinking.is_some() || is_live_thinking;

        let meta = if is_streaming_last {
            Some("Streaming reply...".to_string())
        } else {
            msg.weights_name
                .clone()
                .or_else(|| weights_label.map(str::to_string))
        };

        let header = hstack(8.0)
            .text_size(px(12.0))
            .child(bold_label(12.0, theme::TEXT_SECONDARY, "Assistant"))
            .when_some(meta, |el, text| {
                append_meta_item(el, theme::TEXT_MUTED, text)
            });

        let body_text = if !parsed.answer.is_empty() {
            Some(parsed.answer.clone())
        } else if is_streaming_last && !has_thinking {
            Some("...".to_string())
        } else {
            None
        };

        vstack(6.0)
            .child(header)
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
        let word_count = parsed.thinking_word_count();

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
            .child(bold_label(12.5, label_color, label_text))
            .when(!is_live_thinking && word_count > 0, |el| {
                let words = if word_count == 1 {
                    "1 word".to_string()
                } else {
                    format!("{word_count} words")
                };
                append_meta_item(el, theme::TEXT_MUTED, words)
            })
            .when(can_expand, |el| {
                let label = if expanded { "Show less" } else { "Show full" };
                append_meta_item(el, theme::TEXT_SECONDARY, label)
            });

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

    /// Renders the bottom prompt composer with `PromptInput`, `Think` pill, `Send`/`Stop` button,
    /// and keyboard/backend footer hints.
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

        let composer_hint = if narrow {
            "Enter to send"
        } else {
            "Enter to send · Saved automatically"
        };

        div()
            .w_full()
            .border_t_1()
            .border_color(rgb(theme::BORDER_SUBTLE))
            .bg(rgb(theme::BG_CANVAS))
            .px(inset_x)
            .pt(if narrow { px(12.0) } else { px(14.0) })
            .pb(if narrow { px(14.0) } else { px(16.0) })
            .child(
                vstack(6.0)
                    .w_full()
                    .max_w(px(720.0))
                    .mx_auto()
                    .child(
                        hstack(8.0)
                            .w_full()
                            .px(px(12.0))
                            .py(px(8.0))
                            .box_style(theme::BG_SURFACE, theme::BORDER_STRONG, 12.0)
                            .child(self.input.clone())
                            .child(think_pill)
                            .child(action_button),
                    )
                    .child(
                        hstack(0.0)
                            .w_full()
                            .px(px(2.0))
                            .justify_between()
                            .text_size(px(11.5))
                            .text_color(rgb(theme::TEXT_MUTED))
                            .child(composer_hint)
                            .child(self.backend_display_label()),
                    ),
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
    vstack(6.0)
        .child(bold_label(12.0, theme::TEXT_PRIMARY, "You"))
        .child(
            text_label(14.0, theme::TEXT_PRIMARY, msg.content.clone())
                .w_full()
                .px(px(14.0))
                .py(px(12.0))
                .line_height(px(22.0))
                .box_style(theme::BG_SURFACE, theme::BORDER_SUBTLE, 10.0),
        )
}
