use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{
    Arc, Mutex, MutexGuard,
    atomic::{AtomicU64, Ordering},
};

use garde::Validate;
use hf_hub::HFClient;
use protocol::{
    CONTEXT_LENGTH_MAX, CONTEXT_LENGTH_MIN, DEFAULT_CONTEXT_LENGTH, DownloadHubVisionRequest,
    DownloadHubWeightRequest, HostMemory, HubAuxiliaryFile, HubAuxiliaryRole,
    HubWeightFilesResponse, HubWeightSearchResponse, HubWeightSort, HubWeightVariant, KvCacheQuant,
    LinkedLocalWeight, VisionSidecar, WeightDownloadState, WeightRecord, WeightSource,
    WeightVariant, WeightsFormat, WeightsResponse,
};
use tokio::task::AbortHandle;
use xet_runtime::core::XetRuntime;

use crate::{
    catalog::{CatalogVariant, CatalogWeight, VariantEntry, model_group_id, model_group_key},
    download_job::{ActiveDownload, DownloadCoordinator, DownloadJob, DownloadJobState},
    downloader::run_download_task,
    error::WeightError,
    hub::{
        USER_AGENT, classify_auxiliary_gguf, deterministic_vision_id, deterministic_weight_id,
        extract_quantization, fetch_hub_model_card, fetch_merged_repo_gguf_variants,
        non_empty_trimmed, parse_split_shard, partition_gguf_entries, search_hub_models,
        vision_precision_rank,
    },
    local::{InspectedLocalWeight, inspect_local_weight, live_local_mmproj_size, live_local_size},
    memory::{estimate_fit, probe_host_memory},
    queue::{QueuedDownloadEntry, load_persisted_queue, save_persisted_queue},
    resolved::ResolvedWeights,
    resume::{
        ResumeMap, cleanup_unmatched_incomplete, has_valid_resume_sidecar, list_resumable_maps,
        remove_resumable_for_files, resumable_progress_for_files,
    },
    xet::{resolve_auth_header, resolve_auth_token, shutdown_xet_runtime_async},
};

/// Domain manager owning the built-in GGUF catalog, custom Hugging Face GGUF downloads, FIFO
/// download queue, and shared Hugging Face Hub cache transfers.
pub struct WeightStore {
    cache_dir: PathBuf,
    endpoint: Option<String>,
    hf_home: Option<PathBuf>,
    host_memory: Option<HostMemory>,
    context_config: Mutex<(u32, KvCacheQuant)>,
    catalog: Vec<CatalogWeight>,
    dynamic: Mutex<HashMap<String, VariantEntry>>,
    vision_sidecars: Mutex<HashMap<String, VariantEntry>>,
    linked: Mutex<HashMap<String, LinkedLocalWeight>>,
    coordinator: Mutex<DownloadCoordinator>,
    queue_persist_lock: Mutex<()>,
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
    /// removing bare stale `.incomplete` blobs while preserving valid resumable pairs, discovering
    /// cached or paused custom GGUF checkpoints, and restoring any persisted download queue.
    pub fn new(cache_dir: PathBuf, catalog: Vec<CatalogWeight>) -> Self {
        for (_, repo_dir) in cached_repo_dirs(&cache_dir) {
            cleanup_incomplete(&repo_dir, true);
        }
        let store = Self {
            cache_dir,
            endpoint: None,
            hf_home: None,
            host_memory: probe_host_memory(),
            context_config: Mutex::new((DEFAULT_CONTEXT_LENGTH, KvCacheQuant::default())),
            catalog,
            dynamic: Mutex::new(HashMap::new()),
            vision_sidecars: Mutex::new(HashMap::new()),
            linked: Mutex::new(HashMap::new()),
            coordinator: Mutex::new(DownloadCoordinator::default()),
            queue_persist_lock: Mutex::new(()),
            next_generation: AtomicU64::new(1),
        };
        store.sync_cached_dynamic_entries();
        store.restore_persisted_queue();
        store
    }

