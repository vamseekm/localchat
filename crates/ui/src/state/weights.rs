use protocol::{WeightDownloadState, WeightRecord, WeightsResponse};

/// Target-independent state for the Hugging Face weights catalog and download progress.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct WeightsState {
    pub weights_dir: String,
    pub weights: Vec<WeightRecord>,
    pub loaded: bool,
    pub switching_weight_id: Option<String>,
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
                self.loaded = true;
                self.error = None;
            }
            Err(err) => {
                self.error = Some(err);
            }
        }
    }

    /// Returns `true` if at least one weights entry in the catalog is currently downloading.
    pub fn has_active_downloads(&self) -> bool {
        self.weights
            .iter()
            .any(|weight| matches!(weight.download, WeightDownloadState::Downloading { .. }))
    }

    /// Finds the display name and cached status for `weight_id` from the loaded catalog.
    pub fn describe_weight(&self, weight_id: &str) -> Option<(String, bool)> {
        self.weights.iter().find(|w| w.id == weight_id).map(|w| {
            let cached = matches!(w.download, WeightDownloadState::Downloaded { .. });
            (w.name.clone(), cached)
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
