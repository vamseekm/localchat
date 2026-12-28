use std::str::FromStr;

use garde::Validate;
use serde::{Deserialize, Serialize};

use crate::validate::{
    optional_gguf_files, optional_local_gguf_path, optional_non_blank, unquote_local_path,
    valid_gguf_files, valid_hf_repo, valid_local_gguf_path,
};

/// Checkpoint packaging format supported by the local inference engine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WeightsFormat {
    /// Single-file GGUF weights executed by `LlamaCppEngine`.
    Gguf,
}

impl WeightsFormat {
    /// Returns the short uppercase badge label for this weights format.
    pub fn label(self) -> &'static str {
        match self {
            Self::Gguf => "GGUF",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum WeightDownloadState {
    NotDownloaded,
    Queued {
        position: usize,
        #[serde(default)]
        downloaded_bytes: u64,
        #[serde(default)]
        total_bytes: Option<u64>,
    },
    Downloading {
        downloaded_bytes: u64,
        total_bytes: Option<u64>,
        bytes_per_sec: u64,
    },
    Paused {
        downloaded_bytes: u64,
        total_bytes: Option<u64>,
    },
    Downloaded {
        size_bytes: u64,
    },
    /// Linked local `.gguf` file (or one of its split shards) is absent on disk.
    Missing,
    Failed {
        message: String,
    },
}

/// Origin of a weights variant returned by `GET /api/weights`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WeightSource {
    /// Built-in or searched Hugging Face Hub cache entry.
    #[default]
    Hub,
    /// User-owned `.gguf` checkpoint linked directly from an external path on disk.
    Local,
}

/// Hardware memory layout detected on the host machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryKind {
    /// Unified CPU and GPU memory pool (such as Apple Silicon).
    Unified,
    /// Dedicated discrete GPU VRAM paired with separate system RAM.
    DiscreteGpu,
    /// CPU-only system RAM without a detected discrete GPU.
    SystemRam,
}

/// Detected host memory capacity and safe working ceiling for loading GGUF weights.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostMemory {
    pub kind: MemoryKind,
    pub total_ram_bytes: u64,
    #[serde(default)]
    pub gpu_memory_bytes: Option<u64>,
    pub usable_bytes: u64,
}

/// Estimated memory fit tier for loading a GGUF variant against detected host memory.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryFitLevel {
    /// Fits comfortably with safe headroom for KV cache and system processes.
    Fits,
    /// Approaches the usable memory limit or requires spilling from VRAM into system RAM.
    Tight,
    /// Exceeds usable host memory once KV cache and runtime overhead are included.
    TooLarge,
}

/// Additive memory footprint breakdown and fit level for one GGUF variant.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryFit {
    pub level: MemoryFitLevel,
    pub estimated_bytes: u64,
    pub weights_bytes: u64,
    #[serde(default)]
    pub vision_bytes: u64,
    pub kv_overhead_bytes: u64,
    pub budget_bytes: u64,
}

/// One downloadable quantization variant belonging to a grouped [`WeightRecord`] model.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WeightVariant {
    pub id: String,
    pub quantization: String,
    pub repo: String,
    pub files: Vec<String>,
    pub size_bytes: u64,
    pub download: WeightDownloadState,
    pub active: bool,
    #[serde(default)]
    pub fit: Option<MemoryFit>,
    #[serde(default)]
    pub source: WeightSource,
    #[serde(default)]
    pub local_path: Option<String>,
    #[serde(default)]
    pub supports_vision: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vision_size_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vision_quantization: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vision_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vision_path: Option<String>,
    #[serde(default)]
    pub vision_missing: bool,
}

/// One repo-scoped Vision (`mmproj`) sidecar tracked in the local Hugging Face cache.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VisionSidecar {
    pub id: String,
    pub repo: String,
    pub model_name: String,
    pub quantization: String,
    pub files: Vec<String>,
    pub size_bytes: u64,
    pub download: WeightDownloadState,
    #[serde(default)]
    pub in_use: bool,
}

