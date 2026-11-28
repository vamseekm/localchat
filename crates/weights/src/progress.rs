use std::sync::{
    Arc, Mutex,
    atomic::{AtomicU64, Ordering},
};
use std::time::Instant;

use hf_hub::progress::{DownloadEvent, FileStatus, ProgressEvent, ProgressHandler};

use crate::store::WeightStore;

/// Bridges `hf-hub` download progress events (both Xet aggregate batches and direct HTTP streams)
/// across one or more files into cumulative byte and speed updates inside [`WeightStore`].
pub(crate) struct StoreProgress {
    store: Arc<WeightStore>,
    weight_id: String,
    generation: u64,
    is_single_file: bool,
    base_bytes: u64,
    total_bytes: AtomicU64,
    started: Instant,
    last_emit: Mutex<Instant>,
}

impl StoreProgress {
    /// Creates a progress handler bound to one file within a `(weight_id, generation)` download
    /// job, offsetting reported bytes by `base_bytes` already completed in earlier files.
    pub(crate) fn new(
        store: Arc<WeightStore>,
        weight_id: String,
        generation: u64,
        is_single_file: bool,
        base_bytes: u64,
        total_bytes: u64,
        started: Instant,
    ) -> Self {
        Self {
            store,
            weight_id,
            generation,
            is_single_file,
            base_bytes,
            total_bytes: AtomicU64::new(total_bytes),
            started,
            last_emit: Mutex::new(Instant::now()),
        }
    }

    /// Computes transfer rate from `downloaded` bytes and elapsed time when `reported_rate` is absent.
    fn compute_speed(&self, downloaded: u64, reported_rate: Option<f64>) -> u64 {
        if let Some(rate) = reported_rate
            && rate.is_finite()
            && rate >= 0.0
        {
            return rate as u64;
        }
        let elapsed_secs = self.started.elapsed().as_secs_f64().max(0.001);
        (downloaded as f64 / elapsed_secs) as u64
    }

    /// Resolves the cumulative total byte count, updating the estimate from `reported_file_total`
    /// only for single-file entries so multi-file totals stay anchored to the full catalog size.
    fn resolve_total(&self, reported_file_total: u64) -> u64 {
        if self.is_single_file && reported_file_total > 0 {
            self.total_bytes.store(reported_file_total, Ordering::Relaxed);
            reported_file_total
        } else {
            self.total_bytes.load(Ordering::Relaxed)
        }
    }

    /// Pushes a throttled progress update into [`WeightStore`], emitting immediately on completion
    /// or once at least 100 ms have elapsed since the previous update.
    fn record_progress(
        &self,
        file_downloaded: u64,
        reported_file_total: u64,
        reported_rate: Option<f64>,
        force: bool,
    ) {
        // Compute cumulative byte totals across multi-file checkpoints.
        let downloaded = self.base_bytes.saturating_add(file_downloaded);
        let total = self.resolve_total(reported_file_total).max(downloaded);

        // Throttle store writes to at most once every 100 ms unless a boundary event forces emission.
        let should_emit = if force {
            if let Ok(mut last) = self.last_emit.lock() {
                *last = Instant::now();
            }
            true
        } else if let Ok(mut last) = self.last_emit.lock()
            && last.elapsed().as_millis() >= 100
        {
            *last = Instant::now();
            true
        } else {
            false
        };

        // Push the throttled progress snapshot into WeightStore.
        if should_emit {
            let speed = self.compute_speed(downloaded, reported_rate);
            self.store.update_progress(
                &self.weight_id,
                self.generation,
                downloaded,
                Some(total),
                speed,
            );
        }
    }
}

impl ProgressHandler for StoreProgress {
    /// Handles non-blocking [`DownloadEvent`] notifications emitted by `hf-hub` during Xet and
    /// HTTP downloads.
    fn on_progress(&self, event: &ProgressEvent) {
        let ProgressEvent::Download(dl) = event else {
            return;
        };
        match dl {
            DownloadEvent::Start { total_bytes, .. } => {
                self.record_progress(0, *total_bytes, Some(0.0), true);
            }
            DownloadEvent::AggregateProgress {
                bytes_completed,
                total_bytes,
                bytes_per_sec,
            } => {
                let done = *total_bytes > 0 && *bytes_completed >= *total_bytes;
                self.record_progress(*bytes_completed, *total_bytes, *bytes_per_sec, done);
            }
            DownloadEvent::Progress { files } => {
                if let Some(file) = files.last() {
                    let force = file.status == FileStatus::Complete
                        || (file.total_bytes > 0 && file.bytes_completed >= file.total_bytes);
                    self.record_progress(file.bytes_completed, file.total_bytes, None, force);
                }
            }
            DownloadEvent::Complete => {
                let total = self.total_bytes.load(Ordering::Relaxed);
                let remaining = total.saturating_sub(self.base_bytes);
                self.record_progress(remaining, total, None, true);
            }
        }
    }
}
