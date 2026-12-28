//! Shared weights lifecycle state, RAII activity leases, idle reaper, and GGUF target path
//! validation for embedded inference.

use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use anyhow::{Context, Result};
use protocol::{EngineStatus, WeightHealthResponse, WeightsFormat};
use tokio::runtime::Handle;
use tokio::sync::Mutex as AsyncMutex;
use tokio::task::JoinHandle;

use crate::{UnloadError, interface::WeightsTarget};

/// Validates that `target.path` (and optional `target.mmproj_path`) point to existing GGUF files
/// on disk.
///
/// # Errors
/// Returns an error if the GGUF file or paired Vision projector file does not exist or is not a
/// regular file.
pub(crate) fn validate_target(target: &WeightsTarget) -> Result<()> {
    let WeightsFormat::Gguf = target.format;
    anyhow::ensure!(
        target.path.is_file(),
        "GGUF weights file does not exist: {}",
        target.path.display()
    );
    if let Some(mmproj) = &target.mmproj_path {
        anyhow::ensure!(
            mmproj.is_file(),
            "Vision projector file does not exist: {}",
            mmproj.display()
        );
    }
    Ok(())
}

/// RAII lease returned by [`crate::InferenceEngine::acquire_activity_guard`] keeping active
/// weights pinned in memory and pausing the idle timer for the lifetime of an in-flight turn.
pub struct ActivityGuard {
    on_release: Option<Box<dyn FnOnce() + Send>>,
}

impl Default for ActivityGuard {
    /// Creates an inert [`ActivityGuard`] that performs no action when dropped.
    fn default() -> Self {
        Self { on_release: None }
    }
}

impl ActivityGuard {
    /// Creates an [`ActivityGuard`] that invokes `release` once when dropped.
    pub fn on_release(release: impl FnOnce() + Send + 'static) -> Self {
        Self {
            on_release: Some(Box::new(release)),
        }
    }
}

impl Drop for ActivityGuard {
    /// Releases the activity lease when this guard leaves scope.
    fn drop(&mut self) {
        if let Some(release) = self.on_release.take() {
            release();
        }
    }
}

/// Internal lifecycle state held for the embedded inference engine's loaded weights.
enum LifecycleState<T> {
    Unloaded,
    Loading { weights_name: String },
    Ready(Arc<T>),
    Failed { weights_name: String, error: String },
}

struct LifecycleInner<T> {
    state: LifecycleState<T>,
    active_leases: usize,
    idle_timeout: Option<Duration>,
    idle_unloaded: bool,
    generation: u64,
    reaper: Option<JoinHandle<()>>,
    runtime: Option<Handle>,
}

struct LifecycleCore<T> {
    inner: Mutex<LifecycleInner<T>>,
    switch_lock: Arc<AsyncMutex<()>>,
}

impl<T> LifecycleCore<T> {
    /// Locks the internal lifecycle mutex, panicking if a prior holder poisoned it.
    fn lock(&self) -> MutexGuard<'_, LifecycleInner<T>> {
        self.inner.lock().expect("inference state lock poisoned")
    }
}

/// Synchronized weights lifecycle state machine coordinating serialized loads, activity-guarded
/// synchronous unloads, and optional idle auto-unloading for [`crate::LlamaCppEngine`].
pub struct WeightsLifecycle<T: Send + Sync + 'static> {
    core: Arc<LifecycleCore<T>>,
}

impl<T: Send + Sync + 'static> Default for WeightsLifecycle<T> {
    /// Creates an unloaded [`WeightsLifecycle`] via [`WeightsLifecycle::new`].
    fn default() -> Self {
        Self::new()
    }
}

impl<T: Send + Sync + 'static> Drop for WeightsLifecycle<T> {
    /// Cancels any scheduled idle-reaper task when the owning engine is dropped.
    fn drop(&mut self) {
        if let Ok(mut inner) = self.core.inner.lock()
            && let Some(reaper) = inner.reaper.take()
        {
            reaper.abort();
        }
    }
}

