use gpui::{
    Context, Div, ElementId, FontWeight, MouseButton, SharedString, Stateful, div, prelude::*, px,
    rgb,
};

use crate::theme;

/// Renders a circular status indicator dot with diameter `size_px` and RGB `color`.
pub(crate) fn status_dot(color: u32, size_px: f32) -> Div {
    div()
        .size(px(size_px))
        .rounded_full()
        .flex_shrink_0()
        .bg(rgb(color))
}

/// Renders a full-width neutral dark error banner used on Chat, Weights, and Settings pages.
pub(crate) fn error_banner(message: impl Into<SharedString>) -> Div {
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
        .child(message.into())
}

/// Renders the standard `#181818` surface card container shared by Weights and Settings screens.
pub(crate) fn surface_card(gap_px: f32) -> Div {
    div()
        .w_full()
        .bg(rgb(theme::BG_SURFACE))
        .border_1()
        .border_color(rgb(theme::BORDER_SUBTLE))
        .rounded(px(10.0))
        .p(px(16.0))
        .flex()
        .flex_col()
        .gap(px(gap_px))
}

/// Renders a centered `max-width: 720 px` scrollable page wrapper shared by Weights and Settings.
pub(crate) fn page_scroll_container(id: &'static str, content: Div) -> Stateful<Div> {
    div()
        .id(id)
        .flex_1()
        .min_h_0()
        .w_full()
        .overflow_y_scroll()
        .px(px(20.0))
        .py(px(28.0))
        .child(content)
}

/// Renders a top-level page heading and muted subtitle block.
pub(crate) fn page_header(title: &'static str, subtitle: &'static str) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(6.0))
        .child(
            div()
                .text_size(px(18.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(theme::TEXT_PRIMARY))
                .child(title),
        )
        .child(
            div()
                .text_size(px(13.5))
                .text_color(rgb(theme::TEXT_MUTED))
                .child(subtitle),
        )
}

/// Renders the high-contrast primary action button (`Send`, `Download`, `Use in chat`, `Save`).
pub(crate) fn primary_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
) -> Stateful<Div> {
    div()
        .id(id)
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
        .child(label.into())
}

/// Renders a bordered secondary action button (`Cancel`, `Stop` container styling).
pub(crate) fn secondary_button(id: impl Into<ElementId>) -> Stateful<Div> {
    div()
        .id(id)
        .h(px(34.0))
        .px(px(14.0))
        .rounded(px(8.0))
        .bg(rgb(theme::BG_STOP))
        .border_1()
        .border_color(rgb(theme::BORDER_STRONG))
        .flex()
        .flex_row()
        .items_center()
        .justify_center()
        .text_size(px(13.0))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(theme::TEXT_PRIMARY))
        .cursor_pointer()
        .hover(|style| style.bg(rgb(theme::BORDER_STRONG)))
}

/// Renders a muted outline action button (`Delete`, `Reset defaults`).
pub(crate) fn outline_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    padding_x: f32,
) -> Stateful<Div> {
    div()
        .id(id)
        .h(px(34.0))
        .px(px(padding_x))
        .rounded(px(8.0))
        .border_1()
        .border_color(rgb(theme::BORDER_SUBTLE))
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(12.5))
        .font_weight(FontWeight::MEDIUM)
        .text_color(rgb(theme::TEXT_MUTED))
        .cursor_pointer()
        .hover(|style| {
            style
                .bg(rgb(theme::BG_ELEVATED))
                .text_color(rgb(theme::TEXT_PRIMARY))
        })
        .child(label.into())
}

/// Renders a compact elevated metadata chip used on Weights catalog cards.
pub(crate) fn metadata_chip(text: impl Into<SharedString>) -> Div {
    div()
        .px(px(7.0))
        .py(px(2.0))
        .rounded(px(6.0))
        .bg(rgb(theme::BG_ELEVATED))
        .border_1()
        .border_color(rgb(theme::BORDER_SUBTLE))
        .text_size(px(11.5))
        .text_color(rgb(theme::TEXT_SECONDARY))
        .child(text.into())
}

/// Renders a pill toggle switch wired to `on_toggle`.
pub(crate) fn pill_switch<V: 'static>(
    id: &'static str,
    enabled: bool,
    on_toggle: impl Fn(&mut V, &mut Context<V>) + 'static,
    cx: &mut Context<V>,
) -> Stateful<Div> {
    div()
        .id(id)
        .w(px(40.0))
        .h(px(22.0))
        .p(px(2.0))
        .rounded_full()
        .flex()
        .flex_row()
        .items_center()
        .flex_shrink_0()
        .cursor_pointer()
        .when(enabled, |el| {
            el.bg(rgb(theme::PRIMARY_BUTTON_BG)).justify_end()
        })
        .when(!enabled, |el| {
            el.bg(rgb(theme::BG_STOP))
                .border_1()
                .border_color(rgb(theme::BORDER_STRONG))
                .justify_start()
        })
        .on_mouse_up(
            MouseButton::Left,
            cx.listener(move |this, _, _, cx| on_toggle(this, cx)),
        )
        .child(
            div()
                .size(px(18.0))
                .rounded_full()
                .bg(rgb(if enabled {
                    theme::PRIMARY_BUTTON_TEXT
                } else {
                    theme::TEXT_MUTED
                })),
        )
}

/// Display configuration for [`stepper_row`].
pub(crate) struct StepperConfig {
    pub(crate) id_prefix: &'static str,
    pub(crate) name: &'static str,
    pub(crate) hint: &'static str,
    pub(crate) value_text: String,
}

/// Renders a labeled numeric stepper tile (`−`, formatted value, `+`) used by Settings controls.
pub(crate) fn stepper_row<V: 'static>(
    config: StepperConfig,
    on_dec: impl Fn(&mut V, &mut Context<V>) + 'static,
    on_inc: impl Fn(&mut V, &mut Context<V>) + 'static,
    cx: &mut Context<V>,
) -> Div {
    let id_prefix = config.id_prefix;
    let step_btn = |idx: usize, symbol: &'static str| {
        div()
            .id((id_prefix, idx))
            .size(px(28.0))
            .rounded(px(6.0))
            .bg(rgb(theme::BG_ELEVATED))
            .border_1()
            .border_color(rgb(theme::BORDER_SUBTLE))
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(14.0))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(rgb(theme::TEXT_PRIMARY))
            .cursor_pointer()
            .hover(|s| s.bg(rgb(theme::BG_STOP)))
            .child(symbol)
    };

    div()
        .flex_1()
        .min_w(px(220.0))
        .bg(rgb(theme::BG_CANVAS))
        .border_1()
        .border_color(rgb(theme::BORDER_SUBTLE))
        .rounded(px(8.0))
        .px(px(12.0))
        .py(px(10.0))
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(10.0))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .child(
                    div()
                        .text_size(px(13.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(theme::TEXT_PRIMARY))
                        .child(config.name),
                )
                .child(
                    div()
                        .text_size(px(11.5))
                        .text_color(rgb(theme::TEXT_MUTED))
                        .child(config.hint),
                ),
        )
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(4.0))
                .child(step_btn(0, "−").on_mouse_up(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| on_dec(this, cx)),
                ))
                .child(
                    div()
                        .w(px(42.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px(13.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(theme::TEXT_PRIMARY))
                        .child(config.value_text),
                )
                .child(step_btn(1, "+").on_mouse_up(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| on_inc(this, cx)),
                )),
        )
}
