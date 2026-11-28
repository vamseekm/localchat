use gpui::{Context, Div, FontWeight, MouseButton, Stateful, div, prelude::*, px, rgb};

use crate::{
    components::{
        error_banner, outline_button, page_header, page_scroll_container, pill_switch,
        primary_button, status_dot, stepper_row, surface_card,
    },
    theme,
};

use super::super::AppShell;

impl AppShell {
    /// Renders the scrollable single-column Settings page matching the Weights card system:
    /// Startup weights auto-load, Generation defaults (`Enable thinking`, `System prompt`,
    /// `Temperature`, `Top-p`), and Local storage info.
    pub(in crate::screens) fn render_settings_body(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let mut col = div()
            .w_full()
            .max_w(px(720.0))
            .mx_auto()
            .flex()
            .flex_col()
            .gap(px(20.0))
            .child(page_header(
                "Settings",
                "Saved locally in backend storage and shared across desktop and browser sessions.",
            ));

        if let Some(error) = &self.settings.error {
            col = col.child(error_banner(format!("Error: {error}")));
        }

        col = col
            .child(self.render_startup_card(cx))
            .child(self.render_generation_card(cx))
            .child(self.render_storage_card());

        page_scroll_container("settings-scroll", col)
    }

    /// Renders Card 1: Startup weights auto-load toggle and cached status of the last active weights.
    fn render_startup_card(&self, cx: &mut Context<Self>) -> Div {
        let toggle = pill_switch(
            "settings-auto-load-toggle",
            self.settings.auto_load_last_weights,
            |this: &mut Self, cx| this.toggle_auto_load_setting(cx),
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

        surface_card(14.0)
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
                            .child(status_dot(
                                if weight_cached {
                                    theme::STATUS_READY
                                } else {
                                    theme::STATUS_OFFLINE
                                },
                                6.0,
                            ))
                            .child(
                                div()
                                    .text_color(rgb(theme::TEXT_SECONDARY))
                                    .child(format!("Last active: {weight_display}")),
                            ),
                    )
                    .child(div().text_color(rgb(theme::TEXT_MUTED)).child(weight_status)),
            )
    }

    /// Renders Card 2: Editable generation defaults (`Enable thinking`, `System prompt`,
    /// `Temperature`, `Top-p`) and the `Save changes` / `Reset defaults` bar.
    fn render_generation_card(&self, cx: &mut Context<Self>) -> Div {
        let thinking_toggle = pill_switch(
            "settings-enable-thinking-toggle",
            self.settings.enable_thinking,
            |this: &mut Self, cx| this.toggle_enable_thinking_setting(cx),
            cx,
        );

        let temp_box = stepper_row(
            "settings-temp",
            "Temperature",
            "0.0 – 2.0 · Higher is more varied",
            format!("{:.2}", self.settings.temperature),
            |this: &mut Self, cx| {
                this.settings.step_temperature(-0.1);
                cx.notify();
            },
            |this: &mut Self, cx| {
                this.settings.step_temperature(0.1);
                cx.notify();
            },
            cx,
        );

        let top_p_box = stepper_row(
            "settings-top-p",
            "Top-p",
            "0.1 – 1.0 · Limits word choices",
            format!("{:.2}", self.settings.top_p),
            |this: &mut Self, cx| {
                this.settings.step_top_p(-0.05);
                cx.notify();
            },
            |this: &mut Self, cx| {
                this.settings.step_top_p(0.05);
                cx.notify();
            },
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
                .child(status_dot(theme::STATUS_READY, 6.0))
                .child("Saved")
        } else if self.settings.dirty {
            div()
                .text_size(px(12.0))
                .text_color(rgb(theme::TEXT_MUTED))
                .child("Unsaved changes")
        } else {
            div()
        };

        surface_card(14.0)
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
                            .child(div().text_color(rgb(theme::TEXT_MUTED)).child("Optional")),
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
                                primary_button("settings-save-btn", save_label).on_mouse_up(
                                    MouseButton::Left,
                                    cx.listener(|this, _, window, cx| {
                                        this.save_settings(window, cx)
                                    }),
                                ),
                            )
                            .child(
                                outline_button("settings-reset-btn", "Reset defaults", 12.0)
                                    .on_mouse_up(
                                        MouseButton::Left,
                                        cx.listener(|this, _, window, cx| {
                                            this.reset_settings_defaults(window, cx)
                                        }),
                                    ),
                            ),
                    )
                    .child(status_right),
            )
    }

    /// Renders Card 3: Read-only local SQLite file path and saved conversation/message counts.
    fn render_storage_card(&self) -> Div {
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

        surface_card(12.0)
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
            )
    }
}
