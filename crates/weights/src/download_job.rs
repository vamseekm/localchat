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
