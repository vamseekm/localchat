use gpui::{
    Context, Div, ElementId, FontWeight, InteractiveElement, MouseButton, SharedString, Stateful,
    Window, div, prelude::*, px, rgb,
};

use crate::theme;

/// Shorthand styling helpers for bordered/filled GPUI boxes.
pub(crate) trait DivExt: Styled + Sized {
    /// Applies a `1 px` border colored with RGB `color`.
    fn border_rgb(self, color: u32) -> Self {
        self.border_1().border_color(rgb(color))
    }

    /// Applies RGB background `bg`, `1 px` RGB border `border`, and `radius_px` corner radius.
    fn box_style(self, bg: u32, border: u32, radius_px: f32) -> Self {
        self.bg(rgb(bg)).border_rgb(border).rounded(px(radius_px))
    }
}

impl<T: Styled> DivExt for T {}

/// Shorthand left-mouse-up handlers bound to a GPUI view context.
pub(crate) trait ClickExt: InteractiveElement + Sized {
    /// Attaches a left-mouse-up listener receiving `(&mut V, &mut Context<V>)`.
    fn on_press<V: 'static>(
        self,
        cx: &mut Context<V>,
        handler: impl Fn(&mut V, &mut Context<V>) + 'static,
    ) -> Self {
        self.on_mouse_up(
            MouseButton::Left,
            cx.listener(move |this, _, _, cx| handler(this, cx)),
        )
    }

    /// Attaches a left-mouse-up listener receiving `(&mut V, &mut Window, &mut Context<V>)`.
    fn on_press_win<V: 'static>(
        self,
        cx: &mut Context<V>,
        handler: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static,
    ) -> Self {
        self.on_mouse_up(
            MouseButton::Left,
            cx.listener(move |this, _, window, cx| handler(this, window, cx)),
        )
    }
}

impl<T: InteractiveElement> ClickExt for T {}

/// Renders a horizontal flex row aligned on the vertical center with `gap_px` spacing.
pub(crate) fn hstack(gap_px: f32) -> Div {
    div().flex().flex_row().items_center().gap(px(gap_px))
}

/// Renders a vertical flex column with `gap_px` spacing.
pub(crate) fn vstack(gap_px: f32) -> Div {
    div().flex().flex_col().gap(px(gap_px))
}

/// Renders a regular-weight text label with `size_px` font size and RGB `color`.
pub(crate) fn text_label(size_px: f32, color: u32, text: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(size_px))
        .text_color(rgb(color))
        .child(text.into())
}

/// Renders a muted regular-weight text label with `size_px` font size.
pub(crate) fn muted_label(size_px: f32, text: impl Into<SharedString>) -> Div {
    text_label(size_px, theme::TEXT_MUTED, text)
}

/// Renders a semibold text label with `size_px` font size and RGB `color`.
pub(crate) fn bold_label(size_px: f32, color: u32, text: impl Into<SharedString>) -> Div {
    text_label(size_px, color, text).font_weight(FontWeight::SEMIBOLD)
}

/// Renders a circular status indicator dot with diameter `size_px` and RGB `color`.
pub(crate) fn status_dot(color: u32, size_px: f32) -> Div {
    div()
        .size(px(size_px))
        .rounded_full()
        .flex_shrink_0()
        .bg(rgb(color))
}

/// Renders a horizontal `#111111` bordered inset row (`12 x 10 px` padding, space-between).
pub(crate) fn inset_row(gap_px: f32) -> Div {
    hstack(gap_px)
        .w_full()
        .px(px(12.0))
        .py(px(10.0))
        .justify_between()
        .box_style(theme::BG_CANVAS, theme::BORDER_SUBTLE, 8.0)
}

/// Renders a full-width neutral dark error banner used on Chat, Weights, and Settings pages.
pub(crate) fn error_banner(message: impl Into<SharedString>) -> Div {
    text_label(13.0, theme::TEXT_SECONDARY, message)
        .w_full()
        .px(px(12.0))
        .py(px(10.0))
        .box_style(theme::BG_ELEVATED, theme::BORDER_STRONG, 8.0)
}

