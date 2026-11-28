use protocol::{
    DEFAULT_ENABLE_THINKING, DEFAULT_TEMPERATURE, DEFAULT_TOP_P, Settings, SettingsPatch,
};

/// Target-independent state for the Settings page draft form and persisted backend settings.
#[derive(Debug, Clone, PartialEq)]
pub struct SettingsState {
    pub saved: Option<Settings>,
    pub loaded: bool,
    pub auto_load_last_weights: bool,
    pub temperature: f32,
    pub top_p: f32,
    pub enable_thinking: bool,
    pub dirty: bool,
    pub saving: bool,
    pub just_saved: bool,
    pub error: Option<String>,
}

impl Default for SettingsState {
    /// Initializes [`SettingsState`] with default local inference sampling values before the first
    /// `GET /api/settings` response arrives.
    fn default() -> Self {
        Self {
            saved: None,
            loaded: false,
            auto_load_last_weights: true,
            temperature: DEFAULT_TEMPERATURE,
            top_p: DEFAULT_TOP_P,
            enable_thinking: DEFAULT_ENABLE_THINKING,
            dirty: false,
            saving: false,
            just_saved: false,
            error: None,
        }
    }
}

impl SettingsState {
    /// Hydrates form state from a `GET /api/settings` or `PATCH /api/settings` result.
    pub fn apply_response(&mut self, result: Result<Settings, String>, from_save: bool) {
        self.saving = false;
        match result {
            Ok(settings) => {
                self.auto_load_last_weights = settings.auto_load_last_weights;
                self.temperature = round_two_decimals(settings.temperature);
                self.top_p = round_two_decimals(settings.top_p);
                self.enable_thinking = settings.enable_thinking;
                self.saved = Some(settings);
                self.loaded = true;
                self.dirty = false;
                self.just_saved = from_save;
                self.error = None;
            }
            Err(err) => {
                self.just_saved = false;
                self.error = Some(err);
            }
        }
    }

    /// Toggles `auto_load_last_weights` in the editable draft and clears the saved indicator.
    pub fn toggle_auto_load(&mut self) {
        self.auto_load_last_weights = !self.auto_load_last_weights;
        self.dirty = true;
        self.just_saved = false;
    }

    /// Toggles `enable_thinking` in the editable draft and clears the saved indicator.
    pub fn toggle_enable_thinking(&mut self) {
        self.enable_thinking = !self.enable_thinking;
        self.dirty = true;
        self.just_saved = false;
    }

    /// Adjusts `temperature` by `delta`, clamping to `0.0..=2.0` rounded to two decimal places.
    pub fn step_temperature(&mut self, delta: f32) {
        self.temperature = round_two_decimals((self.temperature + delta).clamp(0.0, 2.0));
        self.dirty = true;
        self.just_saved = false;
    }

    /// Adjusts `top_p` by `delta`, clamping to `0.1..=1.0` rounded to two decimal places.
    pub fn step_top_p(&mut self, delta: f32) {
        self.top_p = round_two_decimals((self.top_p + delta).clamp(0.1, 1.0));
        self.dirty = true;
        self.just_saved = false;
    }

    /// Resets editable generation defaults back to `temperature = 0.70`, `top_p = 0.90`,
    /// `enable_thinking = true`, and `auto_load_last_weights = true`.
    pub fn reset_defaults(&mut self) {
        self.auto_load_last_weights = true;
        self.temperature = DEFAULT_TEMPERATURE;
        self.top_p = DEFAULT_TOP_P;
        self.enable_thinking = DEFAULT_ENABLE_THINKING;
        self.dirty = true;
        self.just_saved = false;
    }

    /// Builds a [`SettingsPatch`] from the current form draft and `system_prompt_text`.
    pub fn build_patch(&self, system_prompt_text: &str) -> SettingsPatch {
        let trimmed = system_prompt_text.trim();
        let system_prompt = if trimmed.is_empty() {
            Some(None)
        } else {
            Some(Some(trimmed.to_string()))
        };
        SettingsPatch {
            auto_load_last_weights: Some(self.auto_load_last_weights),
            system_prompt,
            temperature: Some(self.temperature),
            top_p: Some(self.top_p),
            enable_thinking: Some(self.enable_thinking),
            ..Default::default()
        }
    }
}

/// Rounds a floating-point sampling value to two decimal places to avoid IEEE-754 stepper drift.
fn round_two_decimals(value: f32) -> f32 {
    (value * 100.0).round() / 100.0
}
