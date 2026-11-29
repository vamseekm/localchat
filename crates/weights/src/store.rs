use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicU64, Ordering},
};

use hf_hub::HFClient;
use protocol::{WeightDownloadState, WeightRecord, WeightsFormat, WeightsResponse};
use tokio::task::AbortHandle;
use xet::xet_session::XetSession;

use crate::{
    catalog::CatalogWeight,
    download_job::{DownloadJob, DownloadJobState},
    downloader::run_download_task,
    error::WeightError,
    resolved::ResolvedWeights,
    xet::abort_xet_session_async,
};

/// Domain manager owning the GGUF and MLX weights catalog and shared Hugging Face Hub cache downloads.
pub struct WeightStore {
    cache_dir: PathBuf,
    endpoint: Option<String>,
    catalog: Vec<CatalogWeight>,
    jobs: Mutex<HashMap<String, DownloadJob>>,
    next_generation: AtomicU64,
}

impl Default for WeightStore {
    /// Creates a [`WeightStore`] backed by the shared Hugging Face Hub cache directory
    /// (`HF_HUB_CACHE`, then `HUGGINGFACE_HUB_CACHE`, then `$HF_HOME/hub`, then
    /// `~/.cache/huggingface/hub`) and [`CatalogWeight::defaults`].
    fn default() -> Self {
        Self::new(hf_hub::resolve_cache_dir(), CatalogWeight::defaults())
    }
}

impl WeightStore {
    /// Creates a [`WeightStore`] backed by the Hugging Face cache at `cache_dir` and `catalog`,
    /// removing any leftover `.incomplete` blob files from interrupted downloads.
    pub fn new(cache_dir: PathBuf, catalog: Vec<CatalogWeight>) -> Self {
        cleanup_all_incomplete_files(&cache_dir, &catalog);
        Self {
            cache_dir,
            endpoint: None,
            catalog,
            jobs: Mutex::new(HashMap::new()),
            next_generation: AtomicU64::new(1),
        }
    }

    /// Overrides the Hugging Face Hub base URL used for downloads (`None` uses `HF_ENDPOINT` or
    /// `https://huggingface.co`).
    pub fn with_endpoint(mut self, endpoint: Option<String>) -> Self {
        self.endpoint = endpoint;
        self
    }

    /// Builds a [`WeightsResponse`] reflecting in-flight download jobs, files present in the
    /// shared Hugging Face cache without making network requests, and which entry matches
    /// `active_weights_name`.
    ///
    /// # Panics
    /// Panics if the internal download jobs mutex is poisoned.
    pub fn snapshot(&self, active_weights_name: &str) -> WeightsResponse {
        // Combine in-flight download job state with offline local HF cache checks for every entry.
        let jobs = self.jobs.lock().expect("download jobs lock poisoned");
        let weights = self
            .catalog
            .iter()
            .map(|entry| {
                // Prefer active/failed job state over disk inspection while a job is tracked.
                let download = if let Some(job) = jobs.get(&entry.id) {
                    job.state.to_wire()
                } else if let Some(rev_dir) = self.cached_snapshot_dir(&entry.repo, &entry.files)
                    && let Some(size_bytes) = cached_files_total_size(&rev_dir, &entry.files)
                {
                    WeightDownloadState::Downloaded { size_bytes }
                } else {
                    WeightDownloadState::NotDownloaded
                };

                WeightRecord {
                    id: entry.id.clone(),
                    name: entry.name.clone(),
                    format: entry.format,
                    parameters: entry.parameters.clone(),
                    quantization: entry.quantization.clone(),
                    license: entry.license.clone(),
                    repo: entry.repo.clone(),
                    files: entry.files.clone(),
                    size_bytes: entry.size_bytes,
                    download,
                    active: active_weights_name == entry.name,
                }
            })
            .collect();

        WeightsResponse {
            weights_dir: self.cache_dir.display().to_string(),
            weights,
        }
    }