/// Renders the standard `#181818` surface card container shared by Weights and Settings screens.
pub(crate) fn surface_card(gap_px: f32) -> Div {
    vstack(gap_px)
        .w_full()
        .p(px(16.0))
        .box_style(theme::BG_SURFACE, theme::BORDER_SUBTLE, 10.0)
}

/// Renders a centered scrollable page wrapper shared by Weights and Settings.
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

/// Renders a stacked semibold primary title above a muted subtitle.
pub(crate) fn titled_block(
    title: impl Into<SharedString>,
    subtitle: impl Into<SharedString>,
    title_size: f32,
    sub_size: f32,
    gap_px: f32,
) -> Div {
    vstack(gap_px)
        .child(bold_label(title_size, theme::TEXT_PRIMARY, title))
        .child(muted_label(sub_size, subtitle))
}

/// Renders a top-level page heading and muted subtitle block.
pub(crate) fn page_header(title: &'static str, subtitle: &'static str) -> Div {
    titled_block(title, subtitle, 18.0, 13.5, 6.0)
}

/// Renders a bordered container for segmented switcher buttons (`Chat | Weights | Settings`, sort).
pub(crate) fn segmented_group(bg: u32) -> Div {
    hstack(2.0)
        .p(px(2.0))
        .box_style(bg, theme::BORDER_SUBTLE, 8.0)
}

/// Renders one tab/option button inside a [`segmented_group`].
pub(crate) fn segmented_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    active: bool,
    pad_x: f32,
    text_size: f32,
) -> Stateful<Div> {
    button_box(id, 26.0, pad_x, 6.0, text_size)
        .gap(px(6.0))
        .font_weight(FontWeight::SEMIBOLD)
        .when(active, |el| {
            el.bg(rgb(theme::BG_ELEVATED))
                .text_color(rgb(theme::TEXT_PRIMARY))
        })
        .when(!active, |el| {
            el.text_color(rgb(theme::TEXT_MUTED))
                .hover(|s| s.text_color(rgb(theme::TEXT_SECONDARY)))
        })
        .child(label.into())
}

/// Renders a shared button shell with explicit height, padding, corner radius, and font size.
fn button_box(
    id: impl Into<ElementId>,
    height_px: f32,
    pad_x: f32,
    radius_px: f32,
    text_size: f32,
) -> Stateful<Div> {
    hstack(0.0)
        .id(id)
        .h(px(height_px))
        .px(px(pad_x))
        .rounded(px(radius_px))
        .justify_center()
        .text_size(px(text_size))
        .cursor_pointer()
}

/// Renders the high-contrast primary action button (`Send`, `Download`, `Use in chat`, `Save`).
pub(crate) fn primary_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
) -> Stateful<Div> {
    button_box(id, 34.0, 14.0, 8.0, 13.0)
        .bg(rgb(theme::PRIMARY_BUTTON_BG))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(theme::PRIMARY_BUTTON_TEXT))
        .hover(|s| s.bg(rgb(theme::TEXT_SECONDARY)))
        .child(label.into())
}

/// Renders a bordered secondary action button (`Cancel`, `Stop` container styling).
pub(crate) fn secondary_button(id: impl Into<ElementId>) -> Stateful<Div> {
    button_box(id, 34.0, 14.0, 8.0, 13.0)
        .bg(rgb(theme::BG_STOP))
        .border_rgb(theme::BORDER_STRONG)
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(theme::TEXT_PRIMARY))
        .hover(|s| s.bg(rgb(theme::BORDER_STRONG)))
}

/// Renders a muted outline action button (`Delete`, `Reset defaults`).
pub(crate) fn outline_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    padding_x: f32,
) -> Stateful<Div> {
    button_box(id, 34.0, padding_x, 8.0, 12.5)
        .border_rgb(theme::BORDER_SUBTLE)
        .font_weight(FontWeight::MEDIUM)
        .text_color(rgb(theme::TEXT_MUTED))
        .hover(|s| {
            s.bg(rgb(theme::BG_ELEVATED))
                .text_color(rgb(theme::TEXT_PRIMARY))
        })
        .child(label.into())
}

