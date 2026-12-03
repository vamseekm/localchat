use gpui::{Context, Div, Stateful, div, prelude::*, px, rgb};

use crate::{
    components::{
        ClickExt, DivExt, StepperConfig, bold_label, error_banner, hstack, inset_row, muted_label,
        outline_button, page_header, page_scroll_container, pill_switch, primary_button,
        status_dot, stepper_row, surface_card, text_label, titled_block, vstack,
    },
    state::{LoadStatus, SettingsSaveState, ToggleSettingField, WeightSummary},
    theme,
};

use super::super::AppShell;

/// Renders one muted-label / secondary-value key-value row in the Local storage card.
fn kv_row(label: &'static str, value: String) -> Div {
    hstack(8.0)
        .flex_wrap()
        .justify_between()
        .child(div().text_color(rgb(theme::TEXT_MUTED)).child(label))
        .child(div().text_color(rgb(theme::TEXT_SECONDARY)).child(value))
}

impl AppShell {
    /// Renders the scrollable single-column Settings page matching the Weights card system:
    /// Startup weights auto-load, Generation defaults (`Enable thinking`, `System prompt`,
    /// `Temperature`, `Top-p`), and Local storage info.
    pub(in crate::screens) fn render_settings_body(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let col = vstack(20.0)
            .w_full()
            .max_w(px(720.0))
            .mx_auto()
            .child(page_header(
                "Settings",
                "Saved on this device and shared between the desktop app and browser.",
            ))
            .when_some(self.settings.error.as_ref(), |el, error| {
                el.child(error_banner(format!("Error: {error}")))
            })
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
            |this: &mut Self, cx| this.toggle_setting(ToggleSettingField::AutoLoadLastWeights, cx),
            cx,
        );

        let saved_weight_id = self
            .settings
            .saved
            .as_ref()
            .and_then(|s| s.active_weight_id.as_deref());
        let (display, status, cached) = match saved_weight_id {
            Some(id) => match self.weights.describe_weight(id) {
                Some(WeightSummary { name, cached }) => (
                    name,
                    if cached {
                        "Cached locally"
                    } else {
                        "Not downloaded"
                    },
                    cached,
                ),
                None => (id.to_string(), "Saved ID", false),
            },
            None => (
                "None selected yet".to_string(),
                "Open Weights to load",
                false,
            ),
        };
        let dot_color = if cached {
            theme::STATUS_READY
        } else {
            theme::STATUS_OFFLINE
        };

