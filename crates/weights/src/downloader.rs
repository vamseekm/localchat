use std::sync::Arc;
use std::time::Instant;

use hf_hub::{HFClient, split_id};

use crate::{
    catalog::CatalogWeight,
    progress::StoreProgress,
    store::{WeightStore, repo_cache_dir},
    xet::{ProbedFile, RemoteFileMeta, download_xet_batch, finalize_cached_blob, probe_files_metadata},
};

/// Background task that downloads all files for `entry` into the shared Hugging Face cache (using
/// high-performance batched `hf-xet` transfers when advertised, or `hf-hub` HTTP fallback) and
/// finalizes its job state in `store`.
pub(crate) async fn run_download_task(
    store: Arc<WeightStore>,
    client: HFClient,
    entry: CatalogWeight,
    generation: u64,
) {
    let result = download_entry(&store, &client, &entry, generation).await;
    store.finish_download_job(&entry.id, &entry.repo, generation, result);
}

/// Probes remote file metadata, reuses already-cached blobs, fetches non-Xet files through
/// `hf-hub`, and batches all Xet files into one concurrent high-performance `XetFileDownloadGroup`.
async fn download_entry(
    store: &Arc<WeightStore>,
    client: &HFClient,
    entry: &CatalogWeight,
    generation: u64,
) -> Result<(), String> {
    let started = Instant::now();
    let endpoint = store.endpoint_base();
    let probed = probe_files_metadata(&endpoint, &entry.repo, &entry.files).await?;

    // Partition files into cached blobs, batched Xet transfers, and standard HTTP downloads.
    let blobs_dir = repo_cache_dir(store.cache_dir(), &entry.repo).join("blobs");
    let mut completed_bytes = 0u64;
    let mut xet_files: Vec<RemoteFileMeta> = Vec::new();
    let mut http_files: Vec<String> = Vec::new();
    let mut total_expected = 0u64;

    for item in probed {
        match item {
            ProbedFile::Meta(meta) => {
                total_expected = total_expected.saturating_add(meta.file_size);
                let blob_path = blobs_dir.join(&meta.etag);
                if blob_path.is_file() {
                    // Reuse pre-existing blob immediately by refreshing its snapshot pointer.
                    finalize_cached_blob(
                        store.cache_dir(),
                        &entry.repo,
                        &meta.commit_hash,
                        &meta.filename,
                        &meta.etag,
                    )?;
                    let actual_len = std::fs::metadata(&blob_path)
                        .map(|m| m.len())
                        .unwrap_or(meta.file_size);
                    completed_bytes = completed_bytes.saturating_add(actual_len);
                } else if meta.xet_hash.is_some() {
                    xet_files.push(meta);
                } else {
                    http_files.push(meta.filename);
                }
            }
            ProbedFile::HttpFallback(filename) => {
                http_files.push(filename);
            }
        }
    }

    let total_bytes = if total_expected > 0 {
        total_expected
    } else {
        entry.size_bytes
    };
    if completed_bytes > 0 {
        store.update_progress(
            &entry.id,
            generation,
            completed_bytes,
            Some(total_bytes.max(completed_bytes)),
            0,
        );
    }

    // Download non-Xet files (small JSON/config files or plain HTTP mirrors) via `hf-hub`.
    let (owner, name) = split_id(&entry.repo);
    let is_single_file = entry.files.len() == 1;
    for filename in &http_files {
        let progress = StoreProgress::new(
            Arc::clone(store),
            entry.id.clone(),
            generation,
            is_single_file,
            completed_bytes,
            total_bytes,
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
        let file_bytes = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        completed_bytes = completed_bytes.saturating_add(file_bytes);
    }

    // Batch all Xet-backed checkpoint shards into one concurrent high-performance download group.
    if !xet_files.is_empty() {
        let batch_bytes = download_xet_batch(
            store,
            entry,
            generation,
            &xet_files,
            completed_bytes,
            total_bytes,
            started,
        )
        .await?;
        completed_bytes = completed_bytes.saturating_add(batch_bytes);
    }

    let _ = completed_bytes;
    Ok(())
}