impl<T: Send + Sync + 'static> WeightsLifecycle<T> {
    /// Creates an unloaded [`WeightsLifecycle`] with idle auto-unload disabled.
    pub fn new() -> Self {
        Self {
            core: Arc::new(LifecycleCore {
                inner: Mutex::new(LifecycleInner {
                    state: LifecycleState::Unloaded,
                    active_leases: 0,
                    idle_timeout: None,
                    idle_unloaded: false,
                    generation: 0,
                    reaper: None,
                    runtime: Handle::try_current().ok(),
                }),
                switch_lock: Arc::new(AsyncMutex::new(())),
            }),
        }
    }

    /// Returns the current [`WeightHealthResponse`] using `describe` to extract the loaded display
    /// name, optional trained context-length ceiling, and vision support flag.
    ///
    /// # Panics
    /// Panics if the internal state mutex is poisoned.
    pub fn status(
        &self,
        describe: impl FnOnce(&T) -> (&str, Option<u32>, bool),
    ) -> WeightHealthResponse {
        match &self.core.lock().state {
            LifecycleState::Unloaded => WeightHealthResponse {
                status: EngineStatus::Unloaded,
                weights_name: "No weights loaded".to_string(),
                error: Some("Download weights on the Weights page to run locally.".to_string()),
                max_context_length: None,
                supports_vision: false,
            },
            LifecycleState::Loading { weights_name } => WeightHealthResponse {
                status: EngineStatus::Loading,
                weights_name: weights_name.clone(),
                error: Some("Loading weights...".to_string()),
                max_context_length: None,
                supports_vision: false,
            },
            LifecycleState::Ready(loaded) => {
                let (weights_name, max_context_length, supports_vision) = describe(loaded);
                WeightHealthResponse {
                    status: EngineStatus::Ready,
                    weights_name: weights_name.to_string(),
                    error: None,
                    max_context_length,
                    supports_vision,
                }
            }
            LifecycleState::Failed {
                weights_name,
                error,
            } => WeightHealthResponse {
                status: EngineStatus::Failed,
                weights_name: weights_name.clone(),
                error: Some(error.clone()),
                max_context_length: None,
                supports_vision: false,
            },
        }
    }

    /// Returns `true` when the lifecycle transitioned to `Unloaded` because the idle timer fired.
    ///
    /// # Panics
    /// Panics if the internal state mutex is poisoned.
    pub fn was_idle_unloaded(&self) -> bool {
        self.core.lock().idle_unloaded
    }

    /// Updates or disables the idle auto-unload timeout, resetting any active countdown from now
    /// when `Some(timeout)` is configured while weights are ready and idle.
    ///
    /// Safe to call outside a Tokio runtime; the timer is armed only when a Tokio runtime handle
    /// is available.
    ///
    /// # Panics
    /// Panics if the internal state mutex is poisoned.
    pub fn set_idle_unload(&self, timeout: Option<Duration>) {
        let mut inner = self.core.lock();
        if let Ok(rt) = Handle::try_current() {
            inner.runtime = Some(rt);
        }
        inner.idle_timeout = timeout;
        cancel_reaper(&mut inner);
        if let Some(duration) = timeout
            && inner.active_leases == 0
            && matches!(inner.state, LifecycleState::Ready(_))
        {
            arm_reaper(&self.core, &mut inner, duration);
        }
    }

    /// Acquires an RAII [`ActivityGuard`] that prevents manual or idle unloading while held and
    /// restarts the idle timer when the final lease releases.
    ///
    /// # Panics
    /// Panics if the internal state mutex is poisoned.
    pub fn acquire_activity_guard(&self) -> ActivityGuard {
        let mut inner = self.core.lock();
        if let Ok(rt) = Handle::try_current() {
            inner.runtime = Some(rt);
        }
        inner.active_leases += 1;
        cancel_reaper(&mut inner);
        let core = Arc::clone(&self.core);
        ActivityGuard::on_release(move || release_lease(&core))
    }

    /// Atomically verifies `Ready` state, clones the loaded handle, and acquires an
    /// [`ActivityGuard`] under the same mutex so no unload can race between check and clone.
    ///
    /// # Errors
    /// Returns a user-facing error string when weights are unloaded, still loading, or failed.
    ///
    /// # Panics
    /// Panics if the internal state mutex is poisoned.
    pub fn acquire_ready(&self) -> Result<(Arc<T>, ActivityGuard), String> {
        let mut inner = self.core.lock();
        if let Ok(rt) = Handle::try_current() {
            inner.runtime = Some(rt);
        }
        match &inner.state {
            LifecycleState::Ready(loaded) => {
                let handle = Arc::clone(loaded);
                inner.active_leases += 1;
                cancel_reaper(&mut inner);
                let core = Arc::clone(&self.core);
                let guard = ActivityGuard::on_release(move || release_lease(&core));
                Ok((handle, guard))
            }
            LifecycleState::Loading { .. } => {
                Err("Weights are still loading. Try again in a moment.".to_string())
            }
            LifecycleState::Failed { error, .. } => Err(error.clone()),
            LifecycleState::Unloaded => {
                Err("No weights loaded. Download weights on the Weights page.".to_string())
            }
        }
    }

    /// Serializes weights loads, runs `validate` before mutating state, frees any previously
    /// loaded weights on a blocking thread before calling `loader`, and commits `Ready` or
    /// `Failed` even if the caller drops the future while loading.
    ///
    /// # Errors
    /// Returns an error if `validate` fails, `loader` fails, or the blocking load task panics.
    ///
    /// # Panics
    /// Panics if the internal state mutex is poisoned.
    pub async fn load<V, F>(&self, name: String, validate: V, loader: F) -> Result<String>
    where
        V: FnOnce() -> Result<()>,
        F: FnOnce() -> Result<T> + Send + 'static,
    {
        // Serialize loads and unloads so previous weights finish freeing before allocating next.
        let switch_guard = Arc::clone(&self.core.switch_lock).lock_owned().await;
        validate()?;

        // Transition to Loading and extract any previously loaded handle to drop off-thread.
        let prev = {
            let mut inner = self.core.lock();
            if let Ok(rt) = Handle::try_current() {
                inner.runtime = Some(rt);
            }
            cancel_reaper(&mut inner);
            inner.idle_unloaded = false;
            match std::mem::replace(
                &mut inner.state,
                LifecycleState::Loading {
                    weights_name: name.clone(),
                },
            ) {
                LifecycleState::Ready(loaded) => Some(loaded),
                _ => None,
            }
        };

        // Run free + load + state commit inside spawn_blocking so client disconnect never leaves
        // the lifecycle wedged in Loading.
        let core = Arc::clone(&self.core);
        tokio::task::spawn_blocking(move || {
            let _switch = switch_guard;
            let mut rollback = LoadingRollback::new(Arc::clone(&core), name.clone());
            drop(prev);
            let outcome = loader();
            let result = finish_loading(&core, name, outcome);
            rollback.disarm();
            result
        })
        .await
        .context("weights load worker panicked")?
    }

    /// Unloads any loaded or failed weights from memory, running `Drop` for the loaded value on a
    /// blocking thread before returning. Idempotent when already `Unloaded`.
    ///
    /// # Errors
    /// Returns [`UnloadError::Loading`] if a load is currently running, [`UnloadError::Busy`] if
    /// any [`ActivityGuard`] or stream lease is held, or [`UnloadError::Internal`] if the blocking
    /// cleanup task panics.
    ///
    /// # Panics
    /// Panics if the internal state mutex is poisoned.
    pub async fn unload(&self) -> Result<(), UnloadError> {
        // Fail fast with Loading when a load holds switch_lock; wait if another unload is freeing.
        let switch_guard = match Arc::clone(&self.core.switch_lock).try_lock_owned() {
            Ok(guard) => guard,
            Err(_) => {
                if matches!(self.core.lock().state, LifecycleState::Loading { .. }) {
                    return Err(UnloadError::Loading);
                }
                Arc::clone(&self.core.switch_lock).lock_owned().await
            }
        };

        // Verify no load or active stream lease is running, then transition atomically to Unloaded.
        let unloaded = {
            let mut inner = self.core.lock();
            if matches!(inner.state, LifecycleState::Loading { .. }) {
                return Err(UnloadError::Loading);
            }
            if inner.active_leases > 0 {
                return Err(UnloadError::Busy);
            }
            cancel_reaper(&mut inner);
            inner.idle_unloaded = false;
            match std::mem::replace(&mut inner.state, LifecycleState::Unloaded) {
                LifecycleState::Ready(loaded) => Some(loaded),
                LifecycleState::Failed { .. } | LifecycleState::Unloaded => None,
                LifecycleState::Loading { .. } => unreachable!("checked Loading variant above"),
            }
        };

        // Release heavyweight model memory off the async runtime while holding switch_lock so
        // concurrent loads wait until RAM/VRAM is freed.
        if let Some(loaded) = unloaded {
            tokio::task::spawn_blocking(move || {
                let _switch = switch_guard;
                drop(loaded);
            })
            .await
            .map_err(|err| {
                UnloadError::Internal(format!("weights unload worker panicked: {err}"))
            })?;
        }
        Ok(())
    }
}

