use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{
    Arc, Mutex, MutexGuard,
    atomic::{AtomicU64, Ordering},
};

use garde::Validate;
use hf_hub::HFClient;
use protocol::{
    DownloadHubWeightRequest, HubWeightFilesResponse, HubWeightSearchResponse, HubWeightSort,
    HubWeightVariant, WeightDownloadState, WeightRecord, WeightVariant, WeightsFormat,
    WeightsResponse,
};
use tokio::task::AbortHandle;
use xet_runtime::core::XetRuntime;

use crate::{
    catalog::{CatalogVariant, CatalogWeight, VariantEntry, model_group_id, model_group_key},
    download_job::{ActiveDownload, DownloadJob, DownloadJobState},
    downloader::run_download_task,
    error::WeightError,
    hub::{
        USER_AGENT, deterministic_weight_id, extract_quantization, fetch_hub_model_card,
        fetch_merged_repo_gguf_variants, group_gguf_entries, non_empty_trimmed, search_hub_models,
    },
    resolved::ResolvedWeights,
    resume::{has_valid_resume_sidecar, resumable_progress_for_files},
    xet::{resolve_auth_header, resolve_auth_token, shutdown_xet_runtime_async},
};

/// Domain manager owning the built-in GGUF catalog, custom Hugging Face GGUF downloads, and
/// shared Hugging Face Hub cache transfers.
pub struct WeightStore {
    cache_dir: PathBuf,
    endpoint: Option<String>,
    hf_home: Option<PathBuf>,
    catalog: Vec<CatalogWeight>,
    dynamic: Mutex<HashMap<String, VariantEntry>>,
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
        for (_, repo_dir) in cached_repo_dirs(&cache_dir) {
            cleanup_incomplete(&repo_dir, true);
        }
        let store = Self {
            cache_dir,
            endpoint: None,
            hf_home: None,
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

    /// Overrides the Hugging Face home directory used to resolve the saved `token` file (`None`
    /// resolves `HF_TOKEN`, `HUGGING_FACE_HUB_TOKEN`, `HF_TOKEN_PATH`, `$HF_HOME/token`, and
    /// `~/.cache/huggingface/token`).
    pub fn with_hf_home(mut self, hf_home: Option<PathBuf>) -> Self {
        self.hf_home = hf_home;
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
        let auth = self.auth_header();
        search_hub_models(&self.endpoint_base(), query, sort, limit, auth.as_deref()).await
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
        let primary_repo = non_empty_trimmed(repos.first().map(String::as_str))
            .map(str::to_string)
            .ok_or_else(|| {
                WeightError::InvalidInput("At least one repository must be specified.".to_string())
            })?;

        let auth = self.auth_header();
        let (merged_res, card) = futures::future::join(
            fetch_merged_repo_gguf_variants(&endpoint, repos, auth.as_deref()),
            fetch_hub_model_card(&endpoint, &primary_repo, base_repo, auth.as_deref()),
        )
        .await;
        let per_repo = merged_res?;

        // Merge variants across uploaders into one deduplicated precision list, preferring
        // already-downloaded or actively downloading local entries on precision collisions.
        let mut by_precision: HashMap<String, HubWeightVariant> = HashMap::new();
        {
            let jobs = self.lock_jobs();
            for (repo, grouped) in per_repo {
                for variant in grouped {
                    let weight_id = self
                        .find_catalog_by_repo_files(&repo, &variant.files)
                        .map(|entry| entry.id.clone())
                        .unwrap_or_else(|| {
                            deterministic_weight_id(&repo, &variant.files, &variant.quantization)
                        });
                    let download = self.download_state_for(
                        &jobs,
                        &weight_id,
                        &repo,
                        &variant.files,
                        variant.size_bytes,
                    );
                    let candidate = HubWeightVariant {
                        weight_id,
                        repo: repo.clone(),
                        quantization: variant.quantization,
                        files: variant.files,
                        size_bytes: variant.size_bytes,
                        download,
                    };
                    let key = candidate.quantization.to_ascii_uppercase();
                    if by_precision.get(&key).is_none_or(|existing| {
                        download_priority(&candidate.download)
                            > download_priority(&existing.download)
                    }) {
                        by_precision.insert(key, candidate);
                    }
                }
            }
        }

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

        let quantization = non_empty_trimmed(request.quantization.as_deref())
            .map(str::to_string)
            .unwrap_or_else(|| {
                request
                    .files
                    .first()
                    .map_or_else(|| "GGUF".to_string(), |f| extract_quantization(f))
            });
        let entry = VariantEntry::custom_gguf(
            request.repo.clone(),
            request.display_name.as_deref(),
            quantization,
            non_empty_trimmed(request.license.as_deref())
                .unwrap_or("")
                .to_string(),
            request.files.clone(),
            request.size_bytes,
        );
        let id = entry.variant.id.clone();
        self.lock_dynamic().insert(id.clone(), entry);

        if let Err(err) = self.start_download(&id) {
            // Roll back freshly registered non-cached entry if starting the job failed immediately.
            self.remove_dynamic_if_uncached(&id);
            return Err(err);
        }
        Ok(id)
    }

    /// Builds a [`WeightsResponse`] grouping built-in and custom variants by model, reflecting
    /// in-flight download jobs, files present in the shared Hugging Face cache without network
    /// requests, and which variant matches `active_weights_name`.
    ///
    /// # Panics
    /// Panics if internal store mutexes are poisoned.
    pub fn snapshot(&self, active_weights_name: &str) -> WeightsResponse {
        // Discover any newly cached custom GGUFs and clone dynamic entries before locking jobs.
        self.sync_cached_dynamic_entries();
        let mut custom: Vec<VariantEntry> = self.lock_dynamic().values().cloned().collect();
        custom.sort_by(|a, b| {
            a.model_name
                .cmp(&b.model_name)
                .then_with(|| a.variant.id.cmp(&b.variant.id))
        });

        let jobs = self.lock_jobs();
        let build_variant = |variant: &CatalogVariant, active_label: &str| WeightVariant {
            id: variant.id.clone(),
            quantization: variant.quantization.clone(),
            repo: variant.repo.clone(),
            files: variant.files.clone(),
            size_bytes: variant.size_bytes,
            download: self.download_state_for(
                &jobs,
                &variant.id,
                &variant.repo,
                &variant.files,
                variant.size_bytes,
            ),
            active: active_weights_name == active_label,
        };

        let mut weights: Vec<WeightRecord> = Vec::new();
        let mut group_index: HashMap<String, usize> = HashMap::new();

        for model in &self.catalog {
            let variants = model
                .variants
                .iter()
                .map(|variant| build_variant(variant, &model.active_label(variant)))
                .collect();
            let key = model_group_key(&model.name);
            group_index.insert(key, weights.len());
            weights.push(WeightRecord {
                id: model.id.clone(),
                name: model.name.clone(),
                format: model.format,
                parameters: model.parameters.clone(),
                license: model.license.clone(),
                variants,
            });
        }

        for entry in custom {
            let wire_variant = build_variant(&entry.variant, &entry.active_label);
            let key = model_group_key(&entry.model_name);
            if let Some(&idx) = group_index.get(&key) {
                if weights[idx].license.is_empty() && !entry.license.is_empty() {
                    weights[idx].license = entry.license;
                }
                weights[idx].variants.push(wire_variant);
            } else {
                group_index.insert(key, weights.len());
                weights.push(WeightRecord {
                    id: model_group_id(&entry.model_name),
                    name: entry.model_name,
                    format: entry.format,
                    parameters: String::new(),
                    license: entry.license,
                    variants: vec![wire_variant],
                });
            }
        }

        for model in &mut weights {
            model.variants.sort_by(|a, b| {
                a.size_bytes
                    .cmp(&b.size_bytes)
                    .then_with(|| a.quantization.cmp(&b.quantization))
                    .then_with(|| a.id.cmp(&b.id))
            });
        }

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
        // Validate the variant entry and register a new job generation (no-op if already cached or active).
        let entry = self.find_variant(weight_id)?;
        let variant = entry.variant;
        let Some(generation) = self.begin_download_job(&variant)? else {
            return Ok(());
        };

        // Construct the Hub client; roll back the registered job if client creation fails.
        let client = match self.build_hf_client() {
            Ok(client) => client,
            Err(err) => {
                self.lock_jobs().remove(&variant.id);
                return Err(err);
            }
        };

        // Spawn the background download task and attach its abort handle for cancellation.
        let store = Arc::clone(self);
        let variant_id = variant.id.clone();
        let join = tokio::spawn(async move {
            run_download_task(store, client, variant, generation).await;
        });
        self.attach_abort_handle(&variant_id, generation, join.abort_handle());
        Ok(())
    }

    /// Pauses any active download job for `weight_id`, terminating its sockets immediately while
    /// preserving `.incomplete` blobs and `.incomplete.resume` sidecars on disk so a later
    /// [`Self::start_download`] resumes from the last completed chunk.
    ///
    /// # Errors
    /// Returns [`WeightError::NotFound`] if `weight_id` is not in the catalog.
    ///
    /// # Panics
    /// Panics if the internal download jobs mutex is poisoned.
    pub fn pause_download(&self, weight_id: &str) -> Result<(), WeightError> {
        let _entry = self.find_variant(weight_id)?;
        let (abort, xet_runtime) = take_active_handles(&mut self.lock_jobs(), weight_id);
        stop_active_job(abort, xet_runtime);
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
        let entry = self.find_variant(weight_id)?;
        let repo_ids = self.entry_ids_for_repo(&entry.variant.repo);
        let (abort, xet_runtime, should_cleanup) = {
            let mut jobs = self.lock_jobs();
            let (abort, xet_runtime) = take_active_handles(&mut jobs, weight_id);
            (
                abort,
                xet_runtime,
                !has_active_download_for_ids(&jobs, &repo_ids),
            )
        };

        // Shut down the download's owned Xet runtime on a non-Tokio thread so every in-flight
        // Xet HTTP range socket terminates immediately without affecting sibling downloads.
        stop_active_job(abort, xet_runtime);
        // Only remove repo-level `.incomplete` blobs when no sibling entry from the same repo is active.
        if should_cleanup {
            cleanup_incomplete(&repo_cache_dir(&self.cache_dir, &entry.variant.repo), false);
        }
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
        let entry = self.find_variant(weight_id)?;
        if is_job_downloading(&self.lock_jobs(), weight_id) {
            return Err(WeightError::Conflict(
                "Wait for the download to finish before loading these weights.".to_string(),
            ));
        }
        let rev_dir = self
            .cached_snapshot_dir(&entry.variant.repo, &entry.variant.files)
            .ok_or_else(|| {
                WeightError::Conflict(
                    "Download these weights before loading them in chat.".to_string(),
                )
            })?;

        // Resolve the variant's cached `.gguf` checkpoint file inside the snapshot directory.
        let WeightsFormat::Gguf = entry.format;
        let filename = entry.variant.files.first().ok_or_else(|| {
            WeightError::Internal(format!(
                "Catalog variant `{}` has no GGUF file configured.",
                entry.variant.id
            ))
        })?;
        Ok(ResolvedWeights {
            name: entry.active_label,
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
        let entry = self.find_variant(weight_id)?;
        if active_weights_name == entry.active_label {
            return Err(WeightError::Conflict(
                "Cannot delete the weights currently loaded in chat.".to_string(),
            ));
        }
        {
            let mut jobs = self.lock_jobs();
            if is_job_downloading(&jobs, weight_id) {
                return Err(WeightError::Conflict(
                    "Cancel the active download before deleting these weights.".to_string(),
                ));
            }
            jobs.remove(weight_id);
        }

        // Remove cached snapshot pointers, unreferenced blobs, and leftover `.incomplete` files
        // when no sibling download in the same repo is active.
        for filename in &entry.variant.files {
            delete_cached_file(&self.cache_dir, &entry.variant.repo, filename)?;
        }
        self.cleanup_repo_incomplete_if_idle(&entry.variant.repo);
        self.lock_dynamic().remove(weight_id);
        Ok(())
    }

    /// Locks the tracked download jobs map (panics if poisoned).
    fn lock_jobs(&self) -> MutexGuard<'_, HashMap<String, DownloadJob>> {
        self.jobs.lock().expect("download jobs lock poisoned")
    }

    /// Locks the dynamically registered custom weights map (panics if poisoned).
    fn lock_dynamic(&self) -> MutexGuard<'_, HashMap<String, VariantEntry>> {
        self.dynamic.lock().expect("dynamic weights lock poisoned")
    }

    /// Builds an [`HFClient`] pinned to `self.cache_dir` and any configured custom Hub endpoint.
    ///
    /// # Errors
    /// Returns [`WeightError::Internal`] if the endpoint URL or HTTP client configuration is invalid.
    fn build_hf_client(&self) -> Result<HFClient, WeightError> {
        let mut builder = HFClient::builder()
            .cache_dir(&self.cache_dir)
            .user_agent(USER_AGENT);
        if let Some(token) = self
            .hf_home
            .as_deref()
            .and_then(|home| resolve_auth_token(Some(home)))
        {
            builder = builder.token(token);
        }
        if let Some(endpoint) = &self.endpoint {
            builder = builder.endpoint(endpoint).retry_max_attempts(0);
        }
        builder
            .build()
            .map_err(|err| WeightError::Internal(format!("Failed to build HF client: {err}")))
    }

    /// Looks up a built-in or dynamic variant entry by `weight_id`, refreshing local cache
    /// discovery once on miss so externally cached custom GGUFs still resolve.
    ///
    /// # Errors
    /// Returns [`WeightError::NotFound`] if `weight_id` is neither built-in nor discovered locally.
    fn find_variant(&self, weight_id: &str) -> Result<VariantEntry, WeightError> {
        for model in &self.catalog {
            if let Some(variant) = model.variants.iter().find(|v| v.id == weight_id) {
                return Ok(model.variant_entry(variant));
            }
        }
        if let Some(entry) = self.lock_dynamic().get(weight_id).cloned() {
            return Ok(entry);
        }
        self.sync_cached_dynamic_entries();
        self.lock_dynamic()
            .get(weight_id)
            .cloned()
            .ok_or_else(|| WeightError::NotFound(format!("Unknown weights `{weight_id}`")))
    }

    /// Finds a built-in catalog variant matching `(repo, files)`.
    fn find_catalog_by_repo_files(&self, repo: &str, files: &[String]) -> Option<&CatalogVariant> {
        catalog_variants(&self.catalog)
            .find(|variant| variant.repo == repo && variant.files == files)
    }

    /// Computes wire download state for one entry from tracked `jobs` or offline HF cache inspection.
    fn download_state_for(
        &self,
        jobs: &HashMap<String, DownloadJob>,
        weight_id: &str,
        repo: &str,
        files: &[String],
        expected_total: u64,
    ) -> WeightDownloadState {
        if let Some(job) = jobs.get(weight_id) {
            job.state.to_wire()
        } else if let Some(rev_dir) = self.cached_snapshot_dir(repo, files)
            && let Some(size_bytes) = cached_files_total_size(&rev_dir, files)
        {
            WeightDownloadState::Downloaded { size_bytes }
        } else if let Some((downloaded_bytes, total_bytes)) =
            self.resumable_progress(repo, files, expected_total)
        {
            WeightDownloadState::Paused {
                downloaded_bytes,
                total_bytes: Some(total_bytes),
            }
        } else {
            WeightDownloadState::NotDownloaded
        }
    }

    /// Returns `(downloaded_bytes, total_bytes)` when `repo` has valid resumable `.incomplete`
    /// blobs matching `files`, including any already-completed sibling shards for multi-part weights.
    fn resumable_progress(
        &self,
        repo: &str,
        files: &[String],
        expected_total: u64,
    ) -> Option<(u64, u64)> {
        let repo_dir = repo_cache_dir(&self.cache_dir, repo);
        let (mut downloaded, mut total) =
            resumable_progress_for_files(&repo_dir.join("blobs"), files)?;
        if files.len() > 1 {
            if let Some(rev_dir) = snapshot_revision_dirs(&repo_dir).into_iter().next() {
                for file in files {
                    if let Ok(meta) = std::fs::metadata(rev_dir.join(file))
                        && meta.is_file()
                    {
                        downloaded = downloaded.saturating_add(meta.len());
                        total = total.saturating_add(meta.len());
                    }
                }
            }
            total = total.max(expected_total);
        }
        Some((downloaded, total))
    }

    /// Collects all built-in and dynamic variant IDs belonging to `repo` without holding `jobs`.
    fn entry_ids_for_repo(&self, repo: &str) -> Vec<String> {
        let mut ids: Vec<String> = catalog_variants(&self.catalog)
            .filter(|variant| variant.repo == repo)
            .map(|variant| variant.id.clone())
            .collect();
        ids.extend(
            self.lock_dynamic()
                .values()
                .filter(|entry| entry.variant.repo == repo)
                .map(|entry| entry.variant.id.clone()),
        );
        ids
    }

    /// Removes a dynamic entry when its files are neither cached nor paused with resumable blobs.
    fn remove_dynamic_if_uncached(&self, weight_id: &str) {
        let entry = self.lock_dynamic().get(weight_id).cloned();
        if let Some(entry) = entry
            && self
                .cached_snapshot_dir(&entry.variant.repo, &entry.variant.files)
                .is_none()
            && self
                .resumable_progress(
                    &entry.variant.repo,
                    &entry.variant.files,
                    entry.variant.size_bytes,
                )
                .is_none()
        {
            self.lock_dynamic().remove(weight_id);
        }
    }

    /// Scans `self.cache_dir` for cached custom GGUF checkpoints outside `self.catalog` so
    /// downloaded Hugging Face weights persist across server restarts and startup auto-restore.
    fn sync_cached_dynamic_entries(&self) {
        let discovered = discover_cached_dynamic_entries(&self.cache_dir, &self.catalog);
        let active_job_ids: HashSet<String> = self.lock_jobs().keys().cloned().collect();

        let mut dynamic = self.lock_dynamic();
        // Prune stale custom entries deleted externally that have no tracked download job or paused blob.
        dynamic.retain(|id, entry| {
            active_job_ids.contains(id)
                || discovered.contains_key(id)
                || self
                    .cached_snapshot_dir(&entry.variant.repo, &entry.variant.files)
                    .is_some()
                || self
                    .resumable_progress(
                        &entry.variant.repo,
                        &entry.variant.files,
                        entry.variant.size_bytes,
                    )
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
        snapshot_revision_dirs(&repo_cache_dir(&self.cache_dir, repo))
            .into_iter()
            .find(|rev_dir| files.iter().all(|file| rev_dir.join(file).is_file()))
    }

    /// Registers a new download job generation for `entry` and ensures `cache_dir` exists,
    /// returning `Ok(None)` if already cached or downloading.
    ///
    /// # Errors
    /// Returns [`WeightError::Internal`] if creating `cache_dir` fails.
    ///
    /// # Panics
    /// Panics if the internal jobs mutex is poisoned.
    fn begin_download_job(&self, entry: &CatalogVariant) -> Result<Option<u64>, WeightError> {
        // Skip spawning a download when all required files already exist in the local HF cache.
        if self
            .cached_snapshot_dir(&entry.repo, &entry.files)
            .is_some()
        {
            return Ok(None);
        }

        // Deduplicate concurrent download requests for the same catalog ID.
        let mut jobs = self.lock_jobs();
        if is_job_downloading(&jobs, &entry.id) {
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
        let (initial_downloaded, initial_total) = self
            .resumable_progress(&entry.repo, &entry.files, entry.size_bytes)
            .map_or((0, Some(entry.size_bytes)), |(done, total)| {
                (done, Some(total))
            });
        jobs.insert(
            entry.id.clone(),
            DownloadJob {
                generation,
                state: DownloadJobState::Downloading(ActiveDownload {
                    downloaded_bytes: initial_downloaded,
                    total_bytes: initial_total,
                    bytes_per_sec: 0,
                    abort: None,
                    xet_runtime: None,
                }),
            },
        );
        Ok(Some(generation))
    }

    /// Returns the Hugging Face cache directory owned by this store.
    pub(crate) fn cache_dir(&self) -> &Path {
        &self.cache_dir
    }

    /// Returns the resolved `Bearer <token>` authorization header for Hub and Xet requests.
    pub(crate) fn auth_header(&self) -> Option<String> {
        resolve_auth_header(self.hf_home.as_deref())
    }

    /// Resolves the active Hugging Face Hub base URL (`self.endpoint` -> `HF_ENDPOINT` -> default).
    pub(crate) fn endpoint_base(&self) -> String {
        if let Some(endpoint) = &self.endpoint {
            return endpoint.clone();
        }
        std::env::var("HF_ENDPOINT")
            .ok()
            .as_deref()
            .and_then(|v| non_empty_trimmed(Some(v)))
            .unwrap_or("https://huggingface.co")
            .to_string()
    }

    /// Attaches an isolated per-job owned [`XetRuntime`] to `(weight_id, generation)` so
    /// [`Self::pause_download`] and [`Self::cancel_download`] can immediately tear down its
    /// sockets. Returns `false` (and tears down `runtime`) if the job was already stopped.
    pub(crate) fn attach_xet_runtime(
        &self,
        weight_id: &str,
        generation: u64,
        runtime: Arc<XetRuntime>,
    ) -> bool {
        let mut jobs = self.lock_jobs();
        if let Some(active) = active_job_mut(&mut jobs, weight_id, generation) {
            let previous = active.xet_runtime.replace(runtime);
            drop(jobs);
            if let Some(old) = previous {
                shutdown_xet_runtime_async(old, false);
            }
            true
        } else {
            drop(jobs);
            shutdown_xet_runtime_async(runtime, true);
            false
        }
    }

    /// Stores `abort_handle` on `(weight_id, generation)`, or immediately aborts if superseded.
    fn attach_abort_handle(&self, weight_id: &str, generation: u64, abort_handle: AbortHandle) {
        if let Some(active) = active_job_mut(&mut self.lock_jobs(), weight_id, generation) {
            active.abort = Some(abort_handle);
        } else {
            abort_handle.abort();
        }
    }

    /// Returns `true` when `(weight_id, generation)` is still the active downloading job.
    pub(crate) fn is_job_active(&self, weight_id: &str, generation: u64) -> bool {
        active_job_mut(&mut self.lock_jobs(), weight_id, generation).is_some()
    }

    /// Updates byte progress and transfer speed for `(weight_id, generation)`, ignoring stale jobs.
    pub(crate) fn update_progress(
        &self,
        weight_id: &str,
        generation: u64,
        downloaded: u64,
        total: Option<u64>,
        speed: u64,
    ) {
        if let Some(active) = active_job_mut(&mut self.lock_jobs(), weight_id, generation) {
            active.downloaded_bytes = downloaded;
            active.total_bytes = total;
            active.bytes_per_sec = speed;
        }
    }

    /// Finalizes `(weight_id, generation)`: removes the job on success, marks `Failed` on error,
    /// and cleans repo `.incomplete` blobs when no sibling download remains active.
    pub(crate) fn finish_download_job(
        &self,
        weight_id: &str,
        repo: &str,
        generation: u64,
        result: Result<(), String>,
    ) {
        // Update tracked job state under the lock, shut down any attached XetRuntime off-thread,
        // and clean stale unresumable `.incomplete` files only when idle.
        let repo_ids = self.entry_ids_for_repo(repo);
        let (should_cleanup, detached_runtime) = {
            let mut jobs = self.lock_jobs();
            let is_current = jobs
                .get(weight_id)
                .is_some_and(|job| job.generation == generation);
            match (is_current, result) {
                (true, Ok(())) => {
                    let detached = jobs.remove(weight_id).and_then(|job| match job.state {
                        DownloadJobState::Downloading(active) => active.xet_runtime,
                        DownloadJobState::Failed { .. } => None,
                    });
                    (false, detached)
                }
                (true, Err(message)) => {
                    let detached = jobs.get_mut(weight_id).and_then(|job| {
                        let prev =
                            std::mem::replace(&mut job.state, DownloadJobState::Failed { message });
                        match prev {
                            DownloadJobState::Downloading(active) => active.xet_runtime,
                            DownloadJobState::Failed { .. } => None,
                        }
                    });
                    (!has_active_download_for_ids(&jobs, &repo_ids), detached)
                }
                (false, _) => (!has_active_download_for_ids(&jobs, &repo_ids), None),
            }
        };

        if let Some(runtime) = detached_runtime {
            shutdown_xet_runtime_async(runtime, false);
        }
        if should_cleanup {
            cleanup_incomplete(&repo_cache_dir(&self.cache_dir, repo), true);
        }
    }

    /// Removes all `*.incomplete*` blob files for `repo` when no entry sharing `repo` is active.
    fn cleanup_repo_incomplete_if_idle(&self, repo: &str) {
        let repo_ids = self.entry_ids_for_repo(repo);
        if !has_active_download_for_ids(&self.lock_jobs(), &repo_ids) {
            cleanup_incomplete(&repo_cache_dir(&self.cache_dir, repo), false);
        }
    }
}

/// Removes `weight_id` from `jobs` and extracts its active abort handle and Xet runtime.
fn take_active_handles(
    jobs: &mut HashMap<String, DownloadJob>,
    weight_id: &str,
) -> (Option<AbortHandle>, Option<Arc<XetRuntime>>) {
    match jobs.remove(weight_id).map(|job| job.state) {
        Some(DownloadJobState::Downloading(active)) => (active.abort, active.xet_runtime),
        _ => (None, None),
    }
}

/// Immediately tears down an owned Xet runtime (off-thread) and aborts its Tokio task.
fn stop_active_job(abort: Option<AbortHandle>, xet_runtime: Option<Arc<XetRuntime>>) {
    if let Some(runtime) = xet_runtime {
        shutdown_xet_runtime_async(runtime, true);
    }
    if let Some(abort) = abort {
        abort.abort();
    }
}

/// Returns mutable access to the active download state matching `(weight_id, generation)`.
fn active_job_mut<'a>(
    jobs: &'a mut HashMap<String, DownloadJob>,
    weight_id: &str,
    generation: u64,
) -> Option<&'a mut ActiveDownload> {
    let job = jobs.get_mut(weight_id)?;
    (job.generation == generation)
        .then(|| job.state.as_downloading_mut())
        .flatten()
}

/// Returns `true` when `weight_id` has an active downloading job in `jobs`.
fn is_job_downloading(jobs: &HashMap<String, DownloadJob>, weight_id: &str) -> bool {
    jobs.get(weight_id)
        .is_some_and(|job| job.state.is_downloading())
}

/// Returns `true` when any entry ID in `ids` currently has an active download job in `jobs`.
fn has_active_download_for_ids(jobs: &HashMap<String, DownloadJob>, ids: &[String]) -> bool {
    ids.iter().any(|id| is_job_downloading(jobs, id))
}

/// Computes the total on-disk size in bytes across all `files` inside `rev_dir`, returning `None`
/// if any file is missing or unreadable.
fn cached_files_total_size(rev_dir: &Path, files: &[String]) -> Option<u64> {
    files.iter().try_fold(0u64, |total, file| {
        let meta = std::fs::metadata(rev_dir.join(file)).ok()?;
        meta.is_file().then(|| total.saturating_add(meta.len()))
    })
}

/// Computes the Hugging Face cache directory path (`<cache_dir>/models--<owner>--<name>`) for a
/// repository identifier.
pub(crate) fn repo_cache_dir(cache_dir: &Path, repo: &str) -> PathBuf {
    cache_dir.join(format!("models--{}", repo.replace('/', "--")))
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
        std::fs::remove_file(&pointer).map_err(|err| {
            WeightError::Internal(format!("Failed to delete cached weights: {err}"))
        })?;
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
    let mut stack = vec![snapshots_dir.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if std::fs::canonicalize(&path).is_ok_and(|resolved| resolved == target_blob) {
                return true;
            }
        }
    }
    false
}

/// Ranks download state priority when merging duplicate precisions across multiple Hugging Face
/// uploaders so already-downloaded, active, or paused local entries take precedence.
fn download_priority(state: &WeightDownloadState) -> u8 {
    match state {
        WeightDownloadState::Downloaded { .. } => 4,
        WeightDownloadState::Downloading { .. } => 3,
        WeightDownloadState::Paused { .. } => 2,
        WeightDownloadState::Failed { .. } => 1,
        WeightDownloadState::NotDownloaded => 0,
    }
}

/// Returns `(repo, repo_dir)` pairs for all valid `models--<owner>--<name>` folders in `cache_dir`.
fn cached_repo_dirs(cache_dir: &Path) -> Vec<(String, PathBuf)> {
    let Ok(entries) = std::fs::read_dir(cache_dir) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            let folder = path.is_dir().then(|| path.file_name()?.to_str())??;
            let (owner, name) = folder.strip_prefix("models--")?.split_once("--")?;
            let repo = (!owner.is_empty() && !name.is_empty() && !name.contains('/'))
                .then(|| format!("{owner}/{name}"))?;
            Some((repo, path))
        })
        .collect()
}

