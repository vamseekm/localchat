use std::sync::Arc;
use std::time::Instant;

use hf_hub::{HFClient, split_id};

use crate::{catalog::CatalogWeight, progress::StoreProgress, store::WeightStore};

/// Background task that downloads all files for `entry` into the shared Hugging Face cache via
/// `hf-hub` (using Xet when advertised by the Hub) and finalizes its job state in `store`.
pub(crate) async fn run_download_task(
    store: Arc<WeightStore>,
    client: HFClient,
    entry: CatalogWeight,
    generation: u64,
) {
    let result = download_via_hf_hub(&store, &client, &entry, generation).await;
    store.finish_download_job(&entry.id, &entry.repo, generation, result);
}

/// Executes cached file downloads for every file listed in `entry.files` through [`HFClient`]
/// with cumulative [`StoreProgress`] updates.
///
/// # Errors
/// Returns a human-readable error string if any Hub request, Xet transfer, or cache write fails.
async fn download_via_hf_hub(
    store: &Arc<WeightStore>,
    client: &HFClient,
    entry: &CatalogWeight,
    generation: u64,
) -> Result<(), String> {
    let (owner, name) = split_id(&entry.repo);
    let is_single_file = entry.files.len() == 1;
    let started = Instant::now();
    let mut completed_bytes: u64 = 0;

    // Download each checkpoint file in order while carrying cumulative completed bytes forward.
    for filename in &entry.files {
        let progress = StoreProgress::new(
            Arc::clone(store),
            entry.id.clone(),
            generation,
            is_single_file,
            completed_bytes,
            entry.size_bytes,
            started,
        );
        let path = client
            .model(owner, name)
            .download_file()
            .filename(filename)
            .progress(progress)
            .send()
            .await
            .map_err(|err| format!("Hugging Face download failed for `{filename}`: {err}"))?;
        // Advance cumulative byte offset from the actual downloaded file size on disk.
        let file_bytes = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        completed_bytes = completed_bytes.saturating_add(file_bytes);
    }

    Ok(())
}