    /// Starts the next persisted queued download after startup so active and queued downloads
    /// auto-resume in FIFO order across app restarts while leaving explicitly paused items paused.
    ///
    /// # Panics
    /// Panics if called outside a Tokio runtime or if internal store mutexes are poisoned.
    pub fn resume_queued_downloads(self: &Arc<Self>) {
        self.pump_queue();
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

    /// Overrides the detected host memory snapshot used to evaluate GGUF memory fit (`None` omits
    /// host memory ceilings and per-variant fit estimates).
    pub fn with_host_memory(mut self, host_memory: Option<HostMemory>) -> Self {
        self.host_memory = host_memory;
        self
    }

    /// Updates the configured context length and KV cache quantization used by memory-fit
    /// estimation in [`Self::snapshot`] and [`Self::list_hub_variants`].
    ///
    /// # Panics
    /// Panics if the internal context configuration mutex is poisoned.
    pub fn set_context_config(&self, context_length: u32, kv_cache_quant: KvCacheQuant) {
        let clamped = context_length.clamp(CONTEXT_LENGTH_MIN, CONTEXT_LENGTH_MAX);
        *self.lock_context_config() = (clamped, kv_cache_quant);
    }

    /// Validates and inspects a user-supplied local `.gguf` file (or split-shard set) and an
    /// optional local Vision (`mmproj`) `.gguf` file stored outside this store's Hugging Face
    /// cache directory.
    ///
    /// # Errors
    /// Returns [`WeightError::InvalidInput`], [`WeightError::NotFound`], [`WeightError::Conflict`],
    /// or [`WeightError::Internal`] when validation fails.
    pub fn inspect_local_weight(
        &self,
        raw_path: &str,
        raw_mmproj_path: Option<&str>,
    ) -> Result<InspectedLocalWeight, WeightError> {
        inspect_local_weight(&self.cache_dir, raw_path, raw_mmproj_path)
    }

    /// Replaces the in-memory linked local weights registry with `entries` hydrated from storage.
    ///
    /// # Panics
    /// Panics if the linked weights mutex is poisoned.
    pub fn load_linked_weights(&self, entries: Vec<LinkedLocalWeight>) {
        let mut linked = self.lock_linked();
        linked.clear();
        for entry in entries {
            linked.insert(entry.id.clone(), entry);
        }
    }

    /// Inserts or updates a persisted linked local weight in the in-memory registry.
    ///
    /// # Panics
    /// Panics if the linked weights mutex is poisoned.
    pub fn register_linked_weight(&self, entry: LinkedLocalWeight) {
        self.lock_linked().insert(entry.id.clone(), entry);
    }

    /// Returns a cloned [`LinkedLocalWeight`] if `weight_id` is registered as an external linked
    /// local file.
    ///
    /// # Panics
    /// Panics if the linked weights mutex is poisoned.
    pub fn linked_local(&self, weight_id: &str) -> Option<LinkedLocalWeight> {
        self.lock_linked().get(weight_id).cloned()
    }

    /// Removes `weight_id` from the linked local weights registry without ever touching user files
    /// on disk.
    ///
    /// # Errors
    /// Returns [`WeightError::NotFound`] if `weight_id` is not a linked local weight, or
    /// [`WeightError::Conflict`] if it matches `active_weights_name`.
    ///
    /// # Panics
    /// Panics if the linked weights mutex is poisoned.
    pub fn unlink_local(
        &self,
        weight_id: &str,
        active_weights_name: &str,
    ) -> Result<(), WeightError> {
        let mut linked = self.lock_linked();
        let Some(entry) = linked.get(weight_id) else {
            return Err(WeightError::NotFound(format!(
                "Unknown local weights `{weight_id}`"
            )));
        };
        if active_weights_name == entry.active_label {
            return Err(WeightError::Conflict(
                "Cannot unlink the weights currently loaded in chat.".to_string(),
            ));
        }
        linked.remove(weight_id);
        Ok(())
    }

    /// Searches or browses Hugging Face Hub for GGUF repositories matching `query` (or all GGUF
    /// repositories when `query` is blank), ordered according to `sort`.
    ///
    /// # Errors
    /// Returns [`WeightError::Upstream`] if Hugging Face Hub cannot be reached or returns an error.
    pub async fn search_hub(
        &self,
        query: &str,
        sort: HubWeightSort,
        limit: usize,
    ) -> Result<HubWeightSearchResponse, WeightError> {
        let auth = self.auth_header();
        search_hub_models(&self.endpoint_base(), query, sort, limit, auth.as_deref()).await
    }

    /// Lists all loadable GGUF precision variants and classified auxiliary sidecar files across
    /// `repos` (keyed by `(repo, files)` so distinct files never clobber one another) and fetches
    /// the cleaned Hugging Face model card in parallel.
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

        // Preserve every distinct `(repo, files)` entry without lossy precision-key clobbering.
        let mut seen_weights: HashSet<(String, Vec<String>)> = HashSet::new();
        let mut seen_aux: HashSet<(String, Vec<String>)> = HashSet::new();
        let mut variants: Vec<HubWeightVariant> = Vec::new();
        let mut auxiliary_files: Vec<HubAuxiliaryFile> = Vec::new();
        let card_params = card.as_ref().and_then(|c| c.parameters.as_deref());
        let card_ctx = card.as_ref().and_then(|c| c.context_length);
        let (configured_ctx, kv_quant) = *self.lock_context_config();
        {
            let coord = self.lock_coordinator();
            for (repo, partition) in per_repo {
                for variant in partition.weights {
                    if !seen_weights.insert((repo.clone(), variant.files.clone())) {
                        continue;
                    }
                    let weight_id = self
                        .find_catalog_by_repo_files(&repo, &variant.files)
                        .map(|entry| entry.id.clone())
                        .unwrap_or_else(|| {
                            deterministic_weight_id(&repo, &variant.files, &variant.quantization)
                        });
                    let download = self.download_state_for(
                        &coord,
                        &weight_id,
                        &repo,
                        &variant.files,
                        variant.size_bytes,
                    );
                    let fit = self.host_memory.as_ref().and_then(|host| {
                        estimate_fit(
                            host,
                            variant.size_bytes,
                            0,
                            &variant.quantization,
                            card_params,
                            card_ctx,
                            configured_ctx,
                            kv_quant,
                        )
                    });
                    variants.push(HubWeightVariant {
                        weight_id,
                        repo: repo.clone(),
                        quantization: variant.quantization,
                        files: variant.files,
                        size_bytes: variant.size_bytes,
                        download,
                        fit,
                    });
                }
                for mut aux in partition.auxiliary {
                    if seen_aux.insert((repo.clone(), aux.files.clone())) {
                        if aux.role == HubAuxiliaryRole::Vision {
                            let quant = aux.quantization.clone().unwrap_or_else(|| {
                                aux.files
                                    .first()
                                    .map_or_else(|| "GGUF".to_string(), |f| extract_quantization(f))
                            });
                            let vision_id = aux.weight_id.clone().unwrap_or_else(|| {
                                deterministic_vision_id(&repo, &aux.files, &quant)
                            });
                            let download = self.download_state_for(
                                &coord,
                                &vision_id,
                                &repo,
                                &aux.files,
                                aux.size_bytes,
                            );
                            aux.weight_id = Some(vision_id);
                            aux.quantization = Some(quant);
                            aux.download = Some(download);
                        }
                        auxiliary_files.push(aux);
                    }
                }
            }
        }

        variants.sort_by(|a, b| {
            a.size_bytes
                .cmp(&b.size_bytes)
                .then_with(|| a.quantization.cmp(&b.quantization))
                .then_with(|| a.repo.cmp(&b.repo))
                .then_with(|| a.files.cmp(&b.files))
        });
        auxiliary_files.sort_by(|a, b| {
            a.role
                .cmp(&b.role)
                .then_with(|| {
                    if a.role == HubAuxiliaryRole::Vision && b.role == HubAuxiliaryRole::Vision {
                        vision_precision_rank(a.quantization.as_deref().unwrap_or("")).cmp(
                            &vision_precision_rank(b.quantization.as_deref().unwrap_or("")),
                        )
                    } else {
                        std::cmp::Ordering::Equal
                    }
                })
                .then_with(|| a.size_bytes.cmp(&b.size_bytes))
                .then_with(|| a.path.cmp(&b.path))
        });

        Ok(HubWeightFilesResponse {
            repo: primary_repo,
            variants,
            auxiliary_files,
            card,
        })
    }

    /// Registers a validated Hugging Face GGUF variant (or reuses an existing built-in entry) and
    /// starts its asynchronous Xet/HTTP download, optionally queuing a repo-scoped Vision
    /// (`mmproj`) sidecar right behind it, returning the chat weight's canonical ID.
    ///
    /// # Errors
    /// Returns [`WeightError::InvalidInput`] if `request` fails `garde` validation or if optional
    /// `vision_files` are not valid Vision (`mmproj`) files, or [`WeightError::Internal`] if cache
    /// directory or client setup fails.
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

        // Validate optional Vision sidecar files upfront before mutating download state.
        if let Some(vision_files) = request.vision_files.as_deref() {
            validate_vision_files(vision_files)?;
        }

        // Reuse the canonical built-in entry when the selected repo and files match the starter catalog.
        let id = if let Some(existing) =
            self.find_catalog_by_repo_files(&request.repo, &request.files)
        {
            let id = existing.id.clone();
            self.start_download(&id)?;
            id
        } else {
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
            id
        };

        // Queue optional repo-scoped Vision sidecar directly behind the chat weight in FIFO order.
        if let Some(vision_files) = request.vision_files.as_ref() {
            let vision_req = DownloadHubVisionRequest {
                repo: request.repo.clone(),
                display_name: request.display_name.clone(),
                files: vision_files.clone(),
                size_bytes: request.vision_size_bytes.unwrap_or(0),
                quantization: request.vision_quantization.clone(),
            };
            let _ = self.start_hub_vision_download(&vision_req)?;
        }