/// Iterates over every [`CatalogVariant`] across all models in `catalog`.
fn catalog_variants(catalog: &[CatalogWeight]) -> impl Iterator<Item = &CatalogVariant> {
    catalog.iter().flat_map(|model| model.variants.iter())
}

/// Scans `cache_dir/models--<owner>--<name>` directories for cached GGUF weights outside `catalog`
/// so custom Hugging Face downloads survive server restarts without external metadata files.
fn discover_cached_dynamic_entries(
    cache_dir: &Path,
    catalog: &[CatalogWeight],
) -> HashMap<String, VariantEntry> {
    let mut found = HashMap::new();
    for (repo, repo_path) in cached_repo_dirs(cache_dir) {
        let mut seen = HashMap::new();
        for rev_dir in snapshot_revision_dirs(&repo_path) {
            collect_ggufs_in_snapshot(&rev_dir, &rev_dir, &mut seen);
        }
        if seen.is_empty() {
            continue;
        }
        for grouped in group_gguf_entries(seen.into_iter().collect()) {
            if catalog_variants(catalog)
                .any(|variant| variant.repo == repo && variant.files == grouped.files)
            {
                continue;
            }
            let entry = VariantEntry::custom_gguf(
                repo.clone(),
                None,
                grouped.quantization,
                String::new(),
                grouped.files,
                grouped.size_bytes,
            );
            found.insert(entry.variant.id.clone(), entry);
        }
    }
    found
}

