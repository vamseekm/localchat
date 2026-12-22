use std::sync::Arc;
use std::time::Instant;

use hf_hub::{HFClient, split_id};

use crate::{
    catalog::VariantEntry,
    progress::StoreProgress,
    store::{WeightStore, repo_cache_dir},
    xet::{
        ProbedFile, RemoteFileMeta, download_xet_batch, finalize_cached_blob, probe_files_metadata,
    },
};

/// Background task that downloads all files for `entry` into the shared Hugging Face cache (using
/// `xet-data` streaming transfers when advertised, or `hf-hub` HTTP fallback) and finalizes its
/// job state in `store`.
pub(crate) async fn run_download_task(
    store: Arc<WeightStore>,
    client: HFClient,
    entry: VariantEntry,
    generation: u64,
) {
    let result = download_entry(&store, &client, &entry, generation).await;
    store.finish_download_job(&entry.variant.id, &entry.variant.repo, generation, result);
}

/// Probes remote file metadata, reuses already-cached blobs, fetches non-Xet files through
/// `hf-hub`, and downloads Xet-backed files via `xet-data` [`FileDownloadSession`](xet_data::processing::FileDownloadSession).
async fn download_entry(
    store: &Arc<WeightStore>,
    client: &HFClient,
    entry: &VariantEntry,
    generation: u64,
) -> Result<(), String> {
    let variant = &entry.variant;
    let started = Instant::now();
    let auth = store.auth_header();
    let probed = probe_files_metadata(
        &store.endpoint_base(),
        &variant.repo,
        &variant.files,
        auth.as_deref(),
    )
    .await?;

    // Partition files into cached blobs, batched Xet transfers, and standard HTTP downloads.
    let blobs_dir = repo_cache_dir(store.cache_dir(), &variant.repo).join("blobs");
    let mut completed_bytes = 0u64;
    let mut total_expected = 0u64;
    let mut xet_files: Vec<RemoteFileMeta> = Vec::new();
    let mut http_files: Vec<String> = Vec::new();

    for item in probed {
        match item {
            ProbedFile::Meta(meta) => {
                total_expected = total_expected.saturating_add(meta.file_size);
                if blobs_dir.join(&meta.etag).is_file() {
                    let actual = finalize_cached_blob(store.cache_dir(), &variant.repo, &meta)?;
                    completed_bytes = completed_bytes.saturating_add(actual);
                } else if meta.xet_hash.is_some() {
                    xet_files.push(meta);
                } else {
                    http_files.push(meta.filename);
                }
            }
            ProbedFile::HttpFallback(filename) => http_files.push(filename),
        }
    }

    let total_bytes = if total_expected > 0 {
        total_expected
    } else {
        variant.size_bytes
    };
    if completed_bytes > 0 {
        store.update_progress(
            &variant.id,
            generation,
            completed_bytes,
            Some(total_bytes.max(completed_bytes)),
            0,
        );
    }

    // Download non-Xet files (small JSON/config files or plain HTTP mirrors) via `hf-hub`.
    let (owner, name) = split_id(&variant.repo);
    let is_single_file = variant.files.len() == 1;
    for filename in &http_files {
        let progress = StoreProgress::new(
            Arc::clone(store),
            variant.id.clone(),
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
        let file_bytes = std::fs::metadata(&path).map_or(0, |m| m.len());
        completed_bytes = completed_bytes.saturating_add(file_bytes);
    }

    // Download all Xet-backed checkpoint shards via `xet-data` with resume support.
    download_xet_batch(
        store,
        entry,
        generation,
        &xet_files,
        completed_bytes,
        total_bytes,
        started,
    )
    .await
}