        Ok(id)
    }

    /// Registers a validated repo-scoped Vision (`mmproj`) sidecar and starts or queues its
    /// asynchronous Xet/HTTP download, returning its deterministic `hf-mmproj--<slug>--<hash8>` ID.
    ///
    /// # Errors
    /// Returns [`WeightError::InvalidInput`] if `request` fails `garde` validation or references a
    /// non-Vision file, or [`WeightError::Internal`] if cache directory or client setup fails.
    ///
    /// # Panics
    /// Panics if called outside a Tokio runtime or if internal store mutexes are poisoned.
    pub fn start_hub_vision_download(
        self: &Arc<Self>,
        request: &DownloadHubVisionRequest,
    ) -> Result<String, WeightError> {
        request
            .validate()
            .map_err(|err| WeightError::InvalidInput(err.to_string()))?;
        validate_vision_files(&request.files)?;

        let quantization = non_empty_trimmed(request.quantization.as_deref())
            .map(str::to_string)
            .unwrap_or_else(|| {
                request
                    .files
                    .first()
                    .map_or_else(|| "GGUF".to_string(), |f| extract_quantization(f))
            });
        let entry = VariantEntry::vision_sidecar(
            request.repo.clone(),
            request.display_name.as_deref(),
            quantization,
            request.files.clone(),
            request.size_bytes,
        );
        let id = entry.variant.id.clone();
        self.lock_vision_sidecars().insert(id.clone(), entry);

        if let Err(err) = self.start_download(&id) {
            self.remove_dynamic_if_uncached(&id);
            return Err(err);
        }
        Ok(id)
    }

    /// Builds a [`WeightsResponse`] grouping built-in and custom variants by model, reflecting
    /// in-flight download jobs, files present in the shared Hugging Face cache without network
    /// requests, paired Vision (`mmproj`) sidecars, and which variant matches `active_weights_name`.
    ///
    /// # Panics
    /// Panics if internal store mutexes are poisoned.
    pub fn snapshot(&self, active_weights_name: &str) -> WeightsResponse {
        // Discover any newly cached custom GGUFs and Vision sidecars before locking coordinator.
        self.sync_cached_dynamic_entries();
        let mut custom: Vec<VariantEntry> = self.lock_dynamic().values().cloned().collect();
        custom.sort_by(|a, b| {
            a.model_name
                .cmp(&b.model_name)
                .then_with(|| a.variant.id.cmp(&b.variant.id))
        });
        let mut vision_entries: Vec<VariantEntry> =
            self.lock_vision_sidecars().values().cloned().collect();
        vision_entries.sort_by(|a, b| {
            a.model_name
                .cmp(&b.model_name)
                .then_with(|| {
                    vision_precision_rank(&a.variant.quantization)
                        .cmp(&vision_precision_rank(&b.variant.quantization))
                })
                .then_with(|| a.variant.id.cmp(&b.variant.id))
        });
        let mut linked_entries: Vec<LinkedLocalWeight> =
            self.lock_linked().values().cloned().collect();
        linked_entries.sort_by(|a, b| {
            a.created_at
                .cmp(&b.created_at)
                .then_with(|| a.id.cmp(&b.id))
        });

        let (configured_ctx, kv_quant) = *self.lock_context_config();
        let coord = self.lock_coordinator();

        // Build per-repo best cached Vision sidecar lookup (`F16 > BF16 > Q8_0 > F32`) and full
        // Vision sidecar wire list.
        let mut best_vision_by_repo: HashMap<String, (String, String, u64)> = HashMap::new();
        let mut vision_sidecars: Vec<VisionSidecar> = Vec::with_capacity(vision_entries.len());
        for entry in &vision_entries {
            let download = self.download_state_for(
                &coord,
                &entry.variant.id,
                &entry.variant.repo,
                &entry.variant.files,
                entry.variant.size_bytes,
            );
            if let WeightDownloadState::Downloaded { size_bytes } = download {
                let candidate = (
                    entry.variant.id.clone(),
                    entry.variant.quantization.clone(),
                    size_bytes,
                );
                best_vision_by_repo
                    .entry(entry.variant.repo.clone())
                    .and_modify(|existing| {
                        let new_key = (vision_precision_rank(&candidate.1), candidate.2);
                        let old_key = (vision_precision_rank(&existing.1), existing.2);
                        if new_key < old_key {
                            *existing = candidate.clone();
                        }
                    })
                    .or_insert(candidate);
            }
            let in_use = !active_weights_name.is_empty()
                && self.repo_matches_active_label(
                    &entry.variant.repo,
                    active_weights_name,
                    &custom,
                );
            let effective_size = match download {
                WeightDownloadState::Downloaded { size_bytes } => size_bytes,
                _ => entry.variant.size_bytes,
            };
            vision_sidecars.push(VisionSidecar {
                id: entry.variant.id.clone(),
                repo: entry.variant.repo.clone(),
                model_name: entry.model_name.clone(),
                quantization: entry.variant.quantization.clone(),
                files: entry.variant.files.clone(),
                size_bytes: effective_size,
                download,
                in_use,
            });
        }

        let build_variant =
            |variant: &CatalogVariant, active_label: &str, parameters: Option<&str>| {
                let download = self.download_state_for(
                    &coord,
                    &variant.id,
                    &variant.repo,
                    &variant.files,
                    variant.size_bytes,
                );
                let effective_size = match download {
                    WeightDownloadState::Downloaded { size_bytes } => size_bytes,
                    _ => variant.size_bytes,
                };
                let paired_vision = best_vision_by_repo.get(&variant.repo);
                let vision_bytes = paired_vision.map_or(0, |(_, _, size)| *size);
                let fit = self.host_memory.as_ref().and_then(|host| {
                    estimate_fit(
                        host,
                        effective_size,
                        vision_bytes,
                        &variant.quantization,
                        parameters,
                        None,
                        configured_ctx,
                        kv_quant,
                    )
                });
                WeightVariant {
                    id: variant.id.clone(),
                    quantization: variant.quantization.clone(),
                    repo: variant.repo.clone(),
                    files: variant.files.clone(),
                    size_bytes: variant.size_bytes,
                    download,
                    active: active_weights_name == active_label,
                    fit,
                    source: WeightSource::Hub,
                    local_path: None,
                    supports_vision: paired_vision.is_some(),
                    vision_size_bytes: paired_vision.map(|(_, _, size)| *size),
                    vision_quantization: paired_vision.map(|(_, quant, _)| quant.clone()),
                    vision_id: paired_vision.map(|(id, _, _)| id.clone()),
                    vision_path: None,
                    vision_missing: false,
                }
            };

        let mut weights: Vec<WeightRecord> = Vec::new();
        let mut group_index: HashMap<String, usize> = HashMap::new();

        for model in &self.catalog {
            let params = non_empty_trimmed(Some(model.parameters.as_str()));
            let variants = model
                .variants
                .iter()
                .map(|variant| build_variant(variant, &model.active_label(variant), params))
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
            let wire_variant = build_variant(&entry.variant, &entry.active_label, None);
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

        // Release coordinator lock before re-statting external linked local files on disk.
        drop(coord);
        for entry in linked_entries {
            let live_mmproj = live_local_mmproj_size(&entry);
            let has_linked_mmproj = entry.mmproj_path.is_some();
            let vision_missing = has_linked_mmproj && live_mmproj.is_none();
            let supports_vision = live_mmproj.is_some();
            let vision_bytes = live_mmproj.unwrap_or(0);
            let vision_quantization = entry.mmproj_path.as_deref().map(extract_quantization);
            let (download, fit) = match live_local_size(&entry) {
                Some(live_size) => {
                    let fit = self.host_memory.as_ref().and_then(|host| {
                        estimate_fit(
                            host,
                            live_size,
                            vision_bytes,
                            &entry.quantization,
                            None,
                            None,
                            configured_ctx,
                            kv_quant,
                        )
                    });
                    (
                        WeightDownloadState::Downloaded {
                            size_bytes: live_size,
                        },
                        fit,
                    )
                }
                None => (WeightDownloadState::Missing, None),
            };
            let wire_variant = WeightVariant {
                id: entry.id,
                quantization: entry.quantization,
                repo: String::new(),
                files: entry.files,
                size_bytes: entry.size_bytes,
                download,
                active: active_weights_name == entry.active_label,
                fit,
                source: WeightSource::Local,
                local_path: Some(entry.entry_path),
                supports_vision,
                vision_size_bytes: live_mmproj.or(entry.mmproj_size_bytes),
                vision_quantization,
                vision_id: None,
                vision_path: entry.mmproj_path,
                vision_missing,
            };
            let key = model_group_key(&entry.name);
            if let Some(&idx) = group_index.get(&key) {
                weights[idx].variants.push(wire_variant);
            } else {
                group_index.insert(key, weights.len());
                weights.push(WeightRecord {
                    id: model_group_id(&entry.name),
                    name: entry.name,
                    format: WeightsFormat::Gguf,
                    parameters: String::new(),
                    license: String::new(),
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
            host_memory: self.host_memory,
            weights,
            vision_sidecars,
        }
    }

    /// Starts an asynchronous `hf-hub` (Xet-enabled) download into the shared cache for `weight_id`,
    /// or appends it to the FIFO download queue when another download is already active.
    ///
    /// Returns `Ok(())` without duplicating work when the weights are already cached, downloading,
    /// or queued.
    ///
    /// # Errors
    /// Returns [`WeightError::NotFound`] if `weight_id` is not in the catalog, or
    /// [`WeightError::Internal`] if creating `cache_dir` or constructing [`HFClient`] fails.
    ///
    /// # Panics
    /// Panics if called outside a Tokio runtime or if internal store mutexes are poisoned.
    pub fn start_download(self: &Arc<Self>, weight_id: &str) -> Result<(), WeightError> {
        if self.linked_local(weight_id).is_some() {
            return Err(WeightError::Conflict(
                "Linked local files are stored on disk and cannot be downloaded.".to_string(),
            ));
        }
        let entry = self.find_variant(weight_id)?;
        let _ = self.spawn_or_enqueue(entry)?;
        Ok(())
    }

    /// Pauses an active download (promoting the next queued item) or removes a queued download
    /// from the FIFO queue while preserving any `.incomplete` + `.incomplete.resume` blobs on disk.
    ///
    /// # Errors
    /// Returns [`WeightError::NotFound`] if `weight_id` is not in the catalog.
    ///
    /// # Panics
    /// Panics if internal store mutexes are poisoned or if promoting a queued download is called
    /// outside a Tokio runtime.
    pub fn pause_download(self: &Arc<Self>, weight_id: &str) -> Result<(), WeightError> {
        if self.linked_local(weight_id).is_some() {
            return Err(WeightError::Conflict(
                "Linked local files do not have a download to pause.".to_string(),
            ));
        }
        let _entry = self.find_variant(weight_id)?;
        let (was_active, was_queued, abort, xet_runtime) = {
            let mut coord = self.lock_coordinator();
            let was_active = coord.is_downloading(weight_id);
            let (abort, xet_runtime) = take_active_handles(&mut coord.jobs, weight_id);
            let was_queued = coord.remove_from_queue(weight_id);
            (was_active, was_queued, abort, xet_runtime)
        };
        stop_active_job(abort, xet_runtime);
        if was_queued && !was_active {
            self.remove_dynamic_if_uncached(weight_id);
        }
        if was_active || was_queued {
            self.persist_queue();
        }
        if was_active {
            self.pump_queue();
        }
        Ok(())
    }

    /// Cancels an active or queued download for `weight_id`, removes its incomplete temporary
    /// files without clobbering sibling downloads, and promotes the next queued item if `weight_id`
    /// held the active slot.
    ///
    /// # Errors
    /// Returns [`WeightError::NotFound`] if `weight_id` is not in the catalog.
    ///
    /// # Panics
    /// Panics if internal store mutexes are poisoned or if promoting a queued download is called
    /// outside a Tokio runtime.
    pub fn cancel_download(self: &Arc<Self>, weight_id: &str) -> Result<(), WeightError> {
        if self.linked_local(weight_id).is_some() {
            return Err(WeightError::Conflict(
                "Linked local files do not have a download to cancel.".to_string(),
            ));
        }
        let entry = self.find_variant(weight_id)?;
        let repo_ids = self.entry_ids_for_repo(&entry.variant.repo);
        let (was_active, was_queued, abort, xet_runtime, should_cleanup) = {
            let mut coord = self.lock_coordinator();
            let was_active = coord.is_downloading(weight_id);
            let (abort, xet_runtime) = take_active_handles(&mut coord.jobs, weight_id);
            let was_queued = coord.remove_from_queue(weight_id);
            let should_cleanup = !coord.has_active_download_for_ids(&repo_ids);
            (was_active, was_queued, abort, xet_runtime, should_cleanup)
        };

        // Shut down the download's owned Xet runtime on a non-Tokio thread so every in-flight
        // Xet HTTP range socket terminates immediately without affecting sibling downloads.
        stop_active_job(abort, xet_runtime);
        // Remove this variant's resumable `.incomplete*` pairs unconditionally, and clean bare
        // or unnamed `.incomplete` files only when no sibling entry from the same repo is active.
        let blobs_dir = repo_cache_dir(&self.cache_dir, &entry.variant.repo).join("blobs");
        remove_resumable_for_files(&blobs_dir, &entry.variant.files);
        if should_cleanup {
            cleanup_unmatched_incomplete(&blobs_dir);
        }
        self.remove_dynamic_if_uncached(weight_id);
        if was_active || was_queued {
            self.persist_queue();
        }
        if was_active {
            self.pump_queue();
        }
        Ok(())
    }

    /// Resolves the verified local `.gguf` cache file path (and any paired Vision `mmproj` path)
    /// for `weight_id` before loading into inference.
    ///
    /// # Errors
    /// Returns [`WeightError::NotFound`] if `weight_id` is not in the catalog, or
    /// [`WeightError::Conflict`] if `weight_id` is a standalone Vision sidecar, or if the weights
    /// are downloading, queued, missing, or not fully cached locally.
    ///
    /// # Panics
    /// Panics if internal store mutexes are poisoned.
    pub fn resolve_loadable(&self, weight_id: &str) -> Result<ResolvedWeights, WeightError> {
        // Resolve externally linked local weights directly after verifying all shards and optional mmproj.
        if let Some(linked) = self.linked_local(weight_id) {
            if live_local_size(&linked).is_none() {
                return Err(WeightError::Conflict(
                    "This linked local file is missing from disk. Reconnect its drive or unlink it."
                        .to_string(),
                ));
            }
            let mmproj_path = if let Some(raw_mmproj) = linked.mmproj_path.as_ref() {
                if live_local_mmproj_size(&linked).is_none() {
                    return Err(WeightError::Conflict(
                        "This linked Vision file is missing from disk. Reconnect its drive or unlink and re-link the weights."
                            .to_string(),
                    ));
                }
                Some(PathBuf::from(raw_mmproj))
            } else {
                None
            };
            return Ok(ResolvedWeights {
                name: linked.active_label,
                format: WeightsFormat::Gguf,
                path: PathBuf::from(linked.entry_path),
                mmproj_path,
            });
        }

        // Guard against unknown entries, standalone Vision sidecars, in-flight downloads, and uncached checkpoints.
        let entry = self.find_variant(weight_id)?;
        if entry.is_vision_sidecar {
            return Err(WeightError::Conflict(
                "Vision sidecar files pair automatically with chat weights and cannot be loaded alone."
                    .to_string(),
            ));
        }
        {
            let coord = self.lock_coordinator();
            if coord.is_downloading(weight_id) || coord.is_queued(weight_id) {
                return Err(WeightError::Conflict(
                    "Wait for the download to finish before loading these weights.".to_string(),
                ));
            }
        }
        let rev_dir = self
            .cached_snapshot_dir(&entry.variant.repo, &entry.variant.files)
            .ok_or_else(|| {
                WeightError::Conflict(
                    "Download these weights before loading them in chat.".to_string(),
                )
            })?;

        // Resolve the variant's cached `.gguf` checkpoint file and auto-pair any cached repo Vision sidecar.
        let WeightsFormat::Gguf = entry.format;
        let filename = entry.variant.files.first().ok_or_else(|| {
            WeightError::Internal(format!(
                "Catalog variant `{}` has no GGUF file configured.",
                entry.variant.id
            ))
        })?;
        let mmproj_path = self.resolve_paired_hub_mmproj(&entry.variant.repo);
        Ok(ResolvedWeights {
            name: entry.active_label,
            format: entry.format,
            path: rev_dir.join(filename),
            mmproj_path,
        })
    }

    /// Removes the cached snapshot pointer(s) for all files of `weight_id` from the shared Hugging
    /// Face cache and deletes any underlying blob that is no longer referenced by remaining snapshots.
    ///
    /// Blocks deleting a repo-scoped Vision sidecar while any paired weight from that repository
    /// matches `active_weights_name`, and automatically removes orphaned Vision sidecars when
    /// deleting the last remaining chat weight in a repository.
    ///
    /// # Errors
    /// Returns [`WeightError::NotFound`] if `weight_id` is not in the catalog,
    /// [`WeightError::Conflict`] if `weight_id` (or its paired chat weight for a Vision sidecar)
    /// matches `active_weights_name` or is downloading or queued, or [`WeightError::Internal`] if
    /// deleting any cached pointer or blob fails.
    ///
    /// # Panics
    /// Panics if internal store mutexes are poisoned.
    pub fn delete(&self, weight_id: &str, active_weights_name: &str) -> Result<(), WeightError> {
        // Physically block cache deletion for externally linked local files; callers must unlink.
        if self.linked_local(weight_id).is_some() {
            return Err(WeightError::Conflict(
                "Linked local files must be unlinked without deleting files on disk.".to_string(),
            ));
        }

        // Block deletion when the entry (or a paired repo weight for a Vision sidecar) is active,
        // loading, downloading, or queued.
        let entry = self.find_variant(weight_id)?;
        if entry.is_vision_sidecar {
            let dynamic_snapshot: Vec<VariantEntry> =
                self.lock_dynamic().values().cloned().collect();
            if !active_weights_name.is_empty()
                && self.repo_matches_active_label(
                    &entry.variant.repo,
                    active_weights_name,
                    &dynamic_snapshot,
                )
            {
                return Err(WeightError::Conflict(
                    "Cannot delete Vision sidecar while paired weights are loaded or loading."
                        .to_string(),
                ));
            }
        } else if active_weights_name == entry.active_label {
            return Err(WeightError::Conflict(
                "Cannot delete the weights currently loaded in chat.".to_string(),
            ));
        }
        {
            let mut coord = self.lock_coordinator();
            if coord.is_downloading(weight_id) || coord.is_queued(weight_id) {
                return Err(WeightError::Conflict(
                    "Cancel the active or queued download before deleting these weights."
                        .to_string(),
                ));
            }
            coord.jobs.remove(weight_id);
        }

        // Remove cached snapshot pointers, unreferenced blobs, and leftover `.incomplete` files
        // belonging to this entry (plus unmatched bare blobs when no sibling download is active).
        for filename in &entry.variant.files {
            delete_cached_file(&self.cache_dir, &entry.variant.repo, filename)?;
        }
        self.cleanup_variant_incomplete(&entry.variant.repo, &entry.variant.files);
        if entry.is_vision_sidecar {
            self.lock_vision_sidecars().remove(weight_id);
        } else {
            self.lock_dynamic().remove(weight_id);
            self.cleanup_orphaned_repo_vision_sidecars(&entry.variant.repo)?;
        }
        Ok(())
    }

    /// Locks the download coordinator owning active/failed jobs and the FIFO queue (panics if poisoned).
    fn lock_coordinator(&self) -> MutexGuard<'_, DownloadCoordinator> {
        self.coordinator
            .lock()
            .expect("download coordinator lock poisoned")
    }

    /// Locks the dynamically registered custom weights map (panics if poisoned).
    fn lock_dynamic(&self) -> MutexGuard<'_, HashMap<String, VariantEntry>> {
        self.dynamic.lock().expect("dynamic weights lock poisoned")
    }

    /// Locks the repo-scoped Vision (`mmproj`) sidecar map (panics if poisoned).
    fn lock_vision_sidecars(&self) -> MutexGuard<'_, HashMap<String, VariantEntry>> {
        self.vision_sidecars
            .lock()
            .expect("vision sidecars lock poisoned")
    }

    /// Locks the externally linked local weights map (panics if poisoned).
    fn lock_linked(&self) -> MutexGuard<'_, HashMap<String, LinkedLocalWeight>> {
        self.linked
            .lock()
            .expect("linked local weights lock poisoned")
    }

    /// Locks the configured `(context_length, kv_cache_quant)` memory-fit tuple (panics if poisoned).
    fn lock_context_config(&self) -> MutexGuard<'_, (u32, KvCacheQuant)> {
        self.context_config
            .lock()
            .expect("context config lock poisoned")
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

    /// Looks up a built-in, dynamic chat weight, or Vision sidecar entry by `weight_id`,
    /// refreshing local cache discovery once on miss so externally cached files still resolve.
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
        if let Some(entry) = self.lock_vision_sidecars().get(weight_id).cloned() {
            return Ok(entry);
        }
        self.sync_cached_dynamic_entries();
        if let Some(entry) = self.lock_dynamic().get(weight_id).cloned() {
            return Ok(entry);
        }
        self.lock_vision_sidecars()
            .get(weight_id)
            .cloned()
            .ok_or_else(|| WeightError::NotFound(format!("Unknown weights `{weight_id}`")))
    }

    /// Returns `true` when any built-in or dynamic chat weight belonging to `repo` has an
    /// `active_label` matching `active_weights_name`.
    fn repo_matches_active_label(
        &self,
        repo: &str,
        active_weights_name: &str,
        dynamic_entries: &[VariantEntry],
    ) -> bool {
        if self.catalog.iter().any(|model| {
            model
                .variants
                .iter()
                .any(|v| v.repo == repo && model.active_label(v) == active_weights_name)
        }) {
            return true;
        }
        dynamic_entries
            .iter()
            .any(|entry| entry.variant.repo == repo && entry.active_label == active_weights_name)
    }

    /// Resolves the highest-priority cached Vision (`mmproj`) file path for `repo`
    /// (`F16 > BF16 > Q8_0 > F32`), refreshing disk discovery first so externally cached sidecars
    /// pair automatically without a restart.
    fn resolve_paired_hub_mmproj(&self, repo: &str) -> Option<PathBuf> {
        self.sync_cached_dynamic_entries();
        let candidates: Vec<VariantEntry> = self
            .lock_vision_sidecars()
            .values()
            .filter(|entry| entry.variant.repo == repo)
            .cloned()
            .collect();

        let mut cached: Vec<(u8, u64, PathBuf)> = Vec::new();
        for entry in candidates {
            if let Some(rev_dir) =
                self.cached_snapshot_dir(&entry.variant.repo, &entry.variant.files)
                && let Some(size) = cached_files_total_size(&rev_dir, &entry.variant.files)
                && let Some(first) = entry.variant.files.first()
            {
                cached.push((
                    vision_precision_rank(&entry.variant.quantization),
                    size,
                    rev_dir.join(first),
                ));
            }
        }
        cached.sort_by(|a, b| {
            a.0.cmp(&b.0)
                .then_with(|| a.1.cmp(&b.1))
                .then_with(|| a.2.cmp(&b.2))
        });
        cached.into_iter().next().map(|(_, _, path)| path)
    }

    /// Removes orphaned repo-scoped Vision sidecars when no chat weight in `repo` remains cached,
    /// downloading, queued, or paused.
    fn cleanup_orphaned_repo_vision_sidecars(&self, repo: &str) -> Result<(), WeightError> {
        self.sync_cached_dynamic_entries();

        // Collect every chat weight candidate belonging to `repo` across built-in and dynamic maps.
        let mut repo_chat_weights: Vec<(String, Vec<String>, u64)> =
            catalog_variants(&self.catalog)
                .filter(|v| v.repo == repo)
                .map(|v| (v.id.clone(), v.files.clone(), v.size_bytes))
                .collect();
        repo_chat_weights.extend(
            self.lock_dynamic()
                .values()
                .filter(|entry| entry.variant.repo == repo)
                .map(|entry| {
                    (
                        entry.variant.id.clone(),
                        entry.variant.files.clone(),
                        entry.variant.size_bytes,
                    )
                }),
        );

        let has_remaining_chat_weight = {
            let coord = self.lock_coordinator();
            repo_chat_weights.iter().any(|(id, files, size)| {
                coord.is_downloading(id)
                    || coord.is_queued(id)
                    || self.cached_snapshot_dir(repo, files).is_some()
                    || self.resumable_progress(repo, files, *size).is_some()
            })
        };
        if has_remaining_chat_weight {
            return Ok(());
        }

        let orphans: Vec<VariantEntry> = self
            .lock_vision_sidecars()
            .values()
            .filter(|entry| entry.variant.repo == repo)
            .cloned()
            .collect();
        for orphan in orphans {
            {
                let mut coord = self.lock_coordinator();
                if coord.is_downloading(&orphan.variant.id) || coord.is_queued(&orphan.variant.id) {
                    continue;
                }
                coord.jobs.remove(&orphan.variant.id);
            }
            for filename in &orphan.variant.files {
                delete_cached_file(&self.cache_dir, &orphan.variant.repo, filename)?;
            }
            self.cleanup_variant_incomplete(&orphan.variant.repo, &orphan.variant.files);
            self.lock_vision_sidecars().remove(&orphan.variant.id);
        }
        Ok(())
    }

    /// Finds a built-in catalog variant matching `(repo, files)`.
    fn find_catalog_by_repo_files(&self, repo: &str, files: &[String]) -> Option<&CatalogVariant> {
        catalog_variants(&self.catalog)
            .find(|variant| variant.repo == repo && variant.files == files)
    }

    /// Computes wire download state for one entry from `coord` or offline HF cache inspection.
    fn download_state_for(
        &self,
        coord: &DownloadCoordinator,
        weight_id: &str,
        repo: &str,
        files: &[String],
        expected_total: u64,
    ) -> WeightDownloadState {
        if let Some(job) = coord.jobs.get(weight_id) {
            job.state.to_wire()
        } else if let Some(position) = coord.queue_position(weight_id) {
            let (downloaded_bytes, total_bytes) =
                self.resumable_progress(repo, files, expected_total).map_or(
                    (0, (expected_total > 0).then_some(expected_total)),
                    |(done, total)| (done, Some(total)),
                );
            WeightDownloadState::Queued {
                position,
                downloaded_bytes,
                total_bytes,
            }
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
        let (mut downloaded, mut total, matched_files) =
            resumable_progress_for_files(&repo_dir.join("blobs"), files)?;
        if files.len() > 1 {
            if let Some(rev_dir) = snapshot_revision_dirs(&repo_dir).into_iter().next() {
                for file in files {
                    if !matched_files.contains(file)
                        && let Ok(meta) = std::fs::metadata(rev_dir.join(file))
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

    /// Collects all built-in, dynamic, and Vision sidecar IDs belonging to `repo` without holding `jobs`.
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
        ids.extend(
            self.lock_vision_sidecars()
                .values()
                .filter(|entry| entry.variant.repo == repo)
                .map(|entry| entry.variant.id.clone()),
        );
        ids
    }

    /// Removes a dynamic chat weight or Vision sidecar entry when its files are neither cached nor
    /// paused with resumable blobs.
    fn remove_dynamic_if_uncached(&self, weight_id: &str) {
        let dynamic_entry = self.lock_dynamic().get(weight_id).cloned();
        if let Some(entry) = dynamic_entry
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

        let vision_entry = self.lock_vision_sidecars().get(weight_id).cloned();
        if let Some(entry) = vision_entry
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
            self.lock_vision_sidecars().remove(weight_id);
        }
    }

    /// Scans `self.cache_dir` for cached custom GGUF checkpoints and Vision (`mmproj`) sidecars
    /// outside `self.catalog` so downloaded Hugging Face files persist across restarts.
    fn sync_cached_dynamic_entries(&self) {
        let (discovered_weights, discovered_vision) =
            discover_cached_entries(&self.cache_dir, &self.catalog);
        let tracked_ids = self.lock_coordinator().tracked_ids();

        let mut dynamic = self.lock_dynamic();
        // Prune stale custom entries deleted externally that have no tracked/queued download or paused blob.
        dynamic.retain(|id, entry| {
            tracked_ids.contains(id)
                || discovered_weights.contains_key(id)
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
        for (id, entry) in discovered_weights {
            dynamic.entry(id).or_insert(entry);
        }
        drop(dynamic);

        let mut vision = self.lock_vision_sidecars();
        vision.retain(|id, entry| {
            tracked_ids.contains(id)
                || discovered_vision.contains_key(id)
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
        for (id, entry) in discovered_vision {
            vision.entry(id).or_insert(entry);
        }
    }

    /// Reloads persisted active/queued downloads from `<cache_dir>/.localchat-download-queue.json`
    /// into `dynamic`/`vision_sidecars` and `coordinator.queue` in FIFO order, skipping already-completed items.
    fn restore_persisted_queue(&self) {
        let persisted = load_persisted_queue(&self.cache_dir);
        if persisted.is_empty() {
            return;
        }

        let mut queued_ids = Vec::new();
        for item in persisted {
            if item.files.is_empty()
                || item
                    .files
                    .iter()
                    .any(|file| !file.to_ascii_lowercase().ends_with(".gguf"))
                || self.cached_snapshot_dir(&item.repo, &item.files).is_some()
            {
                continue;
            }
            let all_vision = item
                .files
                .iter()
                .all(|file| classify_auxiliary_gguf(file) == Some(HubAuxiliaryRole::Vision));
            if item.is_vision || all_vision {
                if !all_vision {
                    continue;
                }
                let entry = VariantEntry::vision_sidecar(
                    item.repo,
                    item.display_name.as_deref(),
                    item.quantization,
                    item.files,
                    item.size_bytes,
                );
                let id = entry.variant.id.clone();
                self.lock_vision_sidecars()
                    .entry(id.clone())
                    .or_insert(entry);
                queued_ids.push(id);
                continue;
            }
            if item
                .files
                .iter()
                .any(|file| classify_auxiliary_gguf(file).is_some())
            {
                continue;
            }
            let id = if let Some(builtin) = self.find_catalog_by_repo_files(&item.repo, &item.files)
            {
                builtin.id.clone()
            } else {
                let entry = VariantEntry::custom_gguf(
                    item.repo,
                    item.display_name.as_deref(),
                    item.quantization,
                    item.license,
                    item.files,
                    item.size_bytes,
                );
                let id = entry.variant.id.clone();
                self.lock_dynamic().entry(id.clone()).or_insert(entry);
                id
            };
            queued_ids.push(id);
        }

        let mut coord = self.lock_coordinator();
        for id in queued_ids {
            coord.enqueue(id);
        }
    }

    /// Atomically persists the active download (if any) followed by all FIFO queued downloads so
    /// app restarts resume them automatically without touching explicitly paused weights.
    fn persist_queue(&self) {
        let _persist_guard = self
            .queue_persist_lock
            .lock()
            .expect("download queue persist lock poisoned");
        let ordered_ids = self.lock_coordinator().ordered_pending_ids();
        let entries: Vec<QueuedDownloadEntry> = ordered_ids
            .iter()
            .filter_map(|id| self.lookup_registered_variant(id))
            .map(|entry| QueuedDownloadEntry::from_variant(&entry))
            .collect();
        save_persisted_queue(&self.cache_dir, &entries);
    }

    /// Looks up a built-in, dynamic chat weight, or Vision sidecar without triggering disk rescan.
    fn lookup_registered_variant(&self, weight_id: &str) -> Option<VariantEntry> {
        for model in &self.catalog {
            if let Some(variant) = model.variants.iter().find(|v| v.id == weight_id) {
                return Some(model.variant_entry(variant));
            }
        }
        if let Some(entry) = self.lock_dynamic().get(weight_id).cloned() {
            return Some(entry);
        }
        self.lock_vision_sidecars().get(weight_id).cloned()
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

    /// Spawns `entry` immediately when no download is active, or appends it to the FIFO queue
    /// otherwise. Returns `Ok(true)` if an active task was spawned, or `Ok(false)` if already
    /// cached, deduplicated, or queued.
    ///
    /// # Errors
    /// Returns [`WeightError::Internal`] if creating `cache_dir` or constructing [`HFClient`] fails.
    fn spawn_or_enqueue(self: &Arc<Self>, entry: VariantEntry) -> Result<bool, WeightError> {
        // Skip spawning when all required files already exist in the local HF cache.
        if self
            .cached_snapshot_dir(&entry.variant.repo, &entry.variant.files)
            .is_some()
        {
            return Ok(false);
        }

        // Compute any resumable byte progress and ensure cache root exists before locking coordinator.
        let (initial_downloaded, initial_total) = self
            .resumable_progress(
                &entry.variant.repo,
                &entry.variant.files,
                entry.variant.size_bytes,
            )
            .map_or((0, Some(entry.variant.size_bytes)), |(done, total)| {
                (done, Some(total))
            });
        std::fs::create_dir_all(&self.cache_dir).map_err(|err| {
            WeightError::Internal(format!(
                "Failed to create Hugging Face cache directory `{}`: {err}",
                self.cache_dir.display()
            ))
        })?;

        // Atomically claim the single active slot or enqueue behind the current download.
        let generation = {
            let mut coord = self.lock_coordinator();
            if coord.is_downloading(&entry.variant.id) || coord.is_queued(&entry.variant.id) {
                return Ok(false);
            }
            if coord.has_active_download() {
                coord.enqueue(entry.variant.id.clone());
                drop(coord);
                self.persist_queue();
                return Ok(false);
            }
            let generation = self.next_generation.fetch_add(1, Ordering::Relaxed);
            coord.remove_from_queue(&entry.variant.id);
            coord.jobs.insert(
                entry.variant.id.clone(),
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
            generation
        };

        // Construct the Hub client; roll back the active slot if client creation fails.
        let client = match self.build_hf_client() {
            Ok(client) => client,
            Err(err) => {
                self.lock_coordinator().jobs.remove(&entry.variant.id);
                self.persist_queue();
                return Err(err);
            }
        };

        self.persist_queue();

        // Spawn the background download task and attach its abort handle for cancellation.
        let store = Arc::clone(self);
        let variant_id = entry.variant.id.clone();
        let join = tokio::spawn(async move {
            run_download_task(store, client, entry, generation).await;
        });
        self.attach_abort_handle(&variant_id, generation, join.abort_handle());
        Ok(true)
    }

    /// Promotes the next valid queued weight into the active download slot when idle.
    fn pump_queue(self: &Arc<Self>) {
        loop {
            let next_id = {
                let mut coord = self.lock_coordinator();
                if coord.has_active_download() {
                    return;
                }
                coord.pop_next_queued()
            };
            let Some(weight_id) = next_id else {
                self.persist_queue();
                return;
            };

            let Ok(entry) = self.find_variant(&weight_id) else {
                self.persist_queue();
                continue;
            };
            if self
                .cached_snapshot_dir(&entry.variant.repo, &entry.variant.files)
                .is_some()
            {
                self.persist_queue();
                continue;
            }
            match self.spawn_or_enqueue(entry) {
                Ok(_) => return,
                Err(err) => {
                    let generation = self.next_generation.fetch_add(1, Ordering::Relaxed);
                    self.lock_coordinator().jobs.insert(
                        weight_id,
                        DownloadJob {
                            generation,
                            state: DownloadJobState::Failed {
                                message: err.to_string(),
                            },
                        },
                    );
                    self.persist_queue();
                }
            }
        }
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
        let mut coord = self.lock_coordinator();
        if let Some(active) = active_job_mut(&mut coord.jobs, weight_id, generation) {
            let previous = active.xet_runtime.replace(runtime);
            drop(coord);
            if let Some(old) = previous {
                shutdown_xet_runtime_async(old, false);
            }
            true
        } else {
            drop(coord);
            shutdown_xet_runtime_async(runtime, true);
            false
        }
    }

    /// Stores `abort_handle` on `(weight_id, generation)`, or immediately aborts if superseded.
    fn attach_abort_handle(&self, weight_id: &str, generation: u64, abort_handle: AbortHandle) {
        if let Some(active) =
            active_job_mut(&mut self.lock_coordinator().jobs, weight_id, generation)
        {
            active.abort = Some(abort_handle);
        } else {
            abort_handle.abort();
        }
    }

    /// Returns `true` when `(weight_id, generation)` is still the active downloading job.
    pub(crate) fn is_job_active(&self, weight_id: &str, generation: u64) -> bool {
        active_job_mut(&mut self.lock_coordinator().jobs, weight_id, generation).is_some()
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
        if let Some(active) =
            active_job_mut(&mut self.lock_coordinator().jobs, weight_id, generation)
        {
            active.downloaded_bytes = downloaded;
            active.total_bytes = total;
            active.bytes_per_sec = speed;
        }
    }

    /// Finalizes `(weight_id, generation)`: removes the job on success, marks `Failed` on error,
    /// cleans stale unresumable `.incomplete` blobs when idle, persists the remaining queue, and
    /// automatically promotes the next queued download.
    pub(crate) fn finish_download_job(
        self: &Arc<Self>,
        weight_id: &str,
        repo: &str,
        generation: u64,
        result: Result<(), String>,
    ) {
        // Update tracked job state under the lock, shut down any attached XetRuntime off-thread,
        // and clean stale unresumable `.incomplete` files only when idle.
        let repo_ids = self.entry_ids_for_repo(repo);
        let (is_current, should_cleanup, detached_runtime) = {
            let mut coord = self.lock_coordinator();
            let is_current = coord
                .jobs
                .get(weight_id)
                .is_some_and(|job| job.generation == generation);
            match (is_current, result) {
                (true, Ok(())) => {
                    let detached = coord
                        .jobs
                        .remove(weight_id)
                        .and_then(|job| match job.state {
                            DownloadJobState::Downloading(active) => active.xet_runtime,
                            DownloadJobState::Failed { .. } => None,
                        });
                    (true, false, detached)
                }
                (true, Err(message)) => {
                    let detached = coord.jobs.get_mut(weight_id).and_then(|job| {
                        let prev =
                            std::mem::replace(&mut job.state, DownloadJobState::Failed { message });
                        match prev {
                            DownloadJobState::Downloading(active) => active.xet_runtime,
                            DownloadJobState::Failed { .. } => None,
                        }
                    });
                    (
                        true,
                        !coord.has_active_download_for_ids(&repo_ids),
                        detached,
                    )
                }
                (false, _) => (false, !coord.has_active_download_for_ids(&repo_ids), None),
            }
        };

        if let Some(runtime) = detached_runtime {
            shutdown_xet_runtime_async(runtime, false);
        }
        if should_cleanup {
            cleanup_incomplete(&repo_cache_dir(&self.cache_dir, repo), true);
        }
        if is_current {
            self.persist_queue();
            self.pump_queue();
        }
    }

    /// Removes resumable `.incomplete*` pairs belonging to `files` and cleans bare/unnamed
    /// `.incomplete` files for `repo` when no entry sharing `repo` is actively downloading.
    fn cleanup_variant_incomplete(&self, repo: &str, files: &[String]) {
        let blobs_dir = repo_cache_dir(&self.cache_dir, repo).join("blobs");
        remove_resumable_for_files(&blobs_dir, files);
        let repo_ids = self.entry_ids_for_repo(repo);
        if !self
            .lock_coordinator()
            .has_active_download_for_ids(&repo_ids)
        {
            cleanup_unmatched_incomplete(&blobs_dir);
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

/// Validates that every file in `files` is classified as [`HubAuxiliaryRole::Vision`].
fn validate_vision_files(files: &[String]) -> Result<(), WeightError> {
    if files.is_empty()
        || files
            .iter()
            .any(|file| classify_auxiliary_gguf(file) != Some(HubAuxiliaryRole::Vision))
    {
        return Err(WeightError::InvalidInput(
            "Vision files must be valid mmproj GGUF files.".to_string(),
        ));
    }
    Ok(())
}

/// Scans `cache_dir/models--<owner>--<name>` directories for both completed GGUF snapshots and
/// valid resumable `.incomplete.resume` partial downloads, returning `(custom_weights,
/// vision_sidecars)` so downloaded Hugging Face files survive restarts without external metadata.
fn discover_cached_entries(
    cache_dir: &Path,
    catalog: &[CatalogWeight],
) -> (HashMap<String, VariantEntry>, HashMap<String, VariantEntry>) {
    let mut found_weights = HashMap::new();
    let mut found_vision = HashMap::new();
    for (repo, repo_path) in cached_repo_dirs(cache_dir) {
        // Discover completed GGUF checkpoints and Vision sidecars from cached snapshot revisions.
        let mut seen = HashMap::new();
        for rev_dir in snapshot_revision_dirs(&repo_path) {
            collect_ggufs_in_snapshot(&rev_dir, &rev_dir, &mut seen);
        }
        let partition = partition_gguf_entries(seen.into_iter().collect(), Some(&repo));
        for grouped in partition.weights {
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
            found_weights.insert(entry.variant.id.clone(), entry);
        }
        for aux in partition.auxiliary {
            if aux.role != HubAuxiliaryRole::Vision {
                continue;
            }
            let quant = aux.quantization.unwrap_or_else(|| {
                aux.files
                    .first()
                    .map_or_else(|| "GGUF".to_string(), |f| extract_quantization(f))
            });
            let entry =
                VariantEntry::vision_sidecar(repo.clone(), None, quant, aux.files, aux.size_bytes);
            found_vision.insert(entry.variant.id.clone(), entry);
        }

        // Discover interrupted or paused downloads from valid `.incomplete.resume` sidecars.
        for map in list_resumable_maps(&repo_path.join("blobs")) {
            let Some(entry) = variant_from_resume_map(&repo, &map, catalog) else {
                continue;
            };
            if entry.is_vision_sidecar {
                let already_present = found_vision.values().any(|existing: &VariantEntry| {
                    existing.variant.repo == repo && existing.variant.files == entry.variant.files
                });
                if !already_present {
                    found_vision
                        .entry(entry.variant.id.clone())
                        .or_insert(entry);
                }
            } else {
                let already_present = found_weights.values().any(|existing: &VariantEntry| {
                    existing.variant.repo == repo && existing.variant.files == entry.variant.files
                });
                if !already_present {
                    found_weights
                        .entry(entry.variant.id.clone())
                        .or_insert(entry);
                }
            }
        }
    }
    (found_weights, found_vision)
}

/// Reconstructs a custom chat weight or Vision sidecar [`VariantEntry`] from a valid
/// `.incomplete.resume` sidecar.
fn variant_from_resume_map(
    repo: &str,
    map: &ResumeMap,
    catalog: &[CatalogWeight],
) -> Option<VariantEntry> {
    let meta = map.meta();
    let files = if !meta.files.is_empty() {
        meta.files.clone()
    } else {
        let filename = non_empty_trimmed(Some(map.filename()))?;
        if let Some((prefix, _, total)) = parse_split_shard(filename) {
            (1..=total)
                .map(|idx| format!("{prefix}-{idx:05}-of-{total:05}.gguf"))
                .collect()
        } else {
            vec![filename.to_string()]
        }
    };

    if files.is_empty()
        || files
            .iter()
            .any(|file| !file.to_ascii_lowercase().ends_with(".gguf"))
    {
        return None;
    }

    let is_vision = files
        .iter()
        .all(|file| classify_auxiliary_gguf(file) == Some(HubAuxiliaryRole::Vision));
    if !is_vision
        && files
            .iter()
            .any(|file| classify_auxiliary_gguf(file).is_some())
    {
        return None;
    }

    let quantization = non_empty_trimmed(meta.quantization.as_deref())
        .map(str::to_string)
        .unwrap_or_else(|| extract_quantization(&files[0]));
    let size_bytes = meta
        .total_size_bytes
        .filter(|&size| size > 0)
        .unwrap_or_else(|| map.file_size());

    if is_vision {
        return Some(VariantEntry::vision_sidecar(
            repo.to_string(),
            meta.display_name.as_deref(),
            quantization,
            files,
            size_bytes,
        ));
    }

    if catalog_variants(catalog).any(|variant| variant.repo == repo && variant.files == files) {
        return None;
    }

    let license = non_empty_trimmed(meta.license.as_deref())
        .unwrap_or("")
        .to_string();

    Some(VariantEntry::custom_gguf(
        repo.to_string(),
        meta.display_name.as_deref(),
        quantization,
        license,
        files,
        size_bytes,
    ))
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
