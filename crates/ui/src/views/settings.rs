use gpui::{Context, Div, FontWeight, MouseButton, Stateful, div, prelude::*, px, rgb};

use crate::theme;

use super::ChatView;

impl ChatView {
    /// Renders the scrollable single-column Settings page matching the Weights card system:
    /// Startup weights auto-load, Generation defaults (`System prompt`, `Temperature`, `Top-p`),
    /// and Local storage info.
    pub(super) fn render_settings_body(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let header = div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(
                div()
                    .text_size(px(18.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(theme::TEXT_PRIMARY))
                    .child("Settings"),
            )
            .child(
                div()
                    .text_size(px(13.5))
                    .text_color(rgb(theme::TEXT_MUTED))
                    .child("Saved locally in backend storage and shared across desktop and browser sessions."),
            );

        let mut col = div()
            .w_full()
            .max_w(px(720.0))
            .mx_auto()
            .flex()
            .flex_col()
            .gap(px(20.0))
            .child(header);

        if let Some(error) = &self.settings.error {
            col = col.child(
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

        // Shared pill switch helper used by Startup weights and Enable thinking toggles.
        let pill_switch = |id: &'static str,
                           enabled: bool,
                           on_toggle: Box<dyn Fn(&mut ChatView, &mut Context<ChatView>)>,
                           cx: &mut Context<Self>|
         -> gpui::Stateful<Div> {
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
        };

        // Card 1: Startup weights auto-load toggle and cached status of the last active weights.
        let toggle = pill_switch(
            "settings-auto-load-toggle",
            self.settings.auto_load_last_weights,
            Box::new(|this, cx| this.toggle_auto_load_setting(cx)),
            cx,
        );

        let saved_weight_id = self
            .settings
            .saved
            .as_ref()
            .and_then(|s| s.active_weight_id.as_deref());
        let (weight_display, weight_status, weight_cached) = match saved_weight_id {
            Some(id) => match self.weights.describe_weight(id) {
                Some((name, true)) => (name, "Cached locally", true),
                Some((name, false)) => (name, "Not downloaded", false),
                None => (id.to_string(), "Saved ID", false),
            },
            None => ("None selected yet".to_string(), "Open Weights to load", false),
        };

        let startup_card = div()
            .w_full()
            .bg(rgb(theme::BG_SURFACE))
            .border_1()
            .border_color(rgb(theme::BORDER_SUBTLE))
            .rounded(px(10.0))
            .p(px(16.0))
            .flex()
            .flex_col()
            .gap(px(14.0))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(12.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(3.0))
                            .child(
                                div()
                                    .text_size(px(15.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(theme::TEXT_PRIMARY))
                                    .child("Startup weights"),
                            )
                            .child(
                                div()
                                    .text_size(px(12.5))
                                    .text_color(rgb(theme::TEXT_MUTED))
                                    .child("Automatically load your last active weights in the background when the backend starts."),
                            ),
                    )
                    .child(toggle),
            )
            .child(
                div()
                    .w_full()
                    .px(px(12.0))
                    .py(px(10.0))
                    .rounded(px(8.0))
                    .bg(rgb(theme::BG_CANVAS))
                    .border_1()
                    .border_color(rgb(theme::BORDER_SUBTLE))
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .text_size(px(12.5))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .size(px(6.0))
                                    .rounded_full()
                                    .bg(rgb(if weight_cached {
                                        theme::STATUS_READY
                                    } else {
                                        theme::STATUS_OFFLINE
                                    })),
                            )
                            .child(
                                div()
                                    .text_color(rgb(theme::TEXT_SECONDARY))
                                    .child(format!("Last active: {weight_display}")),
                            ),
                    )
                    .child(
                        div()
                            .text_color(rgb(theme::TEXT_MUTED))
                            .child(weight_status),
                    ),
            );

        // Card 2: Editable generation defaults (system prompt, Temperature, Top-p, and save bar).
        let stepper_box = |id_prefix: &'static str,
                           name: &'static str,
                           hint: &'static str,
                           value_text: String,
                           on_dec: Box<dyn Fn(&mut ChatView, &mut Context<ChatView>)>,
                           on_inc: Box<dyn Fn(&mut ChatView, &mut Context<ChatView>)>,
                           cx: &mut Context<Self>|
         -> Div {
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
                                .child(name),
                        )
                        .child(
                            div()
                                .text_size(px(11.5))
                                .text_color(rgb(theme::TEXT_MUTED))
                                .child(hint),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(4.0))
                        .child(
                            div()
                                .id((id_prefix, 0usize))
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
                                .on_mouse_up(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, _, cx| on_dec(this, cx)),
                                )
                                .child("−"),
                        )
                        .child(
                            div()
                                .w(px(42.0))
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_size(px(13.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(theme::TEXT_PRIMARY))
                                .child(value_text),
                        )
                        .child(
                            div()
                                .id((id_prefix, 1usize))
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
                                .on_mouse_up(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, _, cx| on_inc(this, cx)),
                                )
                                .child("+"),
                        ),
                )
        };

        let temp_box = stepper_box(
            "settings-temp",
            "Temperature",
            "0.0 – 2.0 · Higher is more varied",
            format!("{:.2}", self.settings.temperature),
            Box::new(|this, cx| {
                this.settings.step_temperature(-0.1);
                cx.notify();
            }),
            Box::new(|this, cx| {
                this.settings.step_temperature(0.1);
                cx.notify();
            }),
            cx,
        );

        let top_p_box = stepper_box(
            "settings-top-p",
            "Top-p",
            "0.1 – 1.0 · Limits word choices",
            format!("{:.2}", self.settings.top_p),
            Box::new(|this, cx| {
                this.settings.step_top_p(-0.05);
                cx.notify();
            }),
            Box::new(|this, cx| {
                this.settings.step_top_p(0.05);
                cx.notify();
            }),
            cx,
        );

        let save_label = if self.settings.saving {
            "Saving..."
        } else {
            "Save changes"
        };

        let status_right = if self.settings.just_saved {
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(7.0))
                .text_size(px(12.0))
                .text_color(rgb(theme::TEXT_SECONDARY))
                .child(
                    div()
                        .size(px(6.0))
                        .rounded_full()
                        .bg(rgb(theme::STATUS_READY)),
                )
                .child("Saved")
        } else if self.settings.dirty {
            div()
                .text_size(px(12.0))
                .text_color(rgb(theme::TEXT_MUTED))
                .child("Unsaved changes")
        } else {
            div()
        };

        let thinking_toggle = pill_switch(
            "settings-enable-thinking-toggle",
            self.settings.enable_thinking,
            Box::new(|this, cx| this.toggle_enable_thinking_setting(cx)),
            cx,
        );

        let generation_card = div()
            .w_full()
            .bg(rgb(theme::BG_SURFACE))
            .border_1()
            .border_color(rgb(theme::BORDER_SUBTLE))
            .rounded(px(10.0))
            .p(px(16.0))
            .flex()
            .flex_col()
            .gap(px(14.0))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(3.0))
                    .child(
                        div()
                            .text_size(px(15.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(theme::TEXT_PRIMARY))
                            .child("Generation defaults"),
                    )
                    .child(
                        div()
                            .text_size(px(12.5))
                            .text_color(rgb(theme::TEXT_MUTED))
                            .child("Applied to new replies for both GGUF and MLX inference engines."),
                    ),
            )
            .child(
                div()
                    .w_full()
                    .px(px(12.0))
                    .py(px(10.0))
                    .rounded(px(8.0))
                    .bg(rgb(theme::BG_CANVAS))
                    .border_1()
                    .border_color(rgb(theme::BORDER_SUBTLE))
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(12.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(
                                div()
                                    .text_size(px(13.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(theme::TEXT_PRIMARY))
                                    .child("Enable thinking"),
                            )
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .text_color(rgb(theme::TEXT_MUTED))
                                    .child("Show step-by-step reasoning before replies on models that support thinking."),
                            ),
                    )
                    .child(thinking_toggle),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .justify_between()
                            .text_size(px(12.5))
                            .child(
                                div()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(theme::TEXT_SECONDARY))
                                    .child("System prompt"),
                            )
                            .child(
                                div()
                                    .text_color(rgb(theme::TEXT_MUTED))
                                    .child("Optional"),
                            ),
                    )
                    .child(
                        div()
                            .w_full()
                            .bg(rgb(theme::BG_CANVAS))
                            .border_1()
                            .border_color(rgb(theme::BORDER_STRONG))
                            .rounded(px(8.0))
                            .px(px(10.0))
                            .py(px(6.0))
                            .child(self.system_prompt_input.clone()),
                    ),
            )
            .child(
                div()
                    .w_full()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .gap(px(12.0))
                    .child(temp_box)
                    .child(top_p_box),
            )
            .child(
                div()
                    .w_full()
                    .pt(px(2.0))
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap(px(10.0))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .id("settings-save-btn")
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
                                    .hover(|s| s.bg(rgb(theme::TEXT_SECONDARY)))
                                    .on_mouse_up(
                                        MouseButton::Left,
                                        cx.listener(|this, _, window, cx| {
                                            this.save_settings(window, cx)
                                        }),
                                    )
                                    .child(save_label),
                            )
                            .child(
                                div()
                                    .id("settings-reset-btn")
                                    .h(px(34.0))
                                    .px(px(12.0))
                                    .rounded(px(8.0))
                                    .border_1()
                                    .border_color(rgb(theme::BORDER_SUBTLE))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(px(12.5))
                                    .text_color(rgb(theme::TEXT_MUTED))
                                    .cursor_pointer()
                                    .hover(|s| {
                                        s.bg(rgb(theme::BG_ELEVATED))
                                            .text_color(rgb(theme::TEXT_PRIMARY))
                                    })
                                    .on_mouse_up(
                                        MouseButton::Left,
                                        cx.listener(|this, _, window, cx| {
                                            this.reset_settings_defaults(window, cx)
                                        }),
                                    )
                                    .child("Reset defaults"),
                            ),
                    )
                    .child(status_right),
            );

        // Card 3: Read-only local SQLite file path and saved conversation/message counts.
        let (storage_path, history_summary) = match &self.settings.saved {
            Some(saved) => (
                saved.storage_path.clone(),
                format!(
                    "{} conversations · {} messages",
                    saved.conversation_count, saved.message_count
                ),
            ),
            None => ("Loading...".to_string(), "Loading...".to_string()),
        };

        let storage_card = div()
            .w_full()
            .bg(rgb(theme::BG_SURFACE))
            .border_1()
            .border_color(rgb(theme::BORDER_SUBTLE))
            .rounded(px(10.0))
            .p(px(16.0))
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(3.0))
                    .child(
                        div()
                            .text_size(px(15.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(theme::TEXT_PRIMARY))
                            .child("Local storage"),
                    )
                    .child(
                        div()
                            .text_size(px(12.5))
                            .text_color(rgb(theme::TEXT_MUTED))
                            .child("Settings and conversations stay on this device in one SQLite database file."),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .text_size(px(12.5))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .flex_wrap()
                            .justify_between()
                            .gap(px(8.0))
                            .child(div().text_color(rgb(theme::TEXT_MUTED)).child("Database file"))
                            .child(
                                div()
                                    .text_color(rgb(theme::TEXT_SECONDARY))
                                    .child(storage_path),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .flex_wrap()
                            .justify_between()
                            .gap(px(8.0))
                            .child(div().text_color(rgb(theme::TEXT_MUTED)).child("Saved history"))
                            .child(
                                div()
                                    .text_color(rgb(theme::TEXT_SECONDARY))
                                    .child(history_summary),
                            ),
                    ),
            );

        col = col
            .child(startup_card)
            .child(generation_card)
            .child(storage_card);

        div()
            .id("settings-scroll")
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_y_scroll()
            .px(px(20.0))
            .py(px(28.0))
            .child(col)
    }
}
