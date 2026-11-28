use gpui::{Context, Div, FontWeight, MouseButton, Stateful, div, prelude::*, px, rgb};

use crate::{
    components::status_dot,
    state::{ActivePage, ConnectionState},
    theme,
};

use super::AppShell;

impl AppShell {
    /// Renders the 52 px top navigation bar with the Chat sidebar toggle, `lchat` title,
    /// `Chat | Weights | Settings` segmented switcher (showing an activity dot during active
    /// downloads), and live backend status pill.
    pub(super) fn render_topbar(
        &self,
        narrow: bool,
        compact_status: bool,
        cx: &mut Context<Self>,
    ) -> Div {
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
            .child(self.render_nav_tab("nav-chat", "Chat", ActivePage::Chat, false, narrow, cx))
            .child(self.render_nav_tab(
                "nav-weights",
                "Weights",
                ActivePage::Weights,
                self.weights.has_active_downloads(),
                narrow,
                cx,
            ))
            .child(self.render_nav_tab(
                "nav-settings",
                "Settings",
                ActivePage::Settings,
                false,
                narrow,
                cx,
            ));

        // Assemble the left group with the Chat-only sidebar toggle, brand title, and page tabs.
        let mut left_group = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(if narrow { px(8.0) } else { px(12.0) })
            .flex_shrink_0();

        if self.page == ActivePage::Chat {
            left_group = left_group.child(self.render_sidebar_toggle(narrow, cx));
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
            .child(self.render_status_pill(compact_status))
    }

    /// Renders one tab inside the top segmented page switcher, optionally with a download activity dot.
    fn render_nav_tab(
        &self,
        id: &'static str,
        label: &'static str,
        target: ActivePage,
        show_activity_dot: bool,
        narrow: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let is_active = self.page == target;
        let nav_padding_x = if narrow { px(9.0) } else { px(11.0) };
        let nav_text_size = if narrow { px(12.0) } else { px(12.5) };

        let mut tab = div()
            .id(id)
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
            .when(is_active, |el| {
                el.bg(rgb(theme::BG_ELEVATED))
                    .text_color(rgb(theme::TEXT_PRIMARY))
            })
            .when(!is_active, |el| {
                el.text_color(rgb(theme::TEXT_MUTED))
                    .hover(|style| style.text_color(rgb(theme::TEXT_SECONDARY)))
            })
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(move |this, _, window, cx| this.set_page(target, window, cx)),
            )
            .child(label);

        if show_activity_dot {
            tab = tab.child(status_dot(theme::TEXT_PRIMARY, 5.0));
        }
        tab
    }

    /// Renders the 30x30 px geometric sidebar toggle button shown on the Chat page.
    fn render_sidebar_toggle(&self, narrow: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        let sidebar_visible = self.is_sidebar_visible(narrow);
        let icon_color = if sidebar_visible {
            theme::TEXT_PRIMARY
        } else {
            theme::TEXT_SECONDARY
        };

        // Minimal geometric sidebar icon built from GPUI divs so it renders identically on
        // native Metal and WebAssembly without external SVG assets.
        let sidebar_icon = div()
            .w(px(14.0))
            .h(px(11.0))
            .rounded(px(2.0))
            .border_1()
            .border_color(rgb(icon_color))
            .flex()
            .flex_row()
            .child(
                div()
                    .w(px(4.0))
                    .h_full()
                    .border_r_1()
                    .border_color(rgb(icon_color)),
            );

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
            .child(sidebar_icon)
    }

    /// Renders the right-aligned live backend connection status pill (compact below 560 px).
    fn render_status_pill(&self, compact_status: bool) -> Div {
        let dot_color = if matches!(self.state.connection, ConnectionState::Ready { .. }) {
            theme::STATUS_READY
        } else {
            theme::STATUS_OFFLINE
        };
        let status_label = if compact_status {
            self.state.compact_status_label().to_string()
        } else {
            self.state.status_label()
        };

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
            .min_w_0()
            .overflow_hidden()
            .child(status_dot(dot_color, 6.0))
            .child(
                div()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .child(status_label),
            )
    }
}
