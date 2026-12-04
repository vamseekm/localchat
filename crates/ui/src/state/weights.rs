use std::collections::HashMap;

use protocol::{
    HubWeightCard, HubWeightFilesResponse, HubWeightGroup, HubWeightSearchResponse, HubWeightSort,
    HubWeightVariant, WeightDownloadState, WeightRecord, WeightVariant, WeightsResponse,
};

use super::navigation::LoadStatus;

/// Display name and local cache readiness for one catalog weights entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WeightSummary {
    pub name: String,
    pub cached: bool,
}

/// Pending mutation currently in flight for a specific weights catalog entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WeightAction {
    Downloading,
    Pausing,
    Cancelling,
    Deleting,
    Loading,
}

/// Target-independent state for the Hugging Face weights catalog and download progress.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct WeightsState {
    pub weights_dir: String,
    pub weights: Vec<WeightRecord>,
    pub load_status: LoadStatus,
    pending_actions: HashMap<String, WeightAction>,
    pub error: Option<String>,
}

impl WeightsState {
    /// Applies a `GET /api/weights` or mutation response to state, clearing `error` on success or
    /// storing the failure message in `error` while preserving any previously loaded list.
    pub fn apply_response(&mut self, result: Result<WeightsResponse, String>) {
        match result {
            Ok(resp) => {
                self.weights_dir = resp.weights_dir;
                self.weights = resp.weights;
                self.load_status = LoadStatus::Loaded;
                self.error = None;
            }
            Err(err) => {
                if self.load_status == LoadStatus::Loading {
                    self.load_status = LoadStatus::Failed;
                }
                self.error = Some(err);
            }
        }
    }

    /// Registers an in-flight `action` for `weight_id`, returning `false` when `weight_id` already
    /// has a pending mutation or when another engine load is already running.
    pub fn begin_action(&mut self, weight_id: &str, action: WeightAction) -> bool {
        if self.pending_actions.contains_key(weight_id) {
            return false;
        }
        if action == WeightAction::Loading && self.is_loading_any() {
            return false;
        }
        self.error = None;
        self.pending_actions.insert(weight_id.to_string(), action);
        true
    }

    /// Clears any pending mutation guard recorded for `weight_id`.
    pub fn finish_action(&mut self, weight_id: &str) {
        self.pending_actions.remove(weight_id);
    }

    /// Returns the currently pending [`WeightAction`] for `weight_id`, if any.
    pub fn pending_action(&self, weight_id: &str) -> Option<WeightAction> {
        self.pending_actions.get(weight_id).copied()
    }

    /// Returns `true` if any catalog weights entry currently has a `load` request in flight.
    pub fn is_loading_any(&self) -> bool {
        self.pending_actions
            .values()
            .any(|action| *action == WeightAction::Loading)
    }

    /// Iterates over every [`WeightVariant`] across all grouped models in the loaded catalog.
    pub fn variants(&self) -> impl Iterator<Item = &WeightVariant> {
        self.weights.iter().flat_map(|model| model.variants.iter())
    }

    /// Returns `true` if at least one weights variant in the catalog is currently downloading.
    pub fn has_active_downloads(&self) -> bool {
        self.variants()
            .any(|variant| matches!(variant.download, WeightDownloadState::Downloading { .. }))
    }

    /// Finds the display name (`Model · Quantization`) and cached status for `weight_id` from the
    /// loaded grouped catalog.
    pub fn describe_weight(&self, weight_id: &str) -> Option<WeightSummary> {
        self.weights.iter().find_map(|model| {
            model
                .variants
                .iter()
                .find(|v| v.id == weight_id)
                .map(|variant| {
                    let cached = matches!(variant.download, WeightDownloadState::Downloaded { .. });
                    let name = if variant.quantization.trim().is_empty() {
                        model.name.clone()
                    } else {
                        format!("{} · {}", model.name, variant.quantization)
                    };
                    WeightSummary { name, cached }
                })
        })
    }
}

/// Formats a compact single-line factual metadata summary for one grouped [`WeightRecord`] model
/// card header without redundant `GGUF` format labels.
pub fn format_weight_metadata(model: &WeightRecord) -> String {
    [model.parameters.trim(), model.license.trim()]
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" · ")
}

/// Formats a byte count into a compact human-readable binary unit (`B`, `KB`, `MB`, or `GB`).
pub fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;

    let value = bytes as f64;
    if value >= GB {
        format!("{:.1} GB", value / GB)
    } else if value >= MB {
        format!("{:.0} MB", value / MB)
    } else if value >= KB {
        format!("{:.0} KB", value / KB)
    } else {
        format!("{bytes} B")
    }
}

/// Formats a transfer rate in bytes per second into a compact string (`B/s`, `KB/s`, or `MB/s`).
pub fn format_speed(bytes_per_sec: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;

    let value = bytes_per_sec as f64;
    if value >= MB {
        format!("{:.1} MB/s", value / MB)
    } else if value >= KB {
        format!("{:.0} KB/s", value / KB)
    } else {
        format!("{bytes_per_sec} B/s")
    }
}