    /// Starts an asynchronous `hf-hub` (Xet-enabled) download into the shared cache for `weight_id`
    /// if it is not already cached or downloading.
    ///
    /// Returns `Ok(())` without spawning a duplicate task when the weights are already cached or
    /// actively downloading.
    ///
    /// # Errors
    /// Returns [`WeightError::NotFound`] if `weight_id` is not in the catalog, or
    /// [`WeightError::Internal`] if creating `cache_dir` or constructing [`HFClient`] fails.
    ///
    /// # Panics
    /// Panics if called outside a Tokio runtime or if internal job locks are poisoned.
    pub fn start_download(self: &Arc<Self>, weight_id: &str) -> Result<(), WeightError> {
        // Validate the catalog entry and register a new job generation (no-op if already cached or active).
        let entry = self.find_catalog(weight_id)?;
        let Some(generation) = self.begin_download_job(&entry)? else {
            return Ok(());
        };

        // Construct the Hub client; roll back the registered job if client creation fails.
        let client = match self.build_hf_client() {
            Ok(client) => client,
            Err(err) => {
                self.remove_job(&entry.id);
                return Err(err);
            }
        };

        // Spawn the background download task and attach its abort handle for cancellation.
        let store = Arc::clone(self);
        let entry_for_task = entry.clone();
        let join = tokio::spawn(async move {
            run_download_task(store, client, entry_for_task, generation).await;
        });
        self.attach_abort_handle(&entry.id, generation, join.abort_handle());
        Ok(())
    }

    /// Cancels any active download job for `weight_id` and removes incomplete temporary files for
    /// that repository to free disk space immediately.
    ///
    /// # Errors
    /// Returns [`WeightError::NotFound`] if `weight_id` is not in the catalog.
    ///
    /// # Panics
    /// Panics if the internal download jobs mutex is poisoned.
    pub fn cancel_download(&self, weight_id: &str) -> Result<(), WeightError> {
        let entry = self.find_catalog(weight_id)?;
        let (abort, xet_session, should_cleanup) = {
            let mut jobs = self.jobs.lock().expect("download jobs lock poisoned");
            let (abort, xet_session) = match jobs.remove(weight_id).map(|job| job.state) {
                Some(DownloadJobState::Downloading {
                    abort, xet_session, ..
                }) => (abort, xet_session),
                _ => (None, None),
            };
            let should_cleanup = !self.has_active_download_for_repo(&jobs, &entry.repo);
            (abort, xet_session, should_cleanup)
        };
        // Shut down the download's owned Xet runtime on a non-Tokio thread so every in-flight
        // Xet HTTP range socket terminates immediately without affecting sibling downloads.
        if let Some(session) = xet_session {
            abort_xet_session_async(session);
        }
        if let Some(abort) = abort {
            abort.abort();
        }
        // Only remove repo-level `.incomplete` blobs when no sibling entry from the same repo is
        // still actively downloading.
        if should_cleanup {
            cleanup_repo_incomplete_files(&self.cache_dir, &entry.repo);
        }
        Ok(())
    }

    /// Resolves the verified local cache location for `weight_id` before loading into inference:
    /// a single `.gguf` file path for [`WeightsFormat::Gguf`], or a complete snapshot directory
    /// for [`WeightsFormat::Mlx`].
    ///
    /// # Errors
    /// Returns [`WeightError::NotFound`] if `weight_id` is not in the catalog, or
    /// [`WeightError::Conflict`] if the weights are still downloading or not fully cached locally.
    ///
    /// # Panics
    /// Panics if the internal download jobs mutex is poisoned.
    pub fn resolve_loadable(&self, weight_id: &str) -> Result<ResolvedWeights, WeightError> {
        // Guard against unknown entries, in-flight downloads, and uncached checkpoints.
        let entry = self.find_catalog(weight_id)?;
        if self.is_downloading(weight_id) {
            return Err(WeightError::Conflict(
                "Wait for the download to finish before loading these weights.".to_string(),
            ));
        }
        let rev_dir = self
            .cached_snapshot_dir(&entry.repo, &entry.files)
            .ok_or_else(|| {
                WeightError::Conflict(
                    "Download these weights before loading them in chat.".to_string(),
                )
            })?;

        // Map GGUF entries to their single checkpoint file and MLX entries to the snapshot directory.
        let path = match entry.format {
            WeightsFormat::Gguf => {
                let filename = entry.files.first().ok_or_else(|| {
                    WeightError::Internal(format!(
                        "Catalog entry `{}` has no GGUF file configured.",
                        entry.id
                    ))
                })?;
                rev_dir.join(filename)
            }
            WeightsFormat::Mlx => rev_dir,
        };
        Ok(ResolvedWeights {
            name: entry.name,
            format: entry.format,
            path,
        })
    }

