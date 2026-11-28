use gpui::{Context, Window};
use protocol::SettingsPatch;

use crate::{
    client,
    state::{SettingsSaveState, ToggleSettingField},
};

use super::super::AppShell;

impl AppShell {
    /// Fetches `GET /api/settings`, syncs editable Settings fields (including `system_prompt_input`)
    /// when no unsaved edits exist, and attempts initial conversation hydration.
    pub(in crate::screens) fn refresh_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.settings_refresh_gen = self.settings_refresh_gen.wrapping_add(1);
        let request_gen = self.settings_refresh_gen;
        let base_url = self.api_base_url.clone();
        self._settings_refresh_task = Some(cx.spawn_in(window, async move |this, cx| {
            let result = client::fetch_settings(&base_url).await;
            let _ = this.update_in(cx, |view, window, cx| {
                if view.settings_refresh_gen != request_gen {
                    return;
                }
                if view.settings.is_dirty() || view.settings.is_saving() {
                    if let Ok(saved) = result {
                        view.settings.saved = Some(saved);
                    }
                    view.try_restore_initial_conversation(cx);
                    cx.notify();
                    return;
                }
                let prompt_text = result
                    .as_ref()
                    .ok()
                    .and_then(|s| s.system_prompt.clone())
                    .unwrap_or_default();
                let ok = result.is_ok();
                view.settings.apply_response(result, false);
                if ok {
                    view.system_prompt_input.update(cx, |input, cx| {
                        input.set_text(prompt_text, window, cx);
                    });
                }
                view.try_restore_initial_conversation(cx);
                cx.notify();
            });
        }));
    }

    /// Refreshes settings counts quietly without cancelling an in-flight save or overwriting drafts.
    pub(in crate::screens) fn refresh_settings_counts(&mut self, cx: &mut Context<Self>) {
        self.settings_refresh_gen = self.settings_refresh_gen.wrapping_add(1);
        let request_gen = self.settings_refresh_gen;
        let base_url = self.api_base_url.clone();
        self._settings_refresh_task = Some(cx.spawn(async move |this, cx| {
            let result = client::fetch_settings(&base_url).await;
            let _ = this.update(cx, |view, cx| {
                if view.settings_refresh_gen != request_gen {
                    return;
                }
                if let Ok(saved) = result {
                    if !view.settings.is_dirty() && !view.settings.is_saving() {
                        view.settings.apply_response(Ok(saved), false);
                    } else {
                        view.settings.saved = Some(saved);
                    }
                    cx.notify();
                }
            });
        }));
    }

    /// Toggles `auto_load_last_weights` and immediately persists the toggle via `PATCH /api/settings`.
    pub(super) fn toggle_auto_load_setting(&mut self, cx: &mut Context<Self>) {
        let next_value = self
            .settings
            .begin_toggle(ToggleSettingField::AutoLoadLastWeights);
        self.patch_setting_toggle(
            ToggleSettingField::AutoLoadLastWeights,
            SettingsPatch {
                auto_load_last_weights: Some(next_value),
                ..Default::default()
            },
            cx,
        );
    }

    /// Toggles `enable_thinking` from the Chat composer pill or Settings switch and persists it
    /// immediately via `PATCH /api/settings`.
    pub(in crate::screens) fn toggle_enable_thinking_setting(&mut self, cx: &mut Context<Self>) {
        let next_value = self
            .settings
            .begin_toggle(ToggleSettingField::EnableThinking);
        self.patch_setting_toggle(
            ToggleSettingField::EnableThinking,
            SettingsPatch {
                enable_thinking: Some(next_value),
                ..Default::default()
            },
            cx,
        );
    }

    /// Persists an immediate boolean toggle patch via `PATCH /api/settings` in its own task slot
    /// without discarding unsaved form edits.
    fn patch_setting_toggle(
        &mut self,
        field: ToggleSettingField,
        patch: SettingsPatch,
        cx: &mut Context<Self>,
    ) {
        self.settings_toggle_gen = self.settings_toggle_gen.wrapping_add(1);
        let toggle_gen = self.settings_toggle_gen;
        cx.notify();

        let base_url = self.api_base_url.clone();
        self._settings_toggle_task = Some(cx.spawn(async move |this, cx| {
            let result = client::patch_settings(&base_url, patch).await;
            let _ = this.update(cx, |view, cx| {
                if view.settings_toggle_gen != toggle_gen {
                    return;
                }
                view.settings_refresh_gen = view.settings_refresh_gen.wrapping_add(1);
                view.settings.apply_toggle_response(result, field);
                cx.notify();
            });
        }));
    }

    /// Persists the Settings form (`auto_load_last_weights`, `system_prompt`, `temperature`,
    /// `top_p`, `enable_thinking`) via `PATCH /api/settings`.
    pub(in crate::screens) fn save_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Guard against overlapping saves and snapshot the current Settings form patch.
        if self.settings.is_saving() {
            return;
        }
        let prompt_text = self.system_prompt_input.read(cx).text();
        let patch = self.settings.build_patch(&prompt_text);
        self.settings.save_state = SettingsSaveState::Saving;
        self.settings.error = None;
        cx.notify();

        // Persist via PATCH /api/settings in its own save slot and sync normalized values back.
        let base_url = self.api_base_url.clone();
        self._settings_save_task = Some(cx.spawn_in(window, async move |this, cx| {
            let result = client::patch_settings(&base_url, patch).await;
            let _ = this.update_in(cx, |view, window, cx| {
                view.settings_refresh_gen = view.settings_refresh_gen.wrapping_add(1);
                let saved_prompt = result
                    .as_ref()
                    .ok()
                    .and_then(|s| s.system_prompt.clone())
                    .unwrap_or_default();
                let ok = result.is_ok();
                view.settings.apply_response(result, true);
                if ok {
                    view.system_prompt_input.update(cx, |input, cx| {
                        input.set_text(saved_prompt, window, cx);
                    });
                }
                cx.notify();
            });
        }));
    }

    /// Resets the editable Settings controls back to defaults (`temperature = 0.70`, `top_p = 0.90`,
    /// `enable_thinking = true`, empty system prompt, auto-load enabled) and saves them immediately.
    pub(super) fn reset_settings_defaults(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.settings.is_saving() {
            return;
        }
        self.settings.reset_defaults();
        self.system_prompt_input.update(cx, |input, cx| {
            input.clear(window, cx);
        });
        self.save_settings(window, cx);
    }
}