/// Formats remaining download time into a compact label (`<1m left`, `14m left`, or `2h 06m left`),
/// returning `None` when transfer speed or remaining byte count is zero.
pub fn format_eta(
    downloaded_bytes: u64,
    total_bytes: Option<u64>,
    fallback_total: u64,
    bytes_per_sec: u64,
) -> Option<String> {
    let total = total_bytes.unwrap_or(fallback_total);
    let remaining = total.saturating_sub(downloaded_bytes);
    if bytes_per_sec == 0 || remaining == 0 {
        return None;
    }
    let secs = remaining.div_ceil(bytes_per_sec);
    if secs < 60 {
        return Some("<1m left".to_string());
    }
    let total_mins = secs.div_ceil(60);
    if total_mins < 60 {
        return Some(format!("{total_mins}m left"));
    }
    let hours = total_mins / 60;
    let mins = total_mins % 60;
    Some(format!("{hours}h {mins:02}m left"))
}

/// Computes a clamped `[0.0, 1.0]` download progress ratio using `total_bytes` or `fallback_total`.
///
/// Returns `0.0` when the resolved total byte count is zero to avoid division by zero.
pub fn download_progress_ratio(
    downloaded_bytes: u64,
    total_bytes: Option<u64>,
    fallback_total: u64,
) -> f32 {
    let total = total_bytes.unwrap_or(fallback_total);
    if total == 0 {
        return 0.0;
    }
    (downloaded_bytes as f64 / total as f64).clamp(0.0, 1.0) as f32
}

/// Converts [`download_progress_ratio`] into a rounded integer percentage in `0..=100`.
pub fn download_progress_percent(
    downloaded_bytes: u64,
    total_bytes: Option<u64>,
    fallback_total: u64,
) -> u8 {
    (download_progress_ratio(downloaded_bytes, total_bytes, fallback_total) * 100.0).round() as u8
}

/// Formats a download or like counter into a compact display label (`418`, `354.2K`, `2.3M`).
pub fn format_compact_count(count: u64) -> String {
    if count >= 1_000_000 {
        format!("{:.1}M", count as f64 / 1_000_000.0)
    } else if count >= 1_000 {
        format!("{:.1}K", count as f64 / 1_000.0)
    } else {
        count.to_string()
    }
}

/// Formats a token context window length into a compact label (`128K`, `32K`, `4K`).
pub fn format_context_length(tokens: u64) -> String {
    if tokens >= 1_048_576 {
        format!("{}M", tokens / 1_048_576)
    } else if tokens >= 1_024 {
        format!("{}K", tokens / 1_024)
    } else {
        tokens.to_string()
    }
}

/// Returns the primary Hugging Face repository (`owner/name`) to display for a grouped search
/// result, preferring the canonical `base_repo` and falling back to the top-downloaded GGUF repo.
pub fn primary_group_repo(group: &HubWeightGroup) -> Option<&str> {
    let base = group
        .base_repo
        .as_deref()
        .map(str::trim)
        .filter(|r| !r.is_empty());
    base.or_else(|| {
        group
            .sources
            .first()
            .map(|s| s.repo.trim())
            .filter(|r| !r.is_empty())
    })
}

/// Formats unique GGUF publisher names for `group` in download order, showing up to `max_visible`
/// names plus a `+N` suffix when additional publishers are merged.
pub fn format_group_publishers(group: &HubWeightGroup, max_visible: usize) -> String {
    if max_visible == 0 {
        return String::new();
    }
    let mut authors: Vec<&str> = Vec::new();
    for source in &group.sources {
        let author = source.author.trim();
        if !author.is_empty() && !authors.contains(&author) {
            authors.push(author);
        }
    }
    if authors.len() <= max_visible {
        authors.join(", ")
    } else {
        format!(
            "{} +{}",
            authors[..max_visible].join(", "),
            authors.len() - max_visible
        )
    }
}

/// Extracts the `owner/name` repository path from a Hugging Face model card URL.
pub fn card_source_repo(source_url: &str) -> Option<&str> {
    let trimmed = source_url.trim().trim_end_matches('/');
    let rest = trimmed
        .strip_prefix("https://huggingface.co/")
        .or_else(|| trimmed.strip_prefix("http://huggingface.co/"))?;
    if rest.is_empty() { None } else { Some(rest) }
}

/// Lifecycle state for the Hugging Face GGUF search panel on the Weights screen.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum HubSearchStatus {
    #[default]
    Idle,
    Searching,
    Loaded,
    Failed(String),
}

/// Lifecycle state for fetching the merged GGUF precision list and model card for one model group.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GroupDetailState {
    Loading,
    Loaded {
        variants: Vec<HubWeightVariant>,
        card: Option<HubWeightCard>,
    },
    Failed(String),
}