    /// Removes the cached snapshot pointer(s) for all files of `weight_id` from the shared Hugging
    /// Face cache and deletes any underlying blob that is no longer referenced by remaining snapshots.
    ///
    /// # Errors
    /// Returns [`WeightError::NotFound`] if `weight_id` is not in the catalog,
    /// [`WeightError::Conflict`] if `weight_id` matches `active_weights_name` or is actively
    /// downloading, or [`WeightError::Internal`] if deleting any cached pointer or blob fails.
    ///
    /// # Panics
    /// Panics if the internal download jobs mutex is poisoned.
    pub fn delete(&self, weight_id: &str, active_weights_name: &str) -> Result<(), WeightError> {
        // Block deletion when the weights are currently loaded in chat or actively downloading.
        let entry = self.find_catalog(weight_id)?;
        if active_weights_name == entry.name {
            return Err(WeightError::Conflict(
                "Cannot delete the weights currently loaded in chat.".to_string(),
            ));
        }
        self.remove_job_if_not_downloading(weight_id)?;

        // Remove cached snapshot pointers, unreferenced blobs, and leftover `.incomplete` files
        // when no sibling download in the same repo is active.
        for filename in &entry.files {
            delete_cached_file(&self.cache_dir, &entry.repo, filename)?;
        }
        self.cleanup_repo_incomplete_if_idle(&entry.repo);
        Ok(())
    }

    /// Builds an [`HFClient`] pinned to `self.cache_dir` and any configured custom Hub endpoint.
    ///
    /// # Errors
    /// Returns [`WeightError::Internal`] if the endpoint URL or HTTP client configuration is invalid.
    fn build_hf_client(&self) -> Result<HFClient, WeightError> {
        let mut builder = HFClient::builder()
            .cache_dir(&self.cache_dir)
            .user_agent("lchat/0.1");
        if let Some(endpoint) = &self.endpoint {
            builder = builder.endpoint(endpoint).retry_max_attempts(0);
        }
        builder
            .build()
            .map_err(|err| WeightError::Internal(format!("Failed to build HF client: {err}")))
    }

    /// Looks up a catalog entry by `weight_id`.
    ///
    /// # Errors
    /// Returns [`WeightError::NotFound`] if `weight_id` is not in the configured catalog.
    fn find_catalog(&self, weight_id: &str) -> Result<CatalogWeight, WeightError> {
        self.catalog
            .iter()
            .find(|entry| entry.id == weight_id)
            .cloned()
            .ok_or_else(|| WeightError::NotFound(format!("Unknown weights `{weight_id}`")))
    }

    /// Resolves a local Hugging Face snapshot revision directory containing every file in `files`
    /// without network access, checking `refs/main` first and falling back to any cached snapshot.
    fn cached_snapshot_dir(&self, repo: &str, files: &[String]) -> Option<PathBuf> {
        if files.is_empty() {
            return None;
        }
        // Check the commit pointed to by refs/main first to match standard HF Hub resolution.
        let repo_dir = repo_cache_dir(&self.cache_dir, repo);
        let ref_main = repo_dir.join("refs").join("main");
        if let Ok(commit) = std::fs::read_to_string(&ref_main) {
            let commit = commit.trim();
            if !commit.is_empty() {
                let rev_dir = repo_dir.join("snapshots").join(commit);
                if files.iter().all(|file| rev_dir.join(file).is_file()) {
                    return Some(rev_dir);
                }
            }
        }

        // Fall back to scanning any locally cached snapshot revision that contains all required files.
        let snapshots_dir = repo_dir.join("snapshots");
        let entries = std::fs::read_dir(&snapshots_dir).ok()?;
        for entry in entries.flatten() {
            let rev_dir = entry.path();
            if rev_dir.is_dir() && files.iter().all(|file| rev_dir.join(file).is_file()) {
                return Some(rev_dir);
            }
        }
        None
    }

