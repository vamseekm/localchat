use gpui::{Context, Div, FontWeight, MouseButton, div, prelude::*, px, rgb};

use crate::{
    state::{ActivePage, ConnectionState},
    theme,
};

use super::ChatView;

impl ChatView {
    /// Renders the 52 px top navigation bar with the `lchat` title, `Chat | Weights` segmented
    /// switcher (showing an activity dot during active downloads), live backend status pill, and
    /// the Chat `Clear` action button.
    pub(super) fn render_topbar(&self, cx: &mut Context<Self>) -> Div {
        let is_ready = matches!(self.state.connection, ConnectionState::Ready { .. });
        let status_dot_color = if is_ready {
            rgb(theme::STATUS_READY)
        } else {
            rgb(theme::STATUS_OFFLINE)
        };
        let status_label = self.state.status_label();
        let is_chat = self.page == ActivePage::Chat;
        let has_downloads = self.weights.has_active_downloads();

        let chat_tab = div()
            .id("nav-chat")
            .h(px(26.0))
            .px(px(11.0))
            .rounded(px(6.0))
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(12.5))
            .font_weight(FontWeight::SEMIBOLD)
            .cursor_pointer()
            .when(is_chat, |el| {
                el.bg(rgb(theme::BG_ELEVATED))
                    .text_color(rgb(theme::TEXT_PRIMARY))
            })
            .when(!is_chat, |el| {
                el.text_color(rgb(theme::TEXT_MUTED))
                    .hover(|style| style.text_color(rgb(theme::TEXT_SECONDARY)))
            })
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| this.set_page(ActivePage::Chat, window, cx)),
            )
            .child("Chat");

        let mut weights_tab = div()
            .id("nav-weights")
            .h(px(26.0))
            .px(px(11.0))
            .rounded(px(6.0))
            .flex()
            .flex_row()
            .items_center()
            .justify_center()
            .gap(px(6.0))
            .text_size(px(12.5))
            .font_weight(FontWeight::SEMIBOLD)
            .cursor_pointer()
            .when(!is_chat, |el| {
                el.bg(rgb(theme::BG_ELEVATED))
                    .text_color(rgb(theme::TEXT_PRIMARY))
            })
            .when(is_chat, |el| {
                el.text_color(rgb(theme::TEXT_MUTED))
                    .hover(|style| style.text_color(rgb(theme::TEXT_SECONDARY)))
            })
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| this.set_page(ActivePage::Weights, window, cx)),
            )
            .child("Weights");
        if has_downloads {
            weights_tab = weights_tab.child(
                div()
                    .size(px(5.0))
                    .rounded_full()
                    .bg(rgb(theme::TEXT_PRIMARY)),
            );
        }

        let nav_toggle = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(2.0))
            .p(px(2.0))
            .rounded(px(8.0))
            .bg(rgb(theme::BG_CANVAS))
            .border_1()
            .border_color(rgb(theme::BORDER_SUBTLE))
            .flex_shrink_0()
            .child(chat_tab)
            .child(weights_tab);

        let status_pill = div()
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
            .min_w_0()
            .overflow_hidden()
            .child(
                div()
                    .size(px(6.0))
                    .rounded_full()
                    .flex_shrink_0()
                    .bg(status_dot_color),
            )
            .child(
                div()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .child(status_label),
            );

        let mut right_group = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(10.0))
            .min_w_0()
            .child(status_pill);

        if is_chat {
            right_group = right_group.child(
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
                    .flex_shrink_0()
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
        }

        div()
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
                    .gap(px(14.0))
                    .flex_shrink_0()
                    .child(
                        div()
                            .text_size(px(15.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(theme::TEXT_PRIMARY))
                            .child("lchat"),
                    )
                    .child(nav_toggle),
            )
            .child(right_group)
    }
}
