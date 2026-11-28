use gpui::{Context, Div, FontWeight, MouseButton, div, prelude::*, px, rgb};

use crate::{
    state::{ActivePage, ConnectionState},
    theme,
};

use super::ChatView;

impl ChatView {
    /// Renders the 52 px top navigation bar with the Chat sidebar toggle, `lchat` title,
    /// `Chat | Weights | Settings` segmented switcher (showing an activity dot during active
    /// downloads), and live backend status pill.
    pub(super) fn render_topbar(
        &self,
        narrow: bool,
        compact_status: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let is_ready = matches!(self.state.connection, ConnectionState::Ready { .. });
        let status_dot_color = if is_ready {
            rgb(theme::STATUS_READY)
        } else {
            rgb(theme::STATUS_OFFLINE)
        };
        let status_label = if compact_status {
            self.state.compact_status_label().to_string()
        } else {
            self.state.status_label()
        };
        let is_chat = self.page == ActivePage::Chat;
        let is_weights = self.page == ActivePage::Weights;
        let is_settings = self.page == ActivePage::Settings;
        let has_downloads = self.weights.has_active_downloads();
        let sidebar_visible = self.is_sidebar_visible(narrow);

        let nav_padding_x = if narrow { px(9.0) } else { px(11.0) };
        let nav_text_size = if narrow { px(12.0) } else { px(12.5) };

        // Build the segmented Chat | Weights | Settings page switcher.
        let chat_tab = div()
            .id("nav-chat")
            .h(px(26.0))
            .px(nav_padding_x)
            .rounded(px(6.0))
            .flex()
            .items_center()
            .justify_center()
            .text_size(nav_text_size)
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
            .px(nav_padding_x)
            .rounded(px(6.0))
            .flex()
            .flex_row()
            .items_center()
            .justify_center()
            .gap(px(6.0))
            .text_size(nav_text_size)
            .font_weight(FontWeight::SEMIBOLD)
            .cursor_pointer()
            .when(is_weights, |el| {
                el.bg(rgb(theme::BG_ELEVATED))
                    .text_color(rgb(theme::TEXT_PRIMARY))
            })
            .when(!is_weights, |el| {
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

        let settings_tab = div()
            .id("nav-settings")
            .h(px(26.0))
            .px(nav_padding_x)
            .rounded(px(6.0))
            .flex()
            .items_center()
            .justify_center()
            .text_size(nav_text_size)
            .font_weight(FontWeight::SEMIBOLD)
            .cursor_pointer()
            .when(is_settings, |el| {
                el.bg(rgb(theme::BG_ELEVATED))
                    .text_color(rgb(theme::TEXT_PRIMARY))
            })
            .when(!is_settings, |el| {
                el.text_color(rgb(theme::TEXT_MUTED))
                    .hover(|style| style.text_color(rgb(theme::TEXT_SECONDARY)))
            })
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| this.set_page(ActivePage::Settings, window, cx)),
            )
            .child("Settings");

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
            .child(weights_tab)
            .child(settings_tab);

        // Assemble the left group with the Chat-only sidebar toggle, brand title, and page tabs.
        let mut left_group = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(if narrow { px(8.0) } else { px(12.0) })
            .flex_shrink_0();

        if is_chat {
            // Minimal geometric sidebar icon built from GPUI divs so it renders identically on
            // native Metal and WebAssembly without external SVG assets.
            let sidebar_icon = div()
                .w(px(14.0))
                .h(px(11.0))
                .rounded(px(2.0))
                .border_1()
                .border_color(rgb(if sidebar_visible {
                    theme::TEXT_PRIMARY
                } else {
                    theme::TEXT_SECONDARY
                }))
                .flex()
                .flex_row()
                .child(
                    div()
                        .w(px(4.0))
                        .h_full()
                        .border_r_1()
                        .border_color(rgb(if sidebar_visible {
                            theme::TEXT_PRIMARY
                        } else {
                            theme::TEXT_SECONDARY
                        })),
                );

            left_group = left_group.child(
                div()
                    .id("sidebar-toggle")
                    .size(px(30.0))
                    .rounded(px(7.0))
                    .border_1()
                    .border_color(rgb(if sidebar_visible {
                        theme::BORDER_STRONG
                    } else {
                        theme::BORDER_SUBTLE
                    }))
                    .when(sidebar_visible, |el| el.bg(rgb(theme::BG_ELEVATED)))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .hover(|style| style.bg(rgb(theme::BG_ELEVATED)))
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| this.toggle_sidebar(narrow, cx)),
                    )
                    .child(sidebar_icon),
            );
        }

        left_group = left_group
            .child(
                div()
                    .text_size(px(15.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(theme::TEXT_PRIMARY))
                    .child("lchat"),
            )
            .child(nav_toggle);

        // Render the right-aligned live backend connection pill (compact below 560 px).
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

        div()
            .h(px(52.0))
            .w_full()
            .px(if narrow { px(12.0) } else { px(20.0) })
            .bg(rgb(theme::BG_SURFACE))
            .border_b_1()
            .border_color(rgb(theme::BORDER_SUBTLE))
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(if narrow { px(8.0) } else { px(12.0) })
            .child(left_group)
            .child(status_pill)
    }
}