/// Target-independent state for Hugging Face GGUF model search, sort order, Split View selection,
/// merged precision details, model card display, and live sync against [`WeightsState`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct WeightsSearchState {
    pub query: String,
    pub sort: HubWeightSort,
    pub status: HubSearchStatus,
    pub results: Vec<HubWeightGroup>,
    pub selected_group_id: Option<String>,
    pub card_expanded: bool,
    details_by_group: HashMap<String, GroupDetailState>,
}

impl WeightsSearchState {
    /// Updates the active sort order, returning `true` when the sort changed and an active query
    /// should be re-fetched immediately.
    pub fn set_sort(&mut self, sort: HubWeightSort) -> bool {
        if self.sort == sort {
            return false;
        }
        self.sort = sort;
        !self.query.trim().is_empty()
    }

    /// Transitions to [`HubSearchStatus::Searching`] for `query` and clears prior selection.
    pub fn begin_search(&mut self, query: String) {
        self.query = query;
        self.status = HubSearchStatus::Searching;
        self.clear_selection();
    }

    /// Applies a `GET /api/weights/search` response, automatically selecting the top model and
    /// returning it when its merged precisions and model card should be fetched immediately.
    pub fn apply_search_result(
        &mut self,
        result: Result<HubWeightSearchResponse, String>,
    ) -> Option<HubWeightGroup> {
        self.clear_selection();
        match result {
            Ok(resp) => {
                self.query = resp.query;
                self.results = resp.results;
                self.status = HubSearchStatus::Loaded;
                let first_id = self.results.first().map(|group| group.id.clone())?;
                self.select_group(&first_id)
            }
            Err(err) => {
                self.results.clear();
                self.status = HubSearchStatus::Failed(err);
                None
            }
        }
    }

    /// Selects a model group in Split View, returning `Some(group)` when its merged precision list
    /// and model card still need to be fetched.
    pub fn select_group(&mut self, group_id: &str) -> Option<HubWeightGroup> {
        let group = self.results.iter().find(|g| g.id == group_id)?.clone();
        self.selected_group_id = Some(group.id.clone());
        self.card_expanded = false;
        let loaded = matches!(
            self.details_by_group.get(&group.id),
            Some(GroupDetailState::Loaded { .. })
        );
        (!loaded).then_some(group)
    }

    /// Clears the active Split View detail selection (used by the narrow-screen Back button).
    pub fn clear_selection(&mut self) {
        self.selected_group_id = None;
        self.card_expanded = false;
    }

    /// Toggles between the compact and expanded model card summary view.
    pub fn toggle_card_expanded(&mut self) {
        self.card_expanded = !self.card_expanded;
    }

    /// Marks `group_id` as actively loading its merged GGUF precisions and model card.
    pub fn begin_group_detail(&mut self, group_id: &str) {
        self.details_by_group
            .insert(group_id.to_string(), GroupDetailState::Loading);
    }

    /// Stores the fetched merged precision list and model card (or failure message) for `group_id`.
    pub fn apply_group_detail(
        &mut self,
        group_id: &str,
        result: Result<HubWeightFilesResponse, String>,
    ) {
        let state = match result {
            Ok(resp) => GroupDetailState::Loaded {
                variants: resp.variants,
                card: resp.card,
            },
            Err(err) => GroupDetailState::Failed(err),
        };
        self.details_by_group.insert(group_id.to_string(), state);
    }

    /// Returns the cached loading/loaded/failed merged detail state for `group_id`, if any.
    pub fn group_detail(&self, group_id: &str) -> Option<&GroupDetailState> {
        self.details_by_group.get(group_id)
    }

    /// Returns the currently selected [`HubWeightGroup`], if any.
    pub fn selected_group(&self) -> Option<&HubWeightGroup> {
        let id = self.selected_group_id.as_deref()?;
        self.results.iter().find(|group| group.id == id)
    }

    /// Synchronizes live download statuses from `weights` into every loaded model group's merged
    /// precision list so action buttons update live during background polling.
    pub fn sync_from_weights(&mut self, weights: &[WeightRecord]) {
        let live_by_id: HashMap<&str, &WeightDownloadState> = weights
            .iter()
            .flat_map(|model| model.variants.iter())
            .map(|variant| (variant.id.as_str(), &variant.download))
            .collect();
        for state in self.details_by_group.values_mut() {
            let GroupDetailState::Loaded { variants, .. } = state else {
                continue;
            };
            for variant in variants.iter_mut() {
                if let Some(live) = live_by_id.get(variant.weight_id.as_str()) {
                    variant.download = (*live).clone();
                } else if !matches!(variant.download, WeightDownloadState::NotDownloaded) {
                    variant.download = WeightDownloadState::NotDownloaded;
                }
            }
        }
    }

    /// Clears the active search query, results, and selection while keeping the user's chosen sort.
    pub fn clear(&mut self) {
        self.query.clear();
        self.status = HubSearchStatus::Idle;
        self.results.clear();
        self.clear_selection();
    }
}