    /// Returns `true` if `weight_id` currently has an active in-progress download job.
    ///
    /// # Panics
    /// Panics if the internal download jobs mutex is poisoned.
    fn is_downloading(&self, weight_id: &str) -> bool {
        self.jobs
            .lock()
            .expect("download jobs lock poisoned")
            .get(weight_id)
            .is_some_and(|job| job.state.is_downloading())
    }

    /// Registers a new download job generation for `entry` and ensures `cache_dir` exists.
    ///
    /// Returns `Ok(None)` without starting a duplicate job if all files are already cached or a
    /// download for `entry` is already running.
    ///
    /// # Errors
    /// Returns [`WeightError::Internal`] if creating `cache_dir` fails.
    ///
    /// # Panics
    /// Panics if the internal jobs mutex is poisoned.
    fn begin_download_job(&self, entry: &CatalogWeight) -> Result<Option<u64>, WeightError> {
        // Skip spawning a download when all required files already exist in the local HF cache.
        if self
            .cached_snapshot_dir(&entry.repo, &entry.files)
            .is_some()
        {
            return Ok(None);
        }

        // Deduplicate concurrent download requests for the same catalog ID.
        let mut jobs = self.jobs.lock().expect("download jobs lock poisoned");
        if jobs
            .get(&entry.id)
            .is_some_and(|existing| existing.state.is_downloading())
        {
            return Ok(None);
        }

        // Ensure the HF cache root exists before registering the in-flight job.
        std::fs::create_dir_all(&self.cache_dir).map_err(|err| {
            WeightError::Internal(format!(
                "Failed to create Hugging Face cache directory `{}`: {err}",
                self.cache_dir.display()
            ))
        })?;

        // Allocate a unique generation atomically so stale tasks cannot overwrite newer state.
        let generation = self.next_generation.fetch_add(1, Ordering::Relaxed);

        jobs.insert(
            entry.id.clone(),
            DownloadJob {
                generation,
                state: DownloadJobState::Downloading {
                    downloaded_bytes: 0,
                    total_bytes: Some(entry.size_bytes),
                    bytes_per_sec: 0,
                    abort: None,
                    xet_session: None,
                },
            },
        );
        Ok(Some(generation))
    }

    /// Returns the Hugging Face cache directory owned by this store.
    pub(crate) fn cache_dir(&self) -> &Path {
        &self.cache_dir
    }

