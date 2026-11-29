use protocol::WeightDownloadState;
use tokio::task::AbortHandle;
use xet::xet_session::XetSession;

/// Discriminated state of one tracked download job inside [`crate::WeightStore`].
pub(crate) enum DownloadJobState {
    Downloading {
        downloaded_bytes: u64,
        total_bytes: Option<u64>,
        bytes_per_sec: u64,
        abort: Option<AbortHandle>,
        xet_session: Option<XetSession>,
    },
    Failed {
        message: String,
    },
}

impl DownloadJobState {
    /// Returns `true` when this job is actively downloading.
    pub(crate) fn is_downloading(&self) -> bool {
        matches!(self, Self::Downloading { .. })
    }

    /// Converts this internal job state into its wire [`WeightDownloadState`] representation.
    pub(crate) fn to_wire(&self) -> WeightDownloadState {
        match self {
            Self::Downloading {
                downloaded_bytes,
                total_bytes,
                bytes_per_sec,
                ..
            } => WeightDownloadState::Downloading {
                downloaded_bytes: *downloaded_bytes,
                total_bytes: *total_bytes,
                bytes_per_sec: *bytes_per_sec,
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