/// Aborts any pending idle reaper and advances the lifecycle generation counter.
fn cancel_reaper<T>(inner: &mut LifecycleInner<T>) {
    if let Some(reaper) = inner.reaper.take() {
        reaper.abort();
    }
    inner.generation = inner.generation.wrapping_add(1);
}

/// Commits the outcome of a blocking load into `Ready` (arming the idle timer when idle) or
/// `Failed`.
fn finish_loading<T: Send + Sync + 'static>(
    core: &Arc<LifecycleCore<T>>,
    weights_name: String,
    loaded: Result<T>,
) -> Result<String> {
    let mut inner = core.lock();
    cancel_reaper(&mut inner);
    inner.idle_unloaded = false;
    match loaded {
        Ok(weights) => {
            inner.state = LifecycleState::Ready(Arc::new(weights));
            if inner.active_leases == 0
                && let Some(timeout) = inner.idle_timeout
            {
                arm_reaper(core, &mut inner, timeout);
            }
            Ok(weights_name)
        }
        Err(err) => {
            inner.state = LifecycleState::Failed {
                weights_name,
                error: err.to_string(),
            };
            Err(err)
        }
    }
}

/// Decrements `active_leases` on [`ActivityGuard`] drop and arms the idle reaper when the final
/// lease completes while weights remain `Ready`.
fn release_lease<T: Send + Sync + 'static>(core: &Arc<LifecycleCore<T>>) {
    let mut inner = core.lock();
    inner.active_leases = inner.active_leases.saturating_sub(1);
    if inner.active_leases == 0
        && matches!(inner.state, LifecycleState::Ready(_))
        && let Some(timeout) = inner.idle_timeout
    {
        cancel_reaper(&mut inner);
        arm_reaper(core, &mut inner, timeout);
    }
}

