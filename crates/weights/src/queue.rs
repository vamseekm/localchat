//! Persisted FIFO download queue metadata stored alongside the Hugging Face cache so active and
//! queued downloads auto-resume in order after an app restart while respecting explicit pauses.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::catalog::VariantEntry;

const QUEUE_FILENAME: &str = ".localchat-download-queue.json";
const QUEUE_TMP_FILENAME: &str = ".localchat-download-queue.json.tmp";

/// One persisted active or queued download entry stored in FIFO execution order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct QueuedDownloadEntry {
    pub(crate) id: String,
    pub(crate) repo: String,
    pub(crate) files: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) display_name: Option<String>,
    pub(crate) quantization: String,
    pub(crate) size_bytes: u64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub(crate) license: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) is_vision: bool,
}

impl QueuedDownloadEntry {
    /// Captures the durable metadata for `entry` needed to reconstruct and auto-resume it on restart.
    pub(crate) fn from_variant(entry: &VariantEntry) -> Self {
        Self {
            id: entry.variant.id.clone(),
            repo: entry.variant.repo.clone(),
            files: entry.variant.files.clone(),
            display_name: (!entry.model_name.is_empty()).then(|| entry.model_name.clone()),
            quantization: entry.variant.quantization.clone(),
            size_bytes: entry.variant.size_bytes,
            license: entry.license.clone(),
            is_vision: entry.is_vision_sidecar,
        }
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct PersistedQueue {
    #[serde(default)]
    queue: Vec<QueuedDownloadEntry>,
}

/// Loads persisted FIFO download entries from `<cache_dir>/.localchat-download-queue.json`, returning
/// an empty list when the file is missing, unreadable, or invalid.
pub(crate) fn load_persisted_queue(cache_dir: &Path) -> Vec<QueuedDownloadEntry> {
    let Ok(raw) = std::fs::read_to_string(queue_path(cache_dir)) else {
        return Vec::new();
    };
    serde_json::from_str::<PersistedQueue>(&raw)
        .map(|parsed| parsed.queue)
        .unwrap_or_default()
}

/// Atomically persists `entries` to `<cache_dir>/.localchat-download-queue.json`, removing the file
/// completely when the queue is empty so idle caches stay clean.
pub(crate) fn save_persisted_queue(cache_dir: &Path, entries: &[QueuedDownloadEntry]) {
    let target = queue_path(cache_dir);
    let tmp = cache_dir.join(QUEUE_TMP_FILENAME);
    if entries.is_empty() {
        let _ = std::fs::remove_file(&target);
        let _ = std::fs::remove_file(&tmp);
        return;
    }
    if std::fs::create_dir_all(cache_dir).is_err() {
        return;
    }
    let payload = PersistedQueue {
        queue: entries.to_vec(),
    };
    let Ok(bytes) = serde_json::to_vec(&payload) else {
        return;
    };
    if std::fs::write(&tmp, bytes).is_ok() {
        let _ = std::fs::rename(&tmp, &target);
    }
}

/// Returns the persisted queue file path inside `cache_dir`.
fn queue_path(cache_dir: &Path) -> PathBuf {
    cache_dir.join(QUEUE_FILENAME)
}