/// Returns cached snapshot revision directories for `repo_dir` with `refs/main` first.
fn snapshot_revision_dirs(repo_dir: &Path) -> Vec<PathBuf> {
    let mut rev_dirs = Vec::new();
    let snapshots_dir = repo_dir.join("snapshots");

    if let Ok(commit) = std::fs::read_to_string(repo_dir.join("refs").join("main")) {
        let commit = commit.trim();
        let main_dir = snapshots_dir.join(commit);
        if !commit.is_empty() && main_dir.is_dir() {
            rev_dirs.push(main_dir);
        }
    }
    if let Ok(entries) = std::fs::read_dir(&snapshots_dir) {
        for path in entries.flatten().map(|e| e.path()) {
            if path.is_dir() && !rev_dirs.contains(&path) {
                rev_dirs.push(path);
            }
        }
    }
    rev_dirs
}

/// Recursively collects `.gguf` files inside `dir`, storing normalized forward-slash paths relative
/// to `snapshot_root` into `seen` (first snapshot wins so `refs/main` takes priority).
fn collect_ggufs_in_snapshot(snapshot_root: &Path, dir: &Path, seen: &mut HashMap<String, u64>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for path in entries.flatten().map(|e| e.path()) {
        if path.symlink_metadata().is_ok_and(|m| m.is_dir()) {
            collect_ggufs_in_snapshot(snapshot_root, &path, seen);
        } else if let Ok(meta) = std::fs::metadata(&path)
            && meta.is_file()
            && let Ok(rel) = path.strip_prefix(snapshot_root)
        {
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
}

/// Removes `*.incomplete`, `*.incomplete.resume`, and `*.incomplete.resume.tmp` files inside
/// `repo_dir/blobs`, preserving valid resumable pairs when `preserve_resumable` is `true`.
fn cleanup_incomplete(repo_dir: &Path, preserve_resumable: bool) {
    let Ok(entries) = std::fs::read_dir(repo_dir.join("blobs")) else {
        return;
    };
    for path in entries.flatten().map(|e| e.path()) {
        let Some(name) = path.is_file().then(|| path.file_name()?.to_str()).flatten() else {
            continue;
        };
        let should_remove = if name.ends_with(".incomplete.resume.tmp") {
            true
        } else if let Some(incomplete_name) = name.strip_suffix(".resume")
            && incomplete_name.ends_with(".incomplete")
        {
            !preserve_resumable || !has_valid_resume_sidecar(&path.with_file_name(incomplete_name))
        } else if name.ends_with(".incomplete") {
            !preserve_resumable || !has_valid_resume_sidecar(&path)
        } else {
            false
        };
        if should_remove {
            let _ = std::fs::remove_file(&path);
        }
    }
}