    /// Resolves the active Hugging Face Hub base URL (`self.endpoint` -> `HF_ENDPOINT` -> default).
    pub(crate) fn endpoint_base(&self) -> String {
        if let Some(endpoint) = &self.endpoint {
            return endpoint.clone();
        }
        std::env::var("HF_ENDPOINT")
            .ok()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| "https://huggingface.co".to_string())
    }

    /// Attaches an isolated per-job owned [`XetSession`] to `(weight_id, generation)` so
    /// [`Self::cancel_download`] can immediately tear down its runtime and sockets. Returns
    /// `false` (and tears down `session`) if the job was already cancelled or superseded.
    pub(crate) fn attach_xet_session(
        &self,
        weight_id: &str,
        generation: u64,
        session: XetSession,
    ) -> bool {
        let mut jobs = self.jobs.lock().expect("download jobs lock poisoned");
        if let Some(job) = jobs.get_mut(weight_id)
            && job.generation == generation
            && let DownloadJobState::Downloading { xet_session, .. } = &mut job.state
        {
            *xet_session = Some(session);
            true
        } else {
            drop(jobs);
            abort_xet_session_async(session);
            false
        }
    }

    /// Stores `abort` on the active download job matching `(weight_id, generation)`, or immediately
    /// aborts the task if the job was already cancelled or superseded.
    ///
    /// # Panics
    /// Panics if the internal download jobs mutex is poisoned.
    fn attach_abort_handle(&self, weight_id: &str, generation: u64, abort_handle: AbortHandle) {
        let mut jobs = self.jobs.lock().expect("download jobs lock poisoned");
        if let Some(job) = jobs.get_mut(weight_id)
            && job.generation == generation
            && let DownloadJobState::Downloading { abort, .. } = &mut job.state
        {
            *abort = Some(abort_handle);
        } else {
            abort_handle.abort();
        }
    }

    /// Updates byte progress and transfer speed for the download job matching `(weight_id, generation)`,
    /// ignoring stale updates from cancelled or superseded tasks.
    ///
    /// # Panics
    /// Panics if the internal download jobs mutex is poisoned.
    pub(crate) fn update_progress(
        &self,
        weight_id: &str,
        generation: u64,
        downloaded: u64,
        total: Option<u64>,
        speed: u64,
    ) {
        let mut jobs = self.jobs.lock().expect("download jobs lock poisoned");
        if let Some(job) = jobs.get_mut(weight_id)
            && job.generation == generation
            && let DownloadJobState::Downloading {
                downloaded_bytes,
                total_bytes,
                bytes_per_sec,
                ..
            } = &mut job.state
        {
            *downloaded_bytes = downloaded;
            *total_bytes = total;
            *bytes_per_sec = speed;
        }
    }

    /// Finalizes a download task for `(weight_id, generation)`: removes the job on success, records
    /// a [`DownloadJobState::Failed`] state and cleans incomplete blobs on failure, or cleans
    /// incomplete blobs if the job was superseded.
    ///
    /// # Panics
    /// Panics if the internal download jobs mutex is poisoned.
    pub(crate) fn finish_download_job(
        &self,
        weight_id: &str,
        repo: &str,
        generation: u64,
        result: Result<(), String>,
    ) {
        // Update tracked job state under the lock, then clean `.incomplete` files only when no
        // sibling download in the same repo remains active.
        let should_cleanup = {
            let mut jobs = self.jobs.lock().expect("download jobs lock poisoned");
            let is_current = jobs
                .get(weight_id)
                .is_some_and(|job| job.generation == generation);
            if !is_current {
                !self.has_active_download_for_repo(&jobs, repo)
            } else {
                match result {
                    Ok(()) => {
                        jobs.remove(weight_id);
                        false
                    }
                    Err(message) => {
                        if let Some(job) = jobs.get_mut(weight_id) {
                            job.state = DownloadJobState::Failed { message };
                        }
                        !self.has_active_download_for_repo(&jobs, repo)
                    }
                }
            }
        };

        if should_cleanup {
            cleanup_repo_incomplete_files(&self.cache_dir, repo);
        }
    }

    /// Returns `true` when any catalog entry sharing `repo` has an active download in `jobs`.
    fn has_active_download_for_repo(&self, jobs: &HashMap<String, DownloadJob>, repo: &str) -> bool {
        self.catalog.iter().any(|entry| {
            entry.repo == repo
                && jobs
                    .get(&entry.id)
                    .is_some_and(|job| job.state.is_downloading())
        })
    }

    /// Removes leftover `*.incomplete` blob files for `repo` only when no catalog entry sharing
    /// `repo` currently has an active download job.
    fn cleanup_repo_incomplete_if_idle(&self, repo: &str) {
        let should_cleanup = {
            let jobs = self.jobs.lock().expect("download jobs lock poisoned");
            !self.has_active_download_for_repo(&jobs, repo)
        };
        if should_cleanup {
            cleanup_repo_incomplete_files(&self.cache_dir, repo);
        }
    }

    /// Removes and returns any tracked download job for `weight_id`.
    ///
    /// # Panics
    /// Panics if the internal download jobs mutex is poisoned.
    fn remove_job(&self, weight_id: &str) -> Option<DownloadJob> {
        self.jobs
            .lock()
            .expect("download jobs lock poisoned")
            .remove(weight_id)
    }

    /// Clears any non-active (for example, failed) job entry for `weight_id` prior to file deletion.
    ///
    /// # Errors
    /// Returns [`WeightError::Conflict`] if `weight_id` currently has a download in progress.
    ///
    /// # Panics
    /// Panics if the internal download jobs mutex is poisoned.
    fn remove_job_if_not_downloading(&self, weight_id: &str) -> Result<(), WeightError> {
        let mut jobs = self.jobs.lock().expect("download jobs lock poisoned");
        if jobs
            .get(weight_id)
            .is_some_and(|job| job.state.is_downloading())
        {
            return Err(WeightError::Conflict(
                "Cancel the active download before deleting these weights.".to_string(),
            ));
        }
        jobs.remove(weight_id);
        Ok(())
    }
}