/// Spawns a generation-checked idle reaper task that unloads `Ready` weights after `timeout` when
/// no leases or loads intervene.
fn arm_reaper<T: Send + Sync + 'static>(
    core: &Arc<LifecycleCore<T>>,
    inner: &mut LifecycleInner<T>,
    timeout: Duration,
) {
    let runtime = Handle::try_current().ok().or_else(|| inner.runtime.clone());
    let Some(runtime) = runtime else {
        return;
    };
    let expected_gen = inner.generation;
    let weak = Arc::downgrade(core);
    let handle = runtime.spawn(async move {
        tokio::time::sleep(timeout).await;
        let Some(core) = weak.upgrade() else {
            return;
        };
        let switch_guard = Arc::clone(&core.switch_lock).lock_owned().await;
        let unloaded = {
            let mut inner = core.lock();
            if inner.generation != expected_gen
                || inner.active_leases > 0
                || inner.idle_timeout.is_none()
            {
                return;
            }
            inner.reaper = None;
            match std::mem::replace(&mut inner.state, LifecycleState::Unloaded) {
                LifecycleState::Ready(loaded) => {
                    inner.generation = inner.generation.wrapping_add(1);
                    inner.idle_unloaded = true;
                    Some(loaded)
                }
                other => {
                    inner.state = other;
                    None
                }
            }
        };
        if let Some(loaded) = unloaded {
            let _ = tokio::task::spawn_blocking(move || {
                let _switch = switch_guard;
                drop(loaded);
            })
            .await;
        }
    });
    inner.reaper = Some(handle);
}

/// Panic-safety guard ensuring a panicking `spawn_blocking` load transitions `Loading` to `Failed`
/// rather than stranding the lifecycle in `Loading`.
struct LoadingRollback<T: Send + Sync + 'static> {
    core: Arc<LifecycleCore<T>>,
    weights_name: String,
    armed: bool,
}

impl<T: Send + Sync + 'static> LoadingRollback<T> {
    /// Creates an armed rollback guard for an in-flight load of `weights_name`.
    fn new(core: Arc<LifecycleCore<T>>, weights_name: String) -> Self {
        Self {
            core,
            weights_name,
            armed: true,
        }
    }

    /// Disarms rollback after [`finish_loading`] commits the normal outcome.
    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl<T: Send + Sync + 'static> Drop for LoadingRollback<T> {
    /// Records a `Failed` state if the load worker unwound before disarming.
    fn drop(&mut self) {
        if self.armed
            && let Ok(mut inner) = self.core.inner.lock()
        {
            cancel_reaper(&mut inner);
            inner.idle_unloaded = false;
            inner.state = LifecycleState::Failed {
                weights_name: self.weights_name.clone(),
                error: "weights load worker panicked".to_string(),
            };
        }
    }
}
