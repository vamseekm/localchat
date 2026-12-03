use gpui::{Context, Div, Stateful, div, prelude::*, px, rgb};

use crate::{
    components::{
        ClickExt, DivExt, StepperConfig, bold_label, error_banner, hstack, inset_row, muted_label,
        outline_button, page_scroll_container, pill_switch, primary_button, status_dot,
        stepper_row, surface_card, vstack,
    },
    state::{LoadStatus, SettingsSaveState, ToggleSettingField, WeightSummary},
    theme,
};

use super::super::AppShell;

impl AppShell {
    /// Renders the scrollable single-column Settings page matching the Weights card system:
    /// Auto-load last weights, Generation (`Enable thinking`, `System prompt`, `Temperature`,
    /// `Top-p`), and Storage info.
    pub(in crate::screens) fn render_settings_body(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let col = vstack(20.0)
            .w_full()
            .max_w(px(720.0))
            .mx_auto()
            .child(bold_label(18.0, theme::TEXT_PRIMARY, "Settings"))
            .when_some(self.settings.error.as_ref(), |el, error| {
                el.child(error_banner(format!("Error: {error}")))
            })
            .child(self.render_startup_card(cx))
            .child(self.render_generation_card(cx))
            .child(self.render_storage_card());

        page_scroll_container("settings-scroll", col)
    }

    /// Renders Card 1: Auto-load last weights toggle and saved active weights row when set.
    fn render_startup_card(&self, cx: &mut Context<Self>) -> Div {
        let toggle = pill_switch(
            "settings-auto-load-toggle",
            self.settings.auto_load_last_weights,
            |this: &mut Self, cx| this.toggle_setting(ToggleSettingField::AutoLoadLastWeights, cx),
            cx,
        );

        let saved_weight = self
            .settings
            .saved
            .as_ref()
            .and_then(|s| s.active_weight_id.as_deref())
            .map(|id| match self.weights.describe_weight(id) {
                Some(WeightSummary { name, cached }) => (name, cached),
                None => (id.to_string(), true),
            });

        surface_card(12.0)
            .child(
                hstack(12.0)
                    .justify_between()
                    .child(bold_label(
                        14.0,
                        theme::TEXT_PRIMARY,
                        "Auto-load last weights",
                    ))
                    .child(toggle),
            )
            .when_some(saved_weight, |card, (display, cached)| {
                let value = if cached {
                    display
                } else {
                    format!("{display} · Not downloaded")
                };
                card.child(
                    inset_row(8.0)
                        .flex_wrap()
                        .text_size(px(12.5))
                        .child(muted_label(12.5, "Last active"))
                        .child(bold_label(12.5, theme::TEXT_SECONDARY, value)),
                )
            })
    }

    /// Renders Card 2: Editable generation defaults (`Enable thinking`, `System prompt`,
    /// `Temperature`, `Top-p`) and the `Save` / `Reset` bar.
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
                value_text: format!("{:.2}", self.settings.top_p),
            },
            |this: &mut Self| this.settings.step_top_p(-0.05),
            |this: &mut Self| this.settings.step_top_p(0.05),
            cx,
        );

        let save_label = if self.settings.is_saving() {
            "Saving..."
        } else {
            "Save"
        };
        let status_right = match self.settings.save_state {
            SettingsSaveState::Saved => hstack(7.0)
                .text_size(px(12.0))
                .text_color(rgb(theme::TEXT_SECONDARY))
                .child(status_dot(theme::STATUS_READY, 6.0))
                .child("Saved"),
            SettingsSaveState::Dirty => muted_label(12.0, "Unsaved"),
            SettingsSaveState::Saving => muted_label(12.0, "Saving..."),
            SettingsSaveState::Clean => div(),
        };

        surface_card(14.0)
            .child(bold_label(15.0, theme::TEXT_PRIMARY, "Generation"))
            .child(
                inset_row(12.0)
                    .child(bold_label(13.0, theme::TEXT_PRIMARY, "Enable thinking"))
                    .child(thinking_toggle),
            )
            .child(
                vstack(6.0)
                    .child(bold_label(12.5, theme::TEXT_SECONDARY, "System prompt"))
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
                                outline_button("settings-reset-btn", "Reset", 12.0)
                                    .on_press_win(cx, |this, window, cx| {
                                        this.reset_settings_defaults(window, cx)
                                    }),
                            ),
                    )
                    .child(status_right),
            )
    }

    /// Renders Card 3: Read-only local SQLite database file path.
    fn render_storage_card(&self) -> Div {
        let storage_path = match (&self.settings.saved, self.settings.load_status) {
            (Some(saved), _) => saved.storage_path.clone(),
            (None, LoadStatus::Failed) => "Unavailable".to_string(),
            (None, LoadStatus::Loading | LoadStatus::Loaded) => "Loading...".to_string(),
        };

        surface_card(10.0)
            .child(bold_label(15.0, theme::TEXT_PRIMARY, "Storage"))
            .child(
                hstack(8.0)
                    .flex_wrap()
                    .justify_between()
                    .text_size(px(12.5))
                    .child(div().text_color(rgb(theme::TEXT_MUTED)).child("Database"))
                    .child(
                        div()
                            .text_color(rgb(theme::TEXT_SECONDARY))
                            .child(storage_path),
                    ),
            )
    }
}
