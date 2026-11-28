use std::collections::HashMap;

use protocol::{WeightDownloadState, WeightRecord, WeightsResponse};

use super::navigation::LoadStatus;

/// Display name and local cache readiness for one catalog weights entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WeightSummary {
    pub name: String,
    pub cached: bool,
}

/// Pending mutation currently in flight for a specific weights catalog entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WeightAction {
    Downloading,
    Cancelling,
    Deleting,
    Loading,
}

/// Target-independent state for the Hugging Face weights catalog and download progress.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct WeightsState {
    pub weights_dir: String,
    pub weights: Vec<WeightRecord>,
    pub load_status: LoadStatus,
    pending_actions: HashMap<String, WeightAction>,
    pub error: Option<String>,
}

impl WeightsState {
    /// Applies a `GET /api/weights` or mutation response to state, clearing `error` on success or
    /// storing the failure message in `error` while preserving any previously loaded list.
    pub fn apply_response(&mut self, result: Result<WeightsResponse, String>) {
        match result {
            Ok(resp) => {
                self.weights_dir = resp.weights_dir;
                self.weights = resp.weights;
                self.load_status = LoadStatus::Loaded;
                self.error = None;
            }
            Err(err) => {
                if self.load_status == LoadStatus::Loading {
                    self.load_status = LoadStatus::Failed;
                }
                self.error = Some(err);
            }
        }
    }

    /// Registers an in-flight `action` for `weight_id`, returning `false` when `weight_id` already
    /// has a pending mutation or when another engine load is already running.
    pub fn begin_action(&mut self, weight_id: &str, action: WeightAction) -> bool {
        if self.pending_actions.contains_key(weight_id) {
            return false;
        }
        if action == WeightAction::Loading && self.is_loading_any() {
            return false;
        }
        self.error = None;
        self.pending_actions.insert(weight_id.to_string(), action);
        true
    }

    /// Clears any pending mutation guard recorded for `weight_id`.
    pub fn finish_action(&mut self, weight_id: &str) {
        self.pending_actions.remove(weight_id);
    }

    /// Returns the currently pending [`WeightAction`] for `weight_id`, if any.
    pub fn pending_action(&self, weight_id: &str) -> Option<WeightAction> {
        self.pending_actions.get(weight_id).copied()
    }

    /// Returns `true` if any catalog weights entry currently has a `load` request in flight.
    pub fn is_loading_any(&self) -> bool {
        self.pending_actions
            .values()
            .any(|action| *action == WeightAction::Loading)
    }

    /// Returns `true` if at least one weights entry in the catalog is currently downloading.
    pub fn has_active_downloads(&self) -> bool {
        self.weights
            .iter()
            .any(|weight| matches!(weight.download, WeightDownloadState::Downloading { .. }))
    }

    /// Finds the display name and cached status for `weight_id` from the loaded catalog.
    pub fn describe_weight(&self, weight_id: &str) -> Option<WeightSummary> {
        self.weights.iter().find(|w| w.id == weight_id).map(|w| {
            let cached = matches!(w.download, WeightDownloadState::Downloaded { .. });
            WeightSummary {
                name: w.name.clone(),
                cached,
            }
        })
    }
}

/// Formats a byte count into a compact human-readable binary unit (`B`, `KB`, `MB`, or `GB`).
pub fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;

    let value = bytes as f64;
    if value >= GB {
        format!("{:.1} GB", value / GB)
    } else if value >= MB {
        format!("{:.0} MB", value / MB)
    } else if value >= KB {
        format!("{:.0} KB", value / KB)
    } else {
        format!("{bytes} B")
    }
}

/// Formats a transfer rate in bytes per second into a compact string (`B/s`, `KB/s`, or `MB/s`).
pub fn format_speed(bytes_per_sec: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;

    let value = bytes_per_sec as f64;
    if value >= MB {
        format!("{:.1} MB/s", value / MB)
    } else if value >= KB {
        format!("{:.0} KB/s", value / KB)
    } else {
        format!("{bytes_per_sec} B/s")
    }
}

/// Computes a clamped `[0.0, 1.0]` download progress ratio using `total_bytes` or `fallback_total`.
///
/// Returns `0.0` when the resolved total byte count is zero to avoid division by zero.
pub fn download_progress_ratio(
    downloaded_bytes: u64,
    total_bytes: Option<u64>,
    fallback_total: u64,
) -> f32 {
    let total = total_bytes.unwrap_or(fallback_total);
    if total == 0 {
        return 0.0;
    }
    (downloaded_bytes as f64 / total as f64).clamp(0.0, 1.0) as f32
}

/// Converts [`download_progress_ratio`] into a rounded integer percentage in `0..=100`.
pub fn download_progress_percent(
    downloaded_bytes: u64,
    total_bytes: Option<u64>,
    fallback_total: u64,
) -> u8 {
    (download_progress_ratio(downloaded_bytes, total_bytes, fallback_total) * 100.0).round() as u8
}
