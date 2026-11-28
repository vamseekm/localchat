use gpui::{Context, Div, FontWeight, MouseButton, Stateful, div, prelude::*, px, rgb};

use crate::{
    components::{
        StepperConfig, error_banner, outline_button, page_header, page_scroll_container,
        pill_switch, primary_button, status_dot, stepper_row, surface_card,
    },
    state::{LoadStatus, SettingsSaveState, WeightSummary},
    theme,
};

use super::super::AppShell;

/// Resolved display fields for the saved active weights status row.
struct StartupWeightView {
    display: String,
    status: &'static str,
    cached: bool,
}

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
                "Saved on this device and shared between the desktop app and browser.",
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
        let startup = match saved_weight_id {
            Some(id) => match self.weights.describe_weight(id) {
                Some(WeightSummary { name, cached: true }) => StartupWeightView {
                    display: name,
                    status: "Cached locally",
                    cached: true,
                },
                Some(WeightSummary {
                    name,
                    cached: false,
                }) => StartupWeightView {
                    display: name,
                    status: "Not downloaded",
                    cached: false,
                },
                None => StartupWeightView {
                    display: id.to_string(),
                    status: "Saved ID",
                    cached: false,
                },
            },
            None => StartupWeightView {
                display: "None selected yet".to_string(),
                status: "Open Weights to load",
                cached: false,
            },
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
                                    .child("Load your last active weights in the background when the app starts."),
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
                                if startup.cached {
                                    theme::STATUS_READY
                                } else {
                                    theme::STATUS_OFFLINE
                                },
                                6.0,
                            ))
                            .child(
                                div()
                                    .text_color(rgb(theme::TEXT_SECONDARY))
                                    .child(format!("Last active: {}", startup.display)),
                            ),
                    )
                    .child(div().text_color(rgb(theme::TEXT_MUTED)).child(startup.status)),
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
            StepperConfig {
                id_prefix: "settings-temp",
                name: "Temperature",
                hint: "0.0 – 2.0 · Higher is more varied",
                value_text: format!("{:.2}", self.settings.temperature),
            },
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
            StepperConfig {
                id_prefix: "settings-top-p",
                name: "Top-p",
                hint: "0.1 – 1.0 · Limits word choices",
                value_text: format!("{:.2}", self.settings.top_p),
            },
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

        let save_label = if self.settings.is_saving() {
            "Saving..."
        } else {
            "Save changes"
        };

        let status_right = match self.settings.save_state {
            SettingsSaveState::Saved => div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(7.0))
                .text_size(px(12.0))
                .text_color(rgb(theme::TEXT_SECONDARY))
                .child(status_dot(theme::STATUS_READY, 6.0))
                .child("Saved"),
            SettingsSaveState::Dirty => div()
                .text_size(px(12.0))
                .text_color(rgb(theme::TEXT_MUTED))
                .child("Unsaved changes"),
            SettingsSaveState::Saving => div()
                .text_size(px(12.0))
                .text_color(rgb(theme::TEXT_MUTED))
                .child("Saving..."),
            SettingsSaveState::Clean => div(),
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
                                    .child("Show step-by-step reasoning before replies for weights that support thinking."),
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
        let (storage_path, history_summary) = match (&self.settings.saved, self.settings.load_status)
        {
            (Some(saved), _) => (
                saved.storage_path.clone(),
                format!(
                    "{} conversations · {} messages",
                    saved.conversation_count, saved.message_count
                ),
            ),
            (None, LoadStatus::Failed) => ("Unavailable".to_string(), "Unavailable".to_string()),
            (None, LoadStatus::Loading | LoadStatus::Loaded) => {
                ("Loading...".to_string(), "Loading...".to_string())
            }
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