/// One grouped weights model entry returned by `GET /api/weights`, containing one or more
/// selectable quantization [`WeightVariant`]s.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WeightRecord {
    pub id: String,
    pub name: String,
    pub format: WeightsFormat,
    pub parameters: String,
    pub license: String,
    pub variants: Vec<WeightVariant>,
}

/// Response payload for `GET /api/weights` and weights mutation endpoints.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WeightsResponse {
    pub weights_dir: String,
    #[serde(default)]
    pub host_memory: Option<HostMemory>,
    pub weights: Vec<WeightRecord>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub vision_sidecars: Vec<VisionSidecar>,
}

/// Ordering applied to Hugging Face GGUF repository browse and search results.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HubWeightSort {
    #[default]
    Trending,
    Newest,
    Downloads,
    Likes,
}

impl HubWeightSort {
    /// Returns the wire query string value used by `/api/weights/search?sort=...`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Trending => "trending",
            Self::Newest => "newest",
            Self::Downloads => "downloads",
            Self::Likes => "likes",
        }
    }

    /// Returns the short display label for UI sort controls.
    pub fn label(self) -> &'static str {
        match self {
            Self::Trending => "Trending",
            Self::Newest => "Newest",
            Self::Downloads => "Downloads",
            Self::Likes => "Likes",
        }
    }
}

impl FromStr for HubWeightSort {
    type Err = String;

    /// Parses a wire sort string (`trending`, `newest`, `downloads`, or `likes`; accepts legacy
    /// `recent` / `last_modified` as `newest`).
    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value.trim().to_ascii_lowercase().as_str() {
            "" | "trending" => Ok(Self::Trending),
            "newest" | "recent" | "created_at" | "last_modified" => Ok(Self::Newest),
            "downloads" => Ok(Self::Downloads),
            "likes" => Ok(Self::Likes),
            other => Err(format!(
                "Unsupported sort `{other}`. Use trending, newest, downloads, or likes."
            )),
        }
    }
}

/// One Hugging Face GGUF repository returned by `GET /api/weights/search`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HubWeightRepo {
    pub repo: String,
    pub author: String,
    pub name: String,
    #[serde(default)]
    pub base_repo: Option<String>,
    pub downloads: u64,
    pub likes: u64,
    pub gated: bool,
    pub private: bool,
    #[serde(default)]
    pub license: Option<String>,
    #[serde(default)]
    pub created_at: Option<String>,
    #[serde(default)]
    pub last_modified: Option<String>,
    #[serde(default)]
    pub parameters: Option<String>,
    #[serde(default)]
    pub context_length: Option<u64>,
    #[serde(default)]
    pub architecture: Option<String>,
}

/// Response payload for `GET /api/weights/search`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HubWeightSearchResponse {
    pub query: String,
    pub results: Vec<HubWeightRepo>,
}

/// Cleaned Hugging Face model card summary and structured GGUF facts for a selected repository.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HubWeightCard {
    pub summary: String,
    pub architecture: Option<String>,
    pub parameters: Option<String>,
    pub context_length: Option<u64>,
    pub license: Option<String>,
    pub pipeline_tag: Option<String>,
    #[serde(default)]
    pub created_at: Option<String>,
    pub last_modified: Option<String>,
    pub source_url: String,
}

/// Category of a non-chat auxiliary GGUF file inside a Hugging Face repository.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HubAuxiliaryRole {
    /// Speculative-decoding draft model (`dflash`, `mtp`, `eagle`, `draft`).
    Draft,
    /// Multimodal vision projector (`mmproj`).
    Vision,
    /// Importance matrix calibration data (`imatrix`).
    Calibration,
    /// LoRA adapter weights (`lora`).
    Adapter,
}

