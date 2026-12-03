use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicU64, Ordering},
};

use garde::Validate;
use hf_hub::HFClient;
use protocol::{
    DownloadHubWeightRequest, HubWeightFilesResponse, HubWeightSearchResponse, HubWeightSort,
    HubWeightVariant, WeightDownloadState, WeightRecord, WeightsFormat, WeightsResponse,
};
use tokio::task::AbortHandle;
use xet::xet_session::XetSession;

use crate::{
    catalog::CatalogWeight,
    download_job::{DownloadJob, DownloadJobState},
    downloader::run_download_task,
    error::WeightError,
    hub::{
        custom_entry_display_name, deterministic_weight_id, extract_quantization,
        fetch_hub_model_card, fetch_merged_repo_gguf_variants, group_gguf_entries,
        search_hub_models,
    },
    resolved::ResolvedWeights,
    xet::abort_xet_session_async,
};

/// Domain manager owning the built-in GGUF catalog, custom Hugging Face GGUF downloads, and
/// shared Hugging Face Hub cache transfers.
pub struct WeightStore {
    cache_dir: PathBuf,
    endpoint: Option<String>,
    catalog: Vec<CatalogWeight>,
    dynamic: Mutex<HashMap<String, CatalogWeight>>,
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
    /// removing any leftover `.incomplete` blob files from interrupted downloads and discovering
    /// any custom GGUF checkpoints already cached locally.
    pub fn new(cache_dir: PathBuf, catalog: Vec<CatalogWeight>) -> Self {
        cleanup_all_incomplete_files(&cache_dir, &catalog);
        let store = Self {
            cache_dir,
            endpoint: None,
            catalog,
            dynamic: Mutex::new(HashMap::new()),
            jobs: Mutex::new(HashMap::new()),
            next_generation: AtomicU64::new(1),
        };
        store.sync_cached_dynamic_entries();
        store
    }

    /// Overrides the Hugging Face Hub base URL used for downloads and searches (`None` uses
    /// `HF_ENDPOINT` or `https://huggingface.co`).
    pub fn with_endpoint(mut self, endpoint: Option<String>) -> Self {
        self.endpoint = endpoint;
        self
    }

    /// Searches Hugging Face Hub for GGUF repositories matching `query`, grouping uploaders by
    /// model name and sorting according to `sort`.
    ///
    /// # Errors
    /// Returns [`WeightError::InvalidInput`] if `query` is blank, or [`WeightError::Upstream`]
    /// if Hugging Face Hub cannot be reached or returns an error status.
    pub async fn search_hub(
        &self,
        query: &str,
        sort: HubWeightSort,
        limit: usize,
    ) -> Result<HubWeightSearchResponse, WeightError> {
        let endpoint = self.endpoint_base();
        search_hub_models(&endpoint, query, sort, limit).await
    }

    /// Merges all loadable GGUF precision variants across `repos` (in priority order, deduplicating
    /// overlapping precision codes while preferring locally cached or downloading entries) and
    /// fetches the cleaned Hugging Face model card in parallel.
    ///
    /// # Errors
    /// Returns [`WeightError::InvalidInput`] for an empty or invalid repository list,
    /// [`WeightError::NotFound`] if repositories do not exist on Hugging Face, or
    /// [`WeightError::Upstream`] if all Hub requests fail or require authentication.
    pub async fn list_hub_variants(
        &self,
        repos: &[String],
        base_repo: Option<&str>,
    ) -> Result<HubWeightFilesResponse, WeightError> {
        let endpoint = self.endpoint_base();
        let primary_repo = repos
            .first()
            .map(|r| r.trim().to_string())
            .filter(|r| !r.is_empty())
            .ok_or_else(|| {
                WeightError::InvalidInput("At least one repository must be specified.".to_string())
            })?;

        let (merged_res, card) = futures::future::join(
            fetch_merged_repo_gguf_variants(&endpoint, repos),
            fetch_hub_model_card(&endpoint, &primary_repo, base_repo),
        )
        .await;
        let per_repo = merged_res?;

        // Merge variants across all uploaders into one deduplicated precision list, preferring
        // already-downloaded or actively downloading local entries on precision collisions.
        let jobs = self.jobs.lock().expect("download jobs lock poisoned");
        let mut by_precision: HashMap<String, HubWeightVariant> = HashMap::new();
        for (repo, grouped) in per_repo {
            for variant in grouped {
                let weight_id = self
                    .find_catalog_by_repo_files(&repo, &variant.files)
                    .map(|entry| entry.id.clone())
                    .unwrap_or_else(|| {
                        deterministic_weight_id(&repo, &variant.files, &variant.quantization)
                    });
                let download = self.download_state_for(&jobs, &weight_id, &repo, &variant.files);
                let candidate = HubWeightVariant {
                    weight_id,
                    repo: repo.clone(),
                    quantization: variant.quantization.clone(),
                    files: variant.files,
                    size_bytes: variant.size_bytes,
                    download,
                };
                let key = candidate.quantization.to_ascii_uppercase();
                match by_precision.get(&key) {
                    None => {
                        by_precision.insert(key, candidate);
                    }
                    Some(existing)
                        if download_priority(&candidate.download)
                            > download_priority(&existing.download) =>
                    {
                        by_precision.insert(key, candidate);
                    }
                    Some(_) => {}
                }
            }
        }
        drop(jobs);

        let mut variants: Vec<HubWeightVariant> = by_precision.into_values().collect();
        variants.sort_by(|a, b| {
            a.size_bytes
                .cmp(&b.size_bytes)
                .then_with(|| a.quantization.cmp(&b.quantization))
        });

        Ok(HubWeightFilesResponse {
            repo: primary_repo,
            variants,
            card,
        })
    }