        surface_card(14.0)
            .child(
                hstack(12.0)
                    .justify_between()
                    .child(
                        titled_block(
                            "Startup weights",
                            "Load your last active weights in the background when the app starts.",
                            15.0,
                            12.5,
                            3.0,
                        )
                        .flex_1()
                        .min_w_0(),
                    )
                    .child(toggle),
            )
            .child(
                inset_row(8.0)
                    .flex_wrap()
                    .text_size(px(12.5))
                    .child(
                        hstack(8.0)
                            .child(status_dot(dot_color, 6.0))
                            .child(text_label(
                                12.5,
                                theme::TEXT_SECONDARY,
                                format!("Last active: {display}"),
                            )),
                    )
                    .child(muted_label(12.5, status)),
            )
    }

    /// Renders Card 2: Editable generation defaults (`Enable thinking`, `System prompt`,
    /// `Temperature`, `Top-p`) and the `Save changes` / `Reset defaults` bar.
    fn render_generation_card(&self, cx: &mut Context<Self>) -> Div {
        let thinking_toggle = pill_switch(
            "settings-enable-thinking-toggle",
            self.settings.enable_thinking,
            |this: &mut Self, cx| this.toggle_setting(ToggleSettingField::EnableThinking, cx),
            cx,
        );

        let temp_box = stepper_row(
            StepperConfig {
                id_prefix: "settings-temp",
                name: "Temperature",
                hint: "0.0 – 2.0 · Higher is more varied",
                value_text: format!("{:.2}", self.settings.temperature),
            },
            |this: &mut Self| this.settings.step_temperature(-0.1),
            |this: &mut Self| this.settings.step_temperature(0.1),
            cx,
        );

        let top_p_box = stepper_row(
            StepperConfig {
                id_prefix: "settings-top-p",
                name: "Top-p",
                hint: "0.1 – 1.0 · Limits word choices",
                value_text: format!("{:.2}", self.settings.top_p),
            },
            |this: &mut Self| this.settings.step_top_p(-0.05),
            |this: &mut Self| this.settings.step_top_p(0.05),
            cx,
        );

        let save_label = if self.settings.is_saving() {
            "Saving..."
        } else {
            "Save changes"
        };
        let status_right = match self.settings.save_state {
            SettingsSaveState::Saved => hstack(7.0)
                .text_size(px(12.0))
                .text_color(rgb(theme::TEXT_SECONDARY))
                .child(status_dot(theme::STATUS_READY, 6.0))
                .child("Saved"),
            SettingsSaveState::Dirty => muted_label(12.0, "Unsaved changes"),
            SettingsSaveState::Saving => muted_label(12.0, "Saving..."),
            SettingsSaveState::Clean => div(),
        };

        surface_card(14.0)
            .child(titled_block(
                "Generation defaults",
                "Applied to new replies for local GGUF inference.",
                15.0,
                12.5,
                3.0,
            ))
            .child(
                inset_row(12.0)
                    .child(
                        titled_block(
                            "Enable thinking",
                            "Show step-by-step reasoning before replies for weights that support thinking.",
                            13.0,
                            11.5,
                            2.0,
                        )
                        .flex_1()
                        .min_w_0(),
                    )
                    .child(thinking_toggle),
            )
            .child(
                vstack(6.0)
                    .child(
                        hstack(0.0)
                            .justify_between()
                            .child(bold_label(12.5, theme::TEXT_SECONDARY, "System prompt"))
                            .child(muted_label(12.5, "Optional")),
                    )
                    .child(
                        div()
                            .w_full()
                            .box_style(theme::BG_CANVAS, theme::BORDER_STRONG, 8.0)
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
                hstack(10.0)
                    .w_full()
                    .pt(px(2.0))
                    .flex_wrap()
                    .justify_between()
                    .child(
                        hstack(8.0)
                            .child(
                                primary_button("settings-save-btn", save_label)
                                    .on_press_win(cx, |this, window, cx| {
                                        this.save_settings(window, cx)
                                    }),
                            )
                            .child(
                                outline_button("settings-reset-btn", "Reset defaults", 12.0)
                                    .on_press_win(cx, |this, window, cx| {
                                        this.reset_settings_defaults(window, cx)
                                    }),
                            ),
                    )
                    .child(status_right),
            )
    }

    /// Renders Card 3: Read-only local SQLite file path and saved conversation/message counts.
    fn render_storage_card(&self) -> Div {
        let (storage_path, history_summary) =
            match (&self.settings.saved, self.settings.load_status) {
                (Some(saved), _) => (
                    saved.storage_path.clone(),
                    format!(
                        "{} conversations · {} messages",
                        saved.conversation_count, saved.message_count
                    ),
                ),
                (None, LoadStatus::Failed) => {
                    ("Unavailable".to_string(), "Unavailable".to_string())
                }
                (None, LoadStatus::Loading | LoadStatus::Loaded) => {
                    ("Loading...".to_string(), "Loading...".to_string())
                }
            };

        surface_card(12.0)
            .child(titled_block(
                "Local storage",
                "Settings and conversations stay on this device in one SQLite database file.",
                15.0,
                12.5,
                3.0,
            ))
            .child(
                vstack(8.0)
                    .text_size(px(12.5))
                    .child(kv_row("Database file", storage_path))
                    .child(kv_row("Saved history", history_summary)),
            )
    }
}
