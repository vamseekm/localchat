use protocol::WeightDownloadState;
use tokio::task::AbortHandle;

/// Tracks one active or failed weights download generation inside [`crate::WeightStore`].
pub(crate) struct DownloadJob {
    pub(crate) generation: u64,
    pub(crate) state: WeightDownloadState,
    pub(crate) abort: Option<AbortHandle>,
}
