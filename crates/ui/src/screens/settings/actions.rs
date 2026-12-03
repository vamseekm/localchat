use gpui::{Context, Window};
use protocol::{Settings, SettingsPatch};

use crate::{
    client,
    state::{SettingsSaveState, ToggleSettingField},
};

use super::super::AppShell;

impl AppShell {
    /// Applies a settings response and syncs `system_prompt_input` on success.
    fn apply_settings_with_prompt(
        &mut self,
        result: Result<Settings, String>,
        from_save: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let prompt_text = result
            .as_ref()
            .ok()
            .and_then(|s| s.system_prompt.clone())
            .unwrap_or_default();
        let ok = result.is_ok();
        self.settings.apply_response(result, from_save);
        if ok {
            self.system_prompt_input.update(cx, |input, cx| {
                input.set_text(prompt_text, window, cx);
            });
        }
    }

    /// Fetches `GET /api/settings`, syncs editable Settings fields (including `system_prompt_input`)
    /// when no unsaved edits exist, and attempts initial conversation hydration.
    pub(in crate::screens) fn refresh_settings(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let base_url = self.api_base_url.clone();
        self.settings_refresh.replace(|request_gen| {
            cx.spawn_in(window, async move |this, cx| {
                let result = client::fetch_settings(&base_url).await;
                let _ = this.update_in(cx, |view, window, cx| {
                    if !view.settings_refresh.is_current(request_gen) {
                        return;
                    }
                    if view.settings.is_dirty() || view.settings.is_saving() {
                        if let Ok(saved) = result {
                            view.settings.saved = Some(saved);
                        }
                    } else {
                        view.apply_settings_with_prompt(result, false, window, cx);
                    }
                    view.try_restore_initial_conversation(cx);
                    cx.notify();
                });
            })
        });
    }

    /// Refreshes settings counts quietly without cancelling an in-flight save or overwriting drafts.
    pub(in crate::screens) fn refresh_settings_counts(&mut self, cx: &mut Context<Self>) {
        let base_url = self.api_base_url.clone();
        self.spawn_in_slot(
            |s| &mut s.settings_refresh,
            async move { client::fetch_settings(&base_url).await },
            |view, result, _| {
                if let Ok(saved) = result {
                    if !view.settings.is_dirty() && !view.settings.is_saving() {
                        view.settings.apply_response(Ok(saved), false);
                    } else {
                        view.settings.saved = Some(saved);
                    }
                }
            },
            cx,
        );
    }

    /// Flips one immediate boolean setting (`auto_load_last_weights` or `enable_thinking`) and
    /// persists it via `PATCH /api/settings` without discarding unsaved form edits.
    pub(in crate::screens) fn toggle_setting(
        &mut self,
        field: ToggleSettingField,
        cx: &mut Context<Self>,
    ) {
        let next_value = self.settings.begin_toggle(field);
        let mut patch = SettingsPatch::default();
        match field {
            ToggleSettingField::AutoLoadLastWeights => {
                patch.auto_load_last_weights = Some(next_value)
            }
            ToggleSettingField::EnableThinking => patch.enable_thinking = Some(next_value),
        }
        cx.notify();

        let base_url = self.api_base_url.clone();
        self.spawn_in_slot(
            |s| &mut s.settings_toggle,
            async move { client::patch_settings(&base_url, patch).await },
            move |view, result, _| {
                view.settings_refresh.invalidate();
                view.settings.apply_toggle_response(result, field);
            },
            cx,
        );
    }

    /// Persists the Settings form (`auto_load_last_weights`, `system_prompt`, `temperature`,
    /// `top_p`, `enable_thinking`) via `PATCH /api/settings`.
    pub(in crate::screens) fn save_settings(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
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
                view.settings_refresh.invalidate();
                view.apply_settings_with_prompt(result, true, window, cx);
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