/// Computes the total on-disk size in bytes across all `files` inside `rev_dir`, returning `None`
/// if any file is missing or unreadable.
fn cached_files_total_size(rev_dir: &Path, files: &[String]) -> Option<u64> {
    let mut total = 0u64;
    for file in files {
        let meta = std::fs::metadata(rev_dir.join(file)).ok()?;
        if !meta.is_file() {
            return None;
        }
        total = total.saturating_add(meta.len());
    }
    Some(total)
}

/// Computes the Hugging Face cache directory path (`<cache_dir>/models--<owner>--<name>`) for a
/// repository identifier.
pub(crate) fn repo_cache_dir(cache_dir: &Path, repo: &str) -> PathBuf {
    let folder = std::iter::once("models")
        .chain(repo.split('/'))
        .collect::<Vec<_>>()
        .join("--");
    cache_dir.join(folder)
}

/// Removes snapshot pointer files matching `filename` across cached revisions of `repo`, then
/// deletes any resolved blobs under `blobs/` that are no longer referenced by remaining snapshots.
///
/// # Errors
/// Returns [`WeightError::Internal`] if removing a snapshot pointer or unreferenced blob fails.
fn delete_cached_file(cache_dir: &Path, repo: &str, filename: &str) -> Result<(), WeightError> {
    let repo_dir = repo_cache_dir(cache_dir, repo);
    let snapshots_dir = repo_dir.join("snapshots");
    let Ok(revisions) = std::fs::read_dir(&snapshots_dir) else {
        return Ok(());
    };

    // Remove snapshot pointers across all cached revisions and collect any referenced blob paths.
    let blobs_dir = std::fs::canonicalize(repo_dir.join("blobs")).ok();
    let mut candidate_blobs = Vec::new();

    for rev_entry in revisions.flatten() {
        let pointer = rev_entry.path().join(filename);
        if pointer.symlink_metadata().is_err() {
            continue;
        }
        if let Ok(resolved) = std::fs::canonicalize(&pointer)
            && blobs_dir
                .as_ref()
                .is_some_and(|dir| resolved.starts_with(dir))
        {
            candidate_blobs.push(resolved);
        }
        std::fs::remove_file(&pointer)
            .map_err(|err| WeightError::Internal(format!("Failed to delete cached weights: {err}")))?;
    }

    // Delete underlying blobs only when no remaining snapshot revision still points to them.
    for blob in candidate_blobs {
        if !blob_is_referenced(&snapshots_dir, &blob) && blob.is_file() {
            std::fs::remove_file(&blob).map_err(|err| {
                WeightError::Internal(format!("Failed to delete cached weights blob: {err}"))
            })?;
        }
    }

    Ok(())
}

/// Returns `true` if any file remaining under `snapshots_dir` canonicalizes to `target_blob`.
fn blob_is_referenced(snapshots_dir: &Path, target_blob: &Path) -> bool {
    // Walk remaining snapshot revisions iteratively to check whether any symlink still targets blob.
    let mut stack = vec![snapshots_dir.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if let Ok(resolved) = std::fs::canonicalize(&path)
                && resolved == target_blob
            {
                return true;
            }
        }
    }
    false
}

/// Removes leftover `*.incomplete` temporary files for every repository in `catalog`.
fn cleanup_all_incomplete_files(cache_dir: &Path, catalog: &[CatalogWeight]) {
    for entry in catalog {
        cleanup_repo_incomplete_files(cache_dir, &entry.repo);
    }
}

/// Removes leftover `*.incomplete` blob files inside `repo`'s `blobs/` cache folder, silently
/// ignoring missing directories or per-file removal errors.
fn cleanup_repo_incomplete_files(cache_dir: &Path, repo: &str) {
    let blobs_dir = repo_cache_dir(cache_dir, repo).join("blobs");
    let Ok(entries) = std::fs::read_dir(blobs_dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_file()
            && path
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.ends_with(".incomplete"))
        {
            let _ = std::fs::remove_file(path);
        }
    }
}