    /// Registers a validated Hugging Face GGUF variant (or reuses an existing built-in entry) and
    /// starts its asynchronous Xet/HTTP download, returning its canonical weights ID.
    ///
    /// # Errors
    /// Returns [`WeightError::InvalidInput`] if `request` fails `garde` validation, or
    /// [`WeightError::Internal`] if cache directory or client setup fails.
    ///
    /// # Panics
    /// Panics if called outside a Tokio runtime or if internal store mutexes are poisoned.
    pub fn start_hub_download(
        self: &Arc<Self>,
        request: &DownloadHubWeightRequest,
    ) -> Result<String, WeightError> {
        request
            .validate()
            .map_err(|err| WeightError::InvalidInput(err.to_string()))?;

        // Reuse the canonical built-in entry when the selected repo and files match the starter catalog.
        if let Some(existing) = self.find_catalog_by_repo_files(&request.repo, &request.files) {
            let id = existing.id.clone();
            self.start_download(&id)?;
            return Ok(id);
        }

        let quantization = request
            .quantization
            .as_deref()
            .map(str::trim)
            .filter(|q| !q.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| {
                request
                    .files
                    .first()
                    .map(|f| extract_quantization(f))
                    .unwrap_or_else(|| "GGUF".to_string())
            });
        let id = deterministic_weight_id(&request.repo, &request.files, &quantization);
        let name =
            custom_entry_display_name(&request.repo, request.display_name.as_deref(), &quantization);
        let license = request
            .license
            .as_deref()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .unwrap_or("")
            .to_string();

        let entry = CatalogWeight {
            id: id.clone(),
            name,
            format: WeightsFormat::Gguf,
            parameters: String::new(),
            quantization,
            license,
            repo: request.repo.clone(),
            files: request.files.clone(),
            size_bytes: request.size_bytes,
        };
        {
            let mut dynamic = self.dynamic.lock().expect("dynamic weights lock poisoned");
            dynamic.insert(id.clone(), entry);
        }

        if let Err(err) = self.start_download(&id) {
            // Roll back freshly registered non-cached entry if starting the job failed immediately.
            self.remove_dynamic_if_uncached(&id);
            return Err(err);
        }
        Ok(id)
    }

