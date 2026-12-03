use gpui::{Context, Div, Stateful, div, prelude::*, px, rgb};

use crate::{
    components::{
        ClickExt, DivExt, bold_label, hstack, segmented_button, segmented_group, status_dot,
    },
    state::ActivePage,
    theme,
};

use super::AppShell;

impl AppShell {
    /// Renders the 52 px top navigation bar with the Chat sidebar toggle, `lchat` title, and
    /// `Chat | Weights | Settings` segmented switcher (showing an activity dot during active
    /// downloads).
    pub(super) fn render_topbar(&self, narrow: bool, cx: &mut Context<Self>) -> Div {
        let gap = if narrow { 8.0 } else { 12.0 };
        let tabs = [
            ("nav-chat", "Chat", ActivePage::Chat, false),
            (
                "nav-weights",
                "Weights",
                ActivePage::Weights,
                self.weights.has_active_downloads(),
            ),
            ("nav-settings", "Settings", ActivePage::Settings, false),
        ];

        let nav_toggle =
            segmented_group(theme::BG_CANVAS)
                .flex_shrink_0()
                .children(tabs.into_iter().map(|(id, label, target, show_dot)| {
                    segmented_button(
                        id,
                        label,
                        self.page == target,
                        if narrow { 9.0 } else { 11.0 },
                        if narrow { 12.0 } else { 12.5 },
                    )
                    .on_press_win(cx, move |this, window, cx| {
                        this.set_page(target, window, cx)
                    })
                    .when(show_dot, |el| {
                        el.child(status_dot(theme::TEXT_PRIMARY, 5.0))
                    })
                }));

        // Assemble the left group with the Chat-only sidebar toggle, brand title, and page tabs.
        let left_group = hstack(gap)
            .flex_shrink_0()
            .when(self.page == ActivePage::Chat, |el| {
                el.child(self.render_sidebar_toggle(narrow, cx))
            })
            .child(bold_label(15.0, theme::TEXT_PRIMARY, "lchat"))
            .child(nav_toggle);

        hstack(gap)
            .h(px(52.0))
            .w_full()
            .px(if narrow { px(12.0) } else { px(20.0) })
            .bg(rgb(theme::BG_SURFACE))
            .border_b_1()
            .border_color(rgb(theme::BORDER_SUBTLE))
            .child(left_group)
    }

    /// Renders the 30x30 px geometric sidebar toggle button shown on the Chat page.
    fn render_sidebar_toggle(&self, narrow: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        let sidebar_visible = self.is_sidebar_visible(narrow);
        let (icon_color, border) = if sidebar_visible {
            (theme::TEXT_PRIMARY, theme::BORDER_STRONG)
        } else {
            (theme::TEXT_SECONDARY, theme::BORDER_SUBTLE)
        };

        // Minimal geometric sidebar icon built from GPUI divs for native and WASM parity.
        let sidebar_icon = div()
            .w(px(14.0))
            .h(px(11.0))
            .rounded(px(2.0))
            .border_rgb(icon_color)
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
            .border_rgb(border)
            .when(sidebar_visible, |el| el.bg(rgb(theme::BG_ELEVATED)))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .hover(|style| style.bg(rgb(theme::BG_ELEVATED)))
            .on_press(cx, move |this, cx| this.toggle_sidebar(narrow, cx))
            .child(sidebar_icon)
    }
}
