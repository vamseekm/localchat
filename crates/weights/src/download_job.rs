use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;

use protocol::WeightDownloadState;
use tokio::task::AbortHandle;
use xet_runtime::core::XetRuntime;

/// Mutable fields of an actively running download job inside [`crate::WeightStore`].
pub(crate) struct ActiveDownload {
    pub(crate) downloaded_bytes: u64,
    pub(crate) total_bytes: Option<u64>,
    pub(crate) bytes_per_sec: u64,
    pub(crate) abort: Option<AbortHandle>,
    pub(crate) xet_runtime: Option<Arc<XetRuntime>>,
}

/// Discriminated state of one tracked download job inside [`crate::WeightStore`].
pub(crate) enum DownloadJobState {
    Downloading(ActiveDownload),
    Failed { message: String },
}

impl DownloadJobState {
    /// Returns `true` when this job is actively downloading.
    pub(crate) fn is_downloading(&self) -> bool {
        matches!(self, Self::Downloading(_))
    }

    /// Returns a mutable reference to the active download fields when downloading.
    pub(crate) fn as_downloading_mut(&mut self) -> Option<&mut ActiveDownload> {
        match self {
            Self::Downloading(active) => Some(active),
            Self::Failed { .. } => None,
        }
    }

    /// Converts this internal job state into its wire [`WeightDownloadState`] representation.
    pub(crate) fn to_wire(&self) -> WeightDownloadState {
        match self {
            Self::Downloading(active) => WeightDownloadState::Downloading {
                downloaded_bytes: active.downloaded_bytes,
                total_bytes: active.total_bytes,
                bytes_per_sec: active.bytes_per_sec,
            },
            Self::Failed { message } => WeightDownloadState::Failed {
                message: message.clone(),
            },
        }
    }
}

/// Tracks one active or failed weights download generation inside [`crate::WeightStore`].
pub(crate) struct DownloadJob {
    pub(crate) generation: u64,
    pub(crate) state: DownloadJobState,
}

/// Single transition owner coordinating at most one active download and a FIFO waiting queue.
#[derive(Default)]
pub(crate) struct DownloadCoordinator {
    pub(crate) jobs: HashMap<String, DownloadJob>,
    pub(crate) queue: VecDeque<String>,
}

impl DownloadCoordinator {
    /// Returns the weight ID of the currently active download, if any.
    pub(crate) fn active_download_id(&self) -> Option<&str> {
        self.jobs
            .iter()
            .find_map(|(id, job)| job.state.is_downloading().then_some(id.as_str()))
    }

    /// Returns `true` when any weight is currently actively downloading.
    pub(crate) fn has_active_download(&self) -> bool {
        self.active_download_id().is_some()
    }

    /// Returns `true` when `weight_id` is currently actively downloading.
    pub(crate) fn is_downloading(&self, weight_id: &str) -> bool {
        self.jobs
            .get(weight_id)
            .is_some_and(|job| job.state.is_downloading())
    }

    /// Returns `true` when any weight ID in `ids` is currently actively downloading.
    pub(crate) fn has_active_download_for_ids(&self, ids: &[String]) -> bool {
        ids.iter().any(|id| self.is_downloading(id))
    }

    /// Returns the 1-based FIFO queue position of `weight_id`, or `None` if not queued.
    pub(crate) fn queue_position(&self, weight_id: &str) -> Option<usize> {
        self.queue
            .iter()
            .position(|queued| queued == weight_id)
            .map(|idx| idx + 1)
    }

    /// Returns `true` when `weight_id` is waiting in the FIFO download queue.
    pub(crate) fn is_queued(&self, weight_id: &str) -> bool {
        self.queue.iter().any(|queued| queued == weight_id)
    }

    /// Appends `weight_id` to the FIFO queue if not already present, clearing any prior `Failed`
    /// job state for `weight_id`.
    pub(crate) fn enqueue(&mut self, weight_id: String) -> bool {
        if self.is_queued(&weight_id) {
            return false;
        }
        if self
            .jobs
            .get(&weight_id)
            .is_some_and(|job| !job.state.is_downloading())
        {
            self.jobs.remove(&weight_id);
        }
        self.queue.push_back(weight_id);
        true
    }

    /// Removes `weight_id` from the FIFO queue, returning `true` if it was queued.
    pub(crate) fn remove_from_queue(&mut self, weight_id: &str) -> bool {
        let before = self.queue.len();
        self.queue.retain(|queued| queued != weight_id);
        self.queue.len() != before
    }

    /// Pops and returns the next waiting weight ID from the front of the FIFO queue.
    pub(crate) fn pop_next_queued(&mut self) -> Option<String> {
        self.queue.pop_front()
    }

    /// Returns all weight IDs tracked in active/failed `jobs` or waiting in `queue`.
    pub(crate) fn tracked_ids(&self) -> HashSet<String> {
        self.jobs.keys().chain(self.queue.iter()).cloned().collect()
    }

    /// Returns pending weight IDs in durable execution order: active download first (if any),
    /// followed by every waiting item in FIFO queue order.
    pub(crate) fn ordered_pending_ids(&self) -> Vec<String> {
        let mut ordered = Vec::with_capacity(self.queue.len() + 1);
        if let Some(active) = self.active_download_id() {
            ordered.push(active.to_string());
        }
        for queued in &self.queue {
            if !ordered.iter().any(|existing| existing == queued) {
                ordered.push(queued.clone());
            }
        }
        ordered
    }
}
