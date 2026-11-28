use gpui::{Context, Div, FontWeight, MouseButton, Stateful, div, prelude::*, px, rgb, rgba};
use protocol::{ParsedMessage, Role};

use crate::{
    components::{error_banner, primary_button, secondary_button, status_dot},
    state::{ActivePage, ConnectionState, DisplayMessage, thinking_tail_preview},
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
            messages_col = messages_col.child(self.render_empty_chat(is_ready, cx));
        } else {
            for (idx, msg) in self.state.messages.iter().enumerate() {
                let is_last = idx + 1 == message_count;
                let item = match msg.role {
                    Role::User => render_user_message(msg),
                    Role::Assistant => self.render_assistant_message(
                        idx,
                        msg,
                        streaming && is_last,
                        narrow,
                        weights_label.as_deref(),
                        cx,
                    ),
                };
                messages_col = messages_col.child(item);
            }
        }

        if let Some(error) = &self.state.error {
            messages_col = messages_col.child(error_banner(format!("Error: {error}")));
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

        let composer = self.render_composer(narrow, streaming, inset_x, cx);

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
            row = row.child(self.render_narrow_drawer(cx));
        }
        row
    }

    /// Renders the empty-thread prompt guide and optional `Open Weights` shortcut when unloaded.
    fn render_empty_chat(&self, is_ready: bool, cx: &mut Context<Self>) -> Div {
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

        let mut turn = div().flex().flex_col().gap(px(6.0)).child(header);

        if has_thinking {
            turn = turn.child(self.render_thinking_block(
                idx,
                &parsed,
                msg.thinking_expanded,
                is_live_thinking,
                narrow,
                cx,
            ));
        }

        if !parsed.answer.is_empty() {
            turn = turn.child(
                div()
                    .w_full()
                    .px(px(2.0))
                    .text_size(px(14.0))
                    .line_height(px(22.0))
                    .text_color(rgb(theme::TEXT_PRIMARY))
                    .child(parsed.answer),
            );
        } else if is_streaming_last && !has_thinking {
            turn = turn.child(
                div()
                    .w_full()
                    .px(px(2.0))
                    .text_size(px(14.0))
                    .line_height(px(22.0))
                    .text_color(rgb(theme::TEXT_PRIMARY))
                    .child("..."),
            );
        }

        turn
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
            div()
                .w(px(12.0))
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(12.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(if expanded {
                    theme::TEXT_SECONDARY
                } else {
                    theme::TEXT_MUTED
                }))
                .child(if expanded { "−" } else { "+" })
        } else {
            status_dot(theme::TEXT_MUTED, 5.0)
        };

        let mut trigger = div()
            .id(("thinking-toggle", idx))
            .h(px(24.0))
            .px(px(4.0))
            .rounded(px(6.0))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(6.0))
            .when(can_expand, |el| {
                el.cursor_pointer()
                    .hover(|style| style.bg(rgb(theme::BG_SURFACE)))
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| this.toggle_message_thinking(idx, cx)),
                    )
            })
            .child(indicator)
            .child(
                div()
                    .text_size(px(12.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(if expanded || is_live_thinking {
                        theme::TEXT_SECONDARY
                    } else {
                        theme::TEXT_MUTED
                    }))
                    .child(if is_live_thinking {
                        "Thinking..."
                    } else {
                        "Thinking"
                    }),
            );

        if !is_live_thinking && word_count > 0 {
            let words_label = if word_count == 1 {
                "1 word".to_string()
            } else {
                format!("{word_count} words")
            };
            trigger = trigger
                .child(
                    div()
                        .text_size(px(12.0))
                        .text_color(rgb(theme::TEXT_MUTED))
                        .child("·"),
                )
                .child(
                    div()
                        .text_size(px(12.0))
                        .text_color(rgb(theme::TEXT_MUTED))
                        .child(words_label),
                );
        }

        if can_expand {
            trigger = trigger
                .child(
                    div()
                        .text_size(px(12.0))
                        .text_color(rgb(theme::TEXT_MUTED))
                        .child("·"),
                )
                .child(
                    div()
                        .text_size(px(12.0))
                        .text_color(rgb(theme::TEXT_SECONDARY))
                        .child(if expanded { "Show less" } else { "Show full" }),
                );
        }

        let mut rail_wrap = div()
            .flex()
            .flex_col()
            .items_start()
            .gap(px(6.0))
            .child(trigger);

        if let (Some(full_thought), Some(preview)) = (&parsed.thinking, preview) {
            let shown_text = if expanded {
                full_thought.clone()
            } else {
                preview.text
            };
            let mut body = div()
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
                .text_size(px(12.5))
                .line_height(px(19.0))
                .text_color(rgb(theme::TEXT_MUTED))
                .child(shown_text);
            if can_expand && !expanded {
                body = body.cursor_pointer().on_mouse_up(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| this.toggle_message_thinking(idx, cx)),
                );
            }
            rail_wrap = rail_wrap.child(body);
        }

        rail_wrap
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
                .on_mouse_up(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| this.stop_streaming(cx)),
                )
                .child(
                    div()
                        .size(px(8.0))
                        .rounded(px(1.5))
                        .bg(rgb(theme::TEXT_PRIMARY)),
                )
                .child("Stop")
        } else {
            primary_button("send-button", "Send").on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| this.send_current_prompt(window, cx)),
            )
        };

        let think_on = self.settings.enable_thinking;
        let think_pill = div()
            .id("composer-think-toggle")
            .h(px(30.0))
            .px(px(10.0))
            .rounded(px(7.0))
            .border_1()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(6.0))
            .flex_shrink_0()
            .text_size(px(12.0))
            .font_weight(FontWeight::SEMIBOLD)
            .cursor_pointer()
            .when(think_on, |el| {
                el.bg(rgb(theme::BG_ELEVATED))
                    .border_color(rgb(theme::BORDER_STRONG))
                    .text_color(rgb(theme::TEXT_PRIMARY))
                    .hover(|style| style.bg(rgb(theme::BG_STOP)))
            })
            .when(!think_on, |el| {
                el.border_color(rgb(theme::BORDER_SUBTLE))
                    .text_color(rgb(theme::TEXT_MUTED))
                    .hover(|style| {
                        style
                            .bg(rgb(theme::BG_ELEVATED))
                            .text_color(rgb(theme::TEXT_SECONDARY))
                    })
            })
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.toggle_enable_thinking_setting(cx)),
            )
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
                            .gap(px(8.0))
                            .child(self.input.clone())
                            .child(think_pill)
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
            )
    }
}

/// Renders one user message card in the conversation thread.
fn render_user_message(msg: &DisplayMessage) -> Div {
    div()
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
        )
}