    /// Builds a [`WeightsResponse`] reflecting in-flight download jobs, files present in the
    /// shared Hugging Face cache without making network requests, and which entry matches
    /// `active_weights_name`.
    ///
    /// # Panics
    /// Panics if the internal download jobs mutex is poisoned.
    pub fn snapshot(&self, active_weights_name: &str) -> WeightsResponse {
        // Discover any newly cached custom GGUFs and snapshot all entries before locking jobs.
        self.sync_cached_dynamic_entries();
        let entries = self.all_entries();

        // Combine in-flight download job state with offline local HF cache checks for every entry.
        let jobs = self.jobs.lock().expect("download jobs lock poisoned");
        let weights = entries
            .into_iter()
            .map(|entry| {
                let download =
                    self.download_state_for(&jobs, &entry.id, &entry.repo, &entry.files);

                WeightRecord {
                    id: entry.id,
                    name: entry.name.clone(),
                    format: entry.format,
                    parameters: entry.parameters,
                    quantization: entry.quantization,
                    license: entry.license,
                    repo: entry.repo,
                    files: entry.files,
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
        let repo_ids = self.entry_ids_for_repo(&entry.repo);
        let (abort, xet_session, should_cleanup) = {
            let mut jobs = self.jobs.lock().expect("download jobs lock poisoned");
            let (abort, xet_session) = match jobs.remove(weight_id).map(|job| job.state) {
                Some(DownloadJobState::Downloading {
                    abort, xet_session, ..
                }) => (abort, xet_session),
                _ => (None, None),
            };
            let should_cleanup = !has_active_download_for_ids(&jobs, &repo_ids);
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
        // Drop cancelled custom entries that are not cached so no stale NotDownloaded card lingers.
        self.remove_dynamic_if_uncached(weight_id);
        Ok(())
    }

    /// Resolves the verified local `.gguf` cache file path for `weight_id` before loading into
    /// inference.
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

        // Resolve the entry's cached `.gguf` checkpoint file inside the snapshot directory.
        let WeightsFormat::Gguf = entry.format;
        let filename = entry.files.first().ok_or_else(|| {
            WeightError::Internal(format!(
                "Catalog entry `{}` has no GGUF file configured.",
                entry.id
            ))
        })?;
        Ok(ResolvedWeights {
            name: entry.name,
            format: entry.format,
            path: rev_dir.join(filename),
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
        // Remove deleted custom entries from the dynamic registry so they vanish from snapshots.
        self.remove_dynamic_entry(weight_id);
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

    /// Looks up a built-in or dynamic weights entry by `weight_id`, refreshing local cache
    /// discovery once on miss so externally cached custom GGUFs still resolve.
    ///
    /// # Errors
    /// Returns [`WeightError::NotFound`] if `weight_id` is neither built-in nor discovered locally.
    fn find_catalog(&self, weight_id: &str) -> Result<CatalogWeight, WeightError> {
        if let Some(entry) = self.catalog.iter().find(|entry| entry.id == weight_id) {
            return Ok(entry.clone());
        }
        if let Some(entry) = self
            .dynamic
            .lock()
            .expect("dynamic weights lock poisoned")
            .get(weight_id)
            .cloned()
        {
            return Ok(entry);
        }
        self.sync_cached_dynamic_entries();
        self.dynamic
            .lock()
            .expect("dynamic weights lock poisoned")
            .get(weight_id)
            .cloned()
            .ok_or_else(|| WeightError::NotFound(format!("Unknown weights `{weight_id}`")))
    }

    /// Finds a built-in catalog entry matching `(repo, files)`.
    fn find_catalog_by_repo_files(&self, repo: &str, files: &[String]) -> Option<&CatalogWeight> {
        self.catalog
            .iter()
            .find(|entry| entry.repo == repo && entry.files == files)
    }

    /// Computes wire download state for one entry from tracked `jobs` or offline HF cache inspection.
    fn download_state_for(
        &self,
        jobs: &HashMap<String, DownloadJob>,
        weight_id: &str,
        repo: &str,
        files: &[String],
    ) -> WeightDownloadState {
        if let Some(job) = jobs.get(weight_id) {
            job.state.to_wire()
        } else if let Some(rev_dir) = self.cached_snapshot_dir(repo, files)
            && let Some(size_bytes) = cached_files_total_size(&rev_dir, files)
        {
            WeightDownloadState::Downloaded { size_bytes }
        } else {
            WeightDownloadState::NotDownloaded
        }
    }

    /// Returns all built-in catalog entries followed by sorted dynamic custom entries.
    fn all_entries(&self) -> Vec<CatalogWeight> {
        let mut entries = self.catalog.clone();
        let mut custom: Vec<CatalogWeight> = self
            .dynamic
            .lock()
            .expect("dynamic weights lock poisoned")
            .values()
            .cloned()
            .collect();
        custom.sort_by(|a, b| a.name.cmp(&b.name).then_with(|| a.id.cmp(&b.id)));
        entries.extend(custom);
        entries
    }

    /// Collects all built-in and dynamic entry IDs belonging to `repo` without holding `jobs`.
    fn entry_ids_for_repo(&self, repo: &str) -> Vec<String> {
        let mut ids: Vec<String> = self
            .catalog
            .iter()
            .filter(|entry| entry.repo == repo)
            .map(|entry| entry.id.clone())
            .collect();
        let dynamic = self.dynamic.lock().expect("dynamic weights lock poisoned");
        ids.extend(
            dynamic
                .values()
                .filter(|entry| entry.repo == repo)
                .map(|entry| entry.id.clone()),
        );
        ids
    }

    /// Removes `weight_id` from the dynamic registry when it is not a built-in catalog entry.
    fn remove_dynamic_entry(&self, weight_id: &str) {
        self.dynamic
            .lock()
            .expect("dynamic weights lock poisoned")
            .remove(weight_id);
    }

    /// Removes a dynamic entry when its files are not fully cached locally on disk.
    fn remove_dynamic_if_uncached(&self, weight_id: &str) {
        let entry = {
            self.dynamic
                .lock()
                .expect("dynamic weights lock poisoned")
                .get(weight_id)
                .cloned()
        };
        if let Some(entry) = entry
            && self
                .cached_snapshot_dir(&entry.repo, &entry.files)
                .is_none()
        {
            self.remove_dynamic_entry(weight_id);
        }
    }

    /// Scans `self.cache_dir` for cached custom GGUF checkpoints outside `self.catalog` so
    /// downloaded Hugging Face weights persist across server restarts and startup auto-restore.
    fn sync_cached_dynamic_entries(&self) {
        let discovered = discover_cached_dynamic_entries(&self.cache_dir, &self.catalog);
        let active_job_ids: HashSet<String> = self
            .jobs
            .lock()
            .expect("download jobs lock poisoned")
            .keys()
            .cloned()
            .collect();

        let mut dynamic = self.dynamic.lock().expect("dynamic weights lock poisoned");
        // Prune stale custom entries that were deleted externally and have no tracked download job.
        dynamic.retain(|id, entry| {
            active_job_ids.contains(id)
                || discovered.contains_key(id)
                || self
                    .cached_snapshot_dir(&entry.repo, &entry.files)
                    .is_some()
        });
        // Add newly discovered cached custom GGUFs without overwriting richer in-session metadata.
        for (id, entry) in discovered {
            dynamic.entry(id).or_insert(entry);
        }
    }

    /// Resolves a local Hugging Face snapshot revision directory containing every file in `files`
    /// without network access, checking `refs/main` first and falling back to any cached snapshot.
    fn cached_snapshot_dir(&self, repo: &str, files: &[String]) -> Option<PathBuf> {
        if files.is_empty() {
            return None;
        }
        let repo_dir = repo_cache_dir(&self.cache_dir, repo);
        snapshot_revision_dirs(&repo_dir)
            .into_iter()
            .find(|rev_dir| files.iter().all(|file| rev_dir.join(file).is_file()))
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
        let repo_ids = self.entry_ids_for_repo(repo);
        let should_cleanup = {
            let mut jobs = self.jobs.lock().expect("download jobs lock poisoned");
            let is_current = jobs
                .get(weight_id)
                .is_some_and(|job| job.generation == generation);
            if !is_current {
                !has_active_download_for_ids(&jobs, &repo_ids)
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
                        !has_active_download_for_ids(&jobs, &repo_ids)
                    }
                }
            }
        };

        if should_cleanup {
            cleanup_repo_incomplete_files(&self.cache_dir, repo);
        }
    }

    /// Removes leftover `*.incomplete` blob files for `repo` only when no entry sharing `repo`
    /// currently has an active download job.
    fn cleanup_repo_incomplete_if_idle(&self, repo: &str) {
        let repo_ids = self.entry_ids_for_repo(repo);
        let should_cleanup = {
            let jobs = self.jobs.lock().expect("download jobs lock poisoned");
            !has_active_download_for_ids(&jobs, &repo_ids)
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

/// Ranks download state priority when merging duplicate precisions across multiple Hugging Face
/// uploaders so already-downloaded or actively downloading local entries take precedence.
fn download_priority(state: &WeightDownloadState) -> u8 {
    match state {
        WeightDownloadState::Downloaded { .. } => 3,
        WeightDownloadState::Downloading { .. } => 2,
        WeightDownloadState::Failed { .. } => 1,
        WeightDownloadState::NotDownloaded => 0,
    }
}

/// Returns `true` when any entry ID in `ids` currently has an active download job in `jobs`.
fn has_active_download_for_ids(jobs: &HashMap<String, DownloadJob>, ids: &[String]) -> bool {
    ids.iter()
        .any(|id| jobs.get(id).is_some_and(|job| job.state.is_downloading()))
}

/// Scans `cache_dir/models--<owner>--<name>` directories for cached GGUF weights outside `catalog`
/// so custom Hugging Face downloads survive server restarts without external metadata files.
fn discover_cached_dynamic_entries(
    cache_dir: &Path,
    catalog: &[CatalogWeight],
) -> HashMap<String, CatalogWeight> {
    let mut found = HashMap::new();
    let Ok(repos) = std::fs::read_dir(cache_dir) else {
        return found;
    };

    for repo_entry in repos.flatten() {
        let repo_path = repo_entry.path();
        if !repo_path.is_dir() {
            continue;
        }
        let Some(folder_name) = repo_path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let Some(repo) = parse_cache_folder_repo(folder_name) else {
            continue;
        };

        let raw_files = collect_cached_repo_ggufs(&repo_path);
        if raw_files.is_empty() {
            continue;
        }

        for grouped in group_gguf_entries(raw_files) {
            if catalog
                .iter()
                .any(|entry| entry.repo == repo && entry.files == grouped.files)
            {
                continue;
            }
            let id = deterministic_weight_id(&repo, &grouped.files, &grouped.quantization);
            let name = custom_entry_display_name(&repo, None, &grouped.quantization);
            found.insert(
                id.clone(),
                CatalogWeight {
                    id,
                    name,
                    format: WeightsFormat::Gguf,
                    parameters: String::new(),
                    quantization: grouped.quantization,
                    license: String::new(),
                    repo: repo.clone(),
                    files: grouped.files,
                    size_bytes: grouped.size_bytes,
                },
            );
        }
    }

    found
}

/// Decodes a Hugging Face cache directory name (`models--<owner>--<name>`) back into `owner/name`.
fn parse_cache_folder_repo(folder: &str) -> Option<String> {
    let rest = folder.strip_prefix("models--")?;
    let (owner, name) = rest.split_once("--")?;
    if owner.is_empty() || name.is_empty() || name.contains('/') {
        return None;
    }
    Some(format!("{owner}/{name}"))
}

/// Returns cached snapshot revision directories for `repo_dir` with `refs/main` first.
fn snapshot_revision_dirs(repo_dir: &Path) -> Vec<PathBuf> {
    let mut rev_dirs = Vec::new();
    let snapshots_dir = repo_dir.join("snapshots");

    if let Ok(commit) = std::fs::read_to_string(repo_dir.join("refs").join("main")) {
        let commit = commit.trim();
        if !commit.is_empty() {
            let main_dir = snapshots_dir.join(commit);
            if main_dir.is_dir() {
                rev_dirs.push(main_dir);
            }
        }
    }

    if let Ok(entries) = std::fs::read_dir(&snapshots_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() && !rev_dirs.contains(&path) {
                rev_dirs.push(path);
            }
        }
    }

    rev_dirs
}

/// Collects cached `.gguf` relative paths and sizes from `repo_dir` (`refs/main` first, then any
/// cached snapshot revision) without following directories outside the snapshot root.
fn collect_cached_repo_ggufs(repo_dir: &Path) -> Vec<(String, u64)> {
    let mut seen: HashMap<String, u64> = HashMap::new();
    for rev_dir in snapshot_revision_dirs(repo_dir) {
        collect_ggufs_in_snapshot(&rev_dir, &rev_dir, &mut seen);
    }
    seen.into_iter().collect()
}

/// Recursively collects `.gguf` files inside `dir`, storing normalized forward-slash paths relative
/// to `snapshot_root` into `seen` (first snapshot wins so `refs/main` takes priority).
fn collect_ggufs_in_snapshot(snapshot_root: &Path, dir: &Path, seen: &mut HashMap<String, u64>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(sym_meta) = path.symlink_metadata() else {
            continue;
        };
        if sym_meta.is_dir() {
            collect_ggufs_in_snapshot(snapshot_root, &path, seen);
            continue;
        }
        let Ok(meta) = std::fs::metadata(&path) else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        let Ok(rel) = path.strip_prefix(snapshot_root) else {
            continue;
        };
        let rel_str = rel
            .components()
            .filter_map(|c| c.as_os_str().to_str())
            .collect::<Vec<_>>()
            .join("/");
        if rel_str.to_ascii_lowercase().ends_with(".gguf") {
            seen.entry(rel_str).or_insert(meta.len());
        }
    }
}

/// Removes leftover `*.incomplete` temporary files for every repository in `catalog` and any
/// cached `models--*` repository under `cache_dir`.
fn cleanup_all_incomplete_files(cache_dir: &Path, catalog: &[CatalogWeight]) {
    for entry in catalog {
        cleanup_repo_incomplete_files(cache_dir, &entry.repo);
    }
    let Ok(entries) = std::fs::read_dir(cache_dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir()
            && let Some(folder) = path.file_name().and_then(|n| n.to_str())
            && let Some(repo) = parse_cache_folder_repo(folder)
        {
            cleanup_repo_incomplete_files(cache_dir, &repo);
        }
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