/// Renders a compact inline action button for sidebar rows, rename controls, and table actions.
pub(crate) fn compact_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    height_px: f32,
    pad_x: f32,
    radius_px: f32,
    text_size: f32,
) -> Stateful<Div> {
    button_box(id, height_px, pad_x, radius_px, text_size).child(label.into())
}

/// Renders the green-dot `Active` badge in compact table (`compact = true`) or full card size.
pub(crate) fn active_badge(compact: bool) -> Div {
    let (gap, h, pad, r, size, color) = if compact {
        (6.0, 28.0, 10.0, 6.0, 12.0, theme::STATUS_READY)
    } else {
        (7.0, 34.0, 12.0, 8.0, 12.5, theme::TEXT_PRIMARY)
    };
    hstack(gap)
        .h(px(h))
        .px(px(pad))
        .rounded(px(r))
        .bg(rgb(theme::BG_ELEVATED))
        .when(!compact, |el| el.border_rgb(theme::BORDER_SUBTLE))
        .text_size(px(size))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(color))
        .child(status_dot(theme::STATUS_READY, 6.0))
        .child("Active")
}

/// Renders a compact elevated metadata chip used on Weights catalog cards.
pub(crate) fn metadata_chip(text: impl Into<SharedString>) -> Div {
    text_label(11.5, theme::TEXT_SECONDARY, text)
        .px(px(7.0))
        .py(px(2.0))
        .box_style(theme::BG_ELEVATED, theme::BORDER_SUBTLE, 6.0)
}

/// Renders a pill toggle switch wired to `on_toggle`.
pub(crate) fn pill_switch<V: 'static>(
    id: &'static str,
    enabled: bool,
    on_toggle: impl Fn(&mut V, &mut Context<V>) + 'static,
    cx: &mut Context<V>,
) -> Stateful<Div> {
    let knob_color = if enabled {
        theme::PRIMARY_BUTTON_TEXT
    } else {
        theme::TEXT_MUTED
    };
    hstack(0.0)
        .id(id)
        .w(px(40.0))
        .h(px(22.0))
        .p(px(2.0))
        .rounded_full()
        .flex_shrink_0()
        .cursor_pointer()
        .when(enabled, |el| {
            el.bg(rgb(theme::PRIMARY_BUTTON_BG)).justify_end()
        })
        .when(!enabled, |el| {
            el.bg(rgb(theme::BG_STOP))
                .border_rgb(theme::BORDER_STRONG)
                .justify_start()
        })
        .on_press(cx, on_toggle)
        .child(div().size(px(18.0)).rounded_full().bg(rgb(knob_color)))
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
    on_dec: impl Fn(&mut V) + 'static,
    on_inc: impl Fn(&mut V) + 'static,
    cx: &mut Context<V>,
) -> Div {
    let id_prefix = config.id_prefix;
    let step_btn =
        |idx: usize, symbol: &'static str, step: Box<dyn Fn(&mut V)>, cx: &mut Context<V>| {
            compact_button((id_prefix, idx), symbol, 28.0, 0.0, 6.0, 14.0)
                .w(px(28.0))
                .box_style(theme::BG_ELEVATED, theme::BORDER_SUBTLE, 6.0)
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(theme::TEXT_PRIMARY))
                .hover(|s| s.bg(rgb(theme::BG_STOP)))
                .on_press(cx, move |this, cx| {
                    step(this);
                    cx.notify();
                })
        };

    inset_row(10.0)
        .flex_1()
        .min_w(px(220.0))
        .child(titled_block(config.name, config.hint, 13.0, 11.5, 2.0))
        .child(
            hstack(4.0)
                .child(step_btn(0, "−", Box::new(on_dec), cx))
                .child(
                    bold_label(13.0, theme::TEXT_PRIMARY, config.value_text)
                        .w(px(42.0))
                        .flex()
                        .items_center()
                        .justify_center(),
                )
                .child(step_btn(1, "+", Box::new(on_inc), cx)),
        )
}
