//! Shared weights lifecycle state and target path validation for embedded inference engines.

use std::sync::{Arc, Mutex};

use anyhow::Result;
use protocol::{EngineStatus, WeightHealthResponse, WeightsFormat};

use crate::interface::WeightsTarget;

/// Default error message returned when chat is requested before any weights are loaded.
pub(crate) const UNLOADED_STREAM_ERROR: &str =
    "No weights loaded. Download weights on the Weights page.";

/// Builds the canonical unloaded [`WeightHealthResponse`] reported before any weights are loaded.
pub(crate) fn unloaded_health() -> WeightHealthResponse {
    WeightHealthResponse {
        status: EngineStatus::Unloaded,
        weights_name: "No weights loaded".to_string(),
        error: Some("Download weights on the Weights page to run locally.".to_string()),
    }
}

/// Validates that `target.path` exists on disk and matches the expected layout for `target.format`.
///
/// # Errors
/// Returns an error if a GGUF file is missing or an MLX directory or its `config.json` is missing.
pub(crate) fn validate_target(target: &WeightsTarget) -> Result<()> {
    match target.format {
        WeightsFormat::Gguf => {
            anyhow::ensure!(
                target.path.is_file(),
                "GGUF weights file does not exist: {}",
                target.path.display()
            );
        }
        WeightsFormat::Mlx => {
            anyhow::ensure!(
                target.path.is_dir(),
                "MLX weights directory does not exist: {}",
                target.path.display()
            );
            anyhow::ensure!(
                target.path.join("config.json").is_file(),
                "MLX weights directory is missing config.json: {}",
                target.path.display()
            );
        }
    }
    Ok(())
}

/// Internal lifecycle state held for one embedded inference engine's loaded weights.
enum LifecycleState<T> {
    Unloaded,
    Loading { weights_name: String },
    Ready(Arc<T>),
    Failed { weights_name: String, error: String },
}

/// Synchronized weights lifecycle shared by [`crate::LlamaCppEngine`] and [`crate::OxinferEngine`].
pub(crate) struct WeightsLifecycle<T> {
    state: Mutex<LifecycleState<T>>,
}

impl<T> WeightsLifecycle<T> {
    /// Creates an unloaded [`WeightsLifecycle`].
    pub(crate) fn new() -> Self {
        Self {
            state: Mutex::new(LifecycleState::Unloaded),
        }
    }

    /// Releases any loaded weights and resets the lifecycle to [`LifecycleState::Unloaded`].
    ///
    /// # Panics
    /// Panics if the internal state mutex is poisoned.
    pub(crate) fn unload(&self) {
        let mut state = self.state.lock().expect("inference state lock poisoned");
        *state = LifecycleState::Unloaded;
    }

    /// Transitions the lifecycle to [`LifecycleState::Loading`], dropping any previously loaded weights.
    ///
    /// # Panics
    /// Panics if the internal state mutex is poisoned.
    pub(crate) fn begin_loading(&self, weights_name: String) {
        let mut state = self.state.lock().expect("inference state lock poisoned");
        *state = LifecycleState::Loading { weights_name };
    }

    /// Commits a blocking load outcome to [`LifecycleState::Ready`] or [`LifecycleState::Failed`].
    ///
    /// # Errors
    /// Propagates `Err(err)` after recording the failure state for `/api/weights/status`.
    ///
    /// # Panics
    /// Panics if the internal state mutex is poisoned.
    pub(crate) fn finish_loading(&self, weights_name: String, loaded: Result<T>) -> Result<String> {
        let mut state = self.state.lock().expect("inference state lock poisoned");
        match loaded {
            Ok(weights) => {
                *state = LifecycleState::Ready(Arc::new(weights));
                Ok(weights_name)
            }
            Err(err) => {
                *state = LifecycleState::Failed {
                    weights_name,
                    error: err.to_string(),
                };
                Err(err)
            }
        }
    }

    /// Returns the current [`WeightHealthResponse`] using `name_of` to extract the loaded display name.
    ///
    /// # Panics
    /// Panics if the internal state mutex is poisoned.
    pub(crate) fn status(&self, name_of: impl FnOnce(&T) -> &str) -> WeightHealthResponse {
        let state = self.state.lock().expect("inference state lock poisoned");
        match &*state {
            LifecycleState::Unloaded => unloaded_health(),
            LifecycleState::Loading { weights_name } => WeightHealthResponse {
                status: EngineStatus::Loading,
                weights_name: weights_name.clone(),
                error: Some("Loading weights...".to_string()),
            },
            LifecycleState::Ready(loaded) => WeightHealthResponse {
                status: EngineStatus::Ready,
                weights_name: name_of(loaded).to_string(),
                error: None,
            },
            LifecycleState::Failed {
                weights_name,
                error,
            } => WeightHealthResponse {
                status: EngineStatus::Failed,
                weights_name: weights_name.clone(),
                error: Some(error.clone()),
            },
        }
    }

    /// Clones the loaded weights handle when ready, or returns a user-facing error message.
    ///
    /// # Errors
    /// Returns an error string when weights are unloaded, still loading, or failed to load.
    ///
    /// # Panics
    /// Panics if the internal state mutex is poisoned.
    pub(crate) fn ready_handle(&self) -> Result<Arc<T>, String> {
        let state = self.state.lock().expect("inference state lock poisoned");
        match &*state {
            LifecycleState::Ready(loaded) => Ok(Arc::clone(loaded)),
            LifecycleState::Loading { .. } => {
                Err("Weights are still loading. Try again in a moment.".to_string())
            }
            LifecycleState::Failed { error, .. } => Err(error.clone()),
            LifecycleState::Unloaded => Err(UNLOADED_STREAM_ERROR.to_string()),
        }
    }
}