/// One non-chat auxiliary GGUF file (or grouped split-shard set) discovered in a Hugging Face
/// repository and surfaced transparently outside the main loadable weights list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HubAuxiliaryFile {
    pub path: String,
    pub role: HubAuxiliaryRole,
    pub size_bytes: u64,
    pub files: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub weight_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quantization: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub download: Option<WeightDownloadState>,
}

/// One downloadable GGUF precision variant (single file or grouped split shards) from a Hugging
/// Face repository.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HubWeightVariant {
    pub weight_id: String,
    #[serde(default)]
    pub repo: String,
    pub quantization: String,
    pub files: Vec<String>,
    pub size_bytes: u64,
    pub download: WeightDownloadState,
    #[serde(default)]
    pub fit: Option<MemoryFit>,
}

/// Response payload for `GET /api/weights/search/files`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HubWeightFilesResponse {
    pub repo: String,
    pub variants: Vec<HubWeightVariant>,
    #[serde(default)]
    pub auxiliary_files: Vec<HubAuxiliaryFile>,
    #[serde(default)]
    pub card: Option<HubWeightCard>,
}

/// Validated request payload for `POST /api/weights/download` to start a custom Hugging Face GGUF
/// download, optionally queuing a repo-scoped Vision (`mmproj`) sidecar right behind it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Validate)]
pub struct DownloadHubWeightRequest {
    #[garde(custom(valid_hf_repo))]
    pub repo: String,
    #[garde(custom(optional_non_blank))]
    pub display_name: Option<String>,
    #[garde(custom(valid_gguf_files))]
    pub files: Vec<String>,
    #[garde(skip)]
    pub size_bytes: u64,
    #[garde(custom(optional_non_blank))]
    pub quantization: Option<String>,
    #[garde(custom(optional_non_blank))]
    pub license: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[garde(custom(optional_gguf_files))]
    pub vision_files: Option<Vec<String>>,
    #[serde(default)]
    #[garde(skip)]
    pub vision_size_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[garde(custom(optional_non_blank))]
    pub vision_quantization: Option<String>,
}

/// Validated request payload for `POST /api/weights/vision/download` to download one repo-scoped
/// Vision (`mmproj`) sidecar file independently.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Validate)]
pub struct DownloadHubVisionRequest {
    #[garde(custom(valid_hf_repo))]
    pub repo: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[garde(custom(optional_non_blank))]
    pub display_name: Option<String>,
    #[garde(custom(valid_gguf_files))]
    pub files: Vec<String>,
    #[garde(skip)]
    pub size_bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[garde(custom(optional_non_blank))]
    pub quantization: Option<String>,
}

/// Persisted local `.gguf` file (or complete split-shard set) linked from outside the Hugging Face
/// cache and shared between `storage`, `weights`, and `api`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LinkedLocalWeight {
    pub id: String,
    pub name: String,
    pub quantization: String,
    pub entry_path: String,
    pub files: Vec<String>,
    pub size_bytes: u64,
    pub active_label: String,
    pub created_at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mmproj_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mmproj_size_bytes: Option<u64>,
}

/// Validated request payload for `POST /api/weights/local` to link an existing local `.gguf` file
/// or split-shard set stored outside the Hugging Face cache, with an optional local Vision
/// (`mmproj`) file path.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Validate)]
pub struct LinkLocalWeightRequest {
    #[garde(custom(valid_local_gguf_path))]
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[garde(custom(optional_local_gguf_path))]
    pub mmproj_path: Option<String>,
}

impl LinkLocalWeightRequest {
    /// Returns the trimmed path with at most one matching pair of outer single or double quotes
    /// removed, or `None` if quotes are mismatched or the resulting path is empty.
    pub fn unquoted_path(&self) -> Option<&str> {
        unquote_local_path(&self.path)
    }

    /// Returns the optional Vision (`mmproj`) path with at most one matching pair of outer single
    /// or double quotes removed, or `None` when omitted, empty, or mismatched.
    pub fn unquoted_mmproj_path(&self) -> Option<&str> {
        self.mmproj_path.as_deref().and_then(unquote_local_path)
    }
}
