use protocol::{
    DEFAULT_ENABLE_THINKING, DEFAULT_TEMPERATURE, DEFAULT_TOP_P, Settings, SettingsPatch,
    TEMPERATURE_MAX, TEMPERATURE_MIN, TOP_P_MAX,
};

use super::navigation::LoadStatus;

const TOP_P_STEP_MIN: f32 = 0.1;

/// Explicit save lifecycle for the editable Settings form.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SettingsSaveState {
    #[default]
    Clean,
    Dirty,
    Saving,
    Saved,
}

/// Identifies a boolean setting persisted immediately via `PATCH /api/settings`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToggleSettingField {
    AutoLoadLastWeights,
    EnableThinking,
}

/// Target-independent state for the Settings page draft form and persisted backend settings.
#[derive(Debug, Clone, PartialEq)]
pub struct SettingsState {
    pub saved: Option<Settings>,
    pub load_status: LoadStatus,
    pub save_state: SettingsSaveState,
    pub auto_load_last_weights: bool,
    pub temperature: f32,
    pub top_p: f32,
    pub enable_thinking: bool,
    pub error: Option<String>,
}

impl Default for SettingsState {
    /// Initializes [`SettingsState`] with default local inference sampling values before the first
    /// `GET /api/settings` response arrives.
    fn default() -> Self {
        Self {
            saved: None,
            load_status: LoadStatus::Loading,
            save_state: SettingsSaveState::Clean,
            auto_load_last_weights: true,
            temperature: DEFAULT_TEMPERATURE,
            top_p: DEFAULT_TOP_P,
            enable_thinking: DEFAULT_ENABLE_THINKING,
            error: None,
        }
    }
}

impl SettingsState {
    /// Returns `true` when editable Settings fields hold unsaved draft changes.
    pub fn is_dirty(&self) -> bool {
        self.save_state == SettingsSaveState::Dirty
    }

    /// Returns `true` while a `Save changes` or `Reset defaults` request is in flight.
    pub fn is_saving(&self) -> bool {
        self.save_state == SettingsSaveState::Saving
    }

    /// Hydrates form state from a `GET /api/settings` or full `PATCH /api/settings` result.
    pub fn apply_response(&mut self, result: Result<Settings, String>, from_save: bool) {
        match result {
            Ok(settings) => {
                self.auto_load_last_weights = settings.auto_load_last_weights;
                self.temperature = round_two_decimals(settings.temperature);
                self.top_p = round_two_decimals(settings.top_p);
                self.enable_thinking = settings.enable_thinking;
                self.saved = Some(settings);
                self.load_status = LoadStatus::Loaded;
                self.save_state = if from_save {
                    SettingsSaveState::Saved
                } else {
                    SettingsSaveState::Clean
                };
                self.error = None;
            }
            Err(err) => {
                if self.load_status == LoadStatus::Loading {
                    self.load_status = LoadStatus::Failed;
                }
                if self.save_state == SettingsSaveState::Saving {
                    self.save_state = SettingsSaveState::Dirty;
                }
                self.error = Some(err);
            }
        }
    }

    /// Applies an immediate toggle `PATCH /api/settings` result without discarding unsaved
    /// `temperature`, `top_p`, or `system_prompt` edits when [`SettingsSaveState::Dirty`] is active.
    pub fn apply_toggle_response(
        &mut self,
        result: Result<Settings, String>,
        field: ToggleSettingField,
    ) {
        match result {
            Ok(settings) => {
                self.load_status = LoadStatus::Loaded;
                self.error = None;
                if self.is_dirty() {
                    match field {
                        ToggleSettingField::AutoLoadLastWeights => {
                            self.auto_load_last_weights = settings.auto_load_last_weights;
                        }
                        ToggleSettingField::EnableThinking => {
                            self.enable_thinking = settings.enable_thinking;
                        }
                    }
                    self.saved = Some(settings);
                } else {
                    self.auto_load_last_weights = settings.auto_load_last_weights;
                    self.temperature = round_two_decimals(settings.temperature);
                    self.top_p = round_two_decimals(settings.top_p);
                    self.enable_thinking = settings.enable_thinking;
                    self.saved = Some(settings);
                    self.save_state = SettingsSaveState::Saved;
                }
            }
            Err(err) => {
                if let Some(saved) = &self.saved {
                    match field {
                        ToggleSettingField::AutoLoadLastWeights => {
                            self.auto_load_last_weights = saved.auto_load_last_weights;
                        }
                        ToggleSettingField::EnableThinking => {
                            self.enable_thinking = saved.enable_thinking;
                        }
                    }
                }
                self.error = Some(err);
            }
        }
    }

    /// Flips one immediate toggle field optimistically without altering [`SettingsState::save_state`]
    /// and returns the new value to send in `PATCH /api/settings`.
    pub fn begin_toggle(&mut self, field: ToggleSettingField) -> bool {
        self.error = None;
        match field {
            ToggleSettingField::AutoLoadLastWeights => {
                self.auto_load_last_weights = !self.auto_load_last_weights;
                self.auto_load_last_weights
            }
            ToggleSettingField::EnableThinking => {
                self.enable_thinking = !self.enable_thinking;
                self.enable_thinking
            }
        }
    }

    /// Toggles `auto_load_last_weights` in the editable draft and marks the form dirty.
    pub fn toggle_auto_load(&mut self) {
        self.auto_load_last_weights = !self.auto_load_last_weights;
        self.save_state = SettingsSaveState::Dirty;
    }

    /// Toggles `enable_thinking` in the editable draft and marks the form dirty.
    pub fn toggle_enable_thinking(&mut self) {
        self.enable_thinking = !self.enable_thinking;
        self.save_state = SettingsSaveState::Dirty;
    }

    /// Adjusts `temperature` by `delta`, clamping to [`TEMPERATURE_MIN`]..=[`TEMPERATURE_MAX`]
    /// rounded to two decimal places.
    pub fn step_temperature(&mut self, delta: f32) {
        self.temperature =
            round_two_decimals((self.temperature + delta).clamp(TEMPERATURE_MIN, TEMPERATURE_MAX));
        self.save_state = SettingsSaveState::Dirty;
    }

    /// Adjusts `top_p` by `delta`, clamping to `0.1..=1.0` rounded to two decimal places.
    pub fn step_top_p(&mut self, delta: f32) {
        self.top_p = round_two_decimals((self.top_p + delta).clamp(TOP_P_STEP_MIN, TOP_P_MAX));
        self.save_state = SettingsSaveState::Dirty;
    }

    /// Resets editable generation defaults back to `temperature = 0.70`, `top_p = 0.90`,
    /// `enable_thinking = true`, and `auto_load_last_weights = true`.
    pub fn reset_defaults(&mut self) {
        self.auto_load_last_weights = true;
        self.temperature = DEFAULT_TEMPERATURE;
        self.top_p = DEFAULT_TOP_P;
        self.enable_thinking = DEFAULT_ENABLE_THINKING;
        self.save_state = SettingsSaveState::Dirty;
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
