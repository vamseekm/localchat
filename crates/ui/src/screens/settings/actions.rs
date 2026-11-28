use gpui::{Context, Window};
use protocol::SettingsPatch;

use crate::client;

use super::super::AppShell;

impl AppShell {
    /// Fetches `GET /api/settings`, syncs editable Settings fields (including `system_prompt_input`),
    /// and attempts initial conversation hydration once conversations are also available.
    pub(in crate::screens) fn refresh_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let base_url = self.api_base_url.clone();
        self._settings_task = Some(cx.spawn_in(window, async move |this, cx| {
            let result = client::fetch_settings(&base_url).await;
            let _ = this.update_in(cx, |view, window, cx| {
                let prompt_text = result
                    .as_ref()
                    .ok()
                    .and_then(|s| s.system_prompt.clone())
                    .unwrap_or_default();
                view.settings.apply_response(result, false);
                if !view.settings.dirty {
                    view.system_prompt_input.update(cx, |input, cx| {
                        input.set_text(prompt_text, window, cx);
                    });
                }
                view.try_restore_initial_conversation(cx);
                cx.notify();
            });
        }));
    }

    /// Refreshes settings counts quietly without overwriting an edited system prompt draft.
    pub(in crate::screens) fn refresh_settings_counts(&mut self, cx: &mut Context<Self>) {
        let base_url = self.api_base_url.clone();
        self._settings_task = Some(cx.spawn(async move |this, cx| {
            let result = client::fetch_settings(&base_url).await;
            let _ = this.update(cx, |view, cx| {
                if let Ok(saved) = result {
                    if !view.settings.dirty {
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
        self.settings.toggle_auto_load();
        self.patch_setting_toggle(
            SettingsPatch {
                auto_load_last_weights: Some(self.settings.auto_load_last_weights),
                ..Default::default()
            },
            cx,
        );
    }

    /// Toggles `enable_thinking` from the Chat composer pill or Settings switch and persists it
    /// immediately via `PATCH /api/settings`.
    pub(in crate::screens) fn toggle_enable_thinking_setting(&mut self, cx: &mut Context<Self>) {
        self.settings.toggle_enable_thinking();
        self.patch_setting_toggle(
            SettingsPatch {
                enable_thinking: Some(self.settings.enable_thinking),
                ..Default::default()
            },
            cx,
        );
    }

    /// Persists an immediate boolean toggle patch via `PATCH /api/settings` and refreshes state.
    fn patch_setting_toggle(&mut self, patch: SettingsPatch, cx: &mut Context<Self>) {
        self.settings.saving = true;
        cx.notify();

        let base_url = self.api_base_url.clone();
        self._settings_task = Some(cx.spawn(async move |this, cx| {
            let result = client::patch_settings(&base_url, patch).await;
            let _ = this.update(cx, |view, cx| {
                view.settings.apply_response(result, true);
                cx.notify();
            });
        }));
    }

    /// Persists the Settings form (`auto_load_last_weights`, `system_prompt`, `temperature`,
    /// `top_p`, `enable_thinking`) via `PATCH /api/settings`.
    pub(in crate::screens) fn save_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Guard against overlapping saves and snapshot the current Settings form patch.
        if self.settings.saving {
            return;
        }
        let prompt_text = self.system_prompt_input.read(cx).text();
        let patch = self.settings.build_patch(&prompt_text);
        self.settings.saving = true;
        self.settings.just_saved = false;
        self.settings.error = None;
        cx.notify();

        // Persist via PATCH /api/settings and sync normalized values back into the form inputs.
        let base_url = self.api_base_url.clone();
        self._settings_task = Some(cx.spawn_in(window, async move |this, cx| {
            let result = client::patch_settings(&base_url, patch).await;
            let _ = this.update_in(cx, |view, window, cx| {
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
        self.settings.reset_defaults();
        self.system_prompt_input.update(cx, |input, cx| {
            input.clear(window, cx);
        });
        self.save_settings(window, cx);
    }
}
