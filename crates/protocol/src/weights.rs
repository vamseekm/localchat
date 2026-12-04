use std::str::FromStr;

use garde::Validate;
use serde::{Deserialize, Serialize};

use crate::validate::{optional_non_blank, valid_gguf_files, valid_hf_repo};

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
    Failed {
        message: String,
    },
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WeightsResponse {
    pub weights_dir: String,
    pub weights: Vec<WeightRecord>,
}

/// Ordering applied to Hugging Face GGUF search queries and grouped results.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HubWeightSort {
    #[default]
    Downloads,
    Trending,
    Likes,
    Recent,
}

impl HubWeightSort {
    /// Returns the wire query string value used by `/api/weights/search?sort=...`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Downloads => "downloads",
            Self::Trending => "trending",
            Self::Likes => "likes",
            Self::Recent => "recent",
        }
    }

    /// Returns the short display label for UI sort controls.
    pub fn label(self) -> &'static str {
        match self {
            Self::Downloads => "Downloads",
            Self::Trending => "Trending",
            Self::Likes => "Likes",
            Self::Recent => "Recent",
        }
    }
}

impl FromStr for HubWeightSort {
    type Err = String;

    /// Parses a wire sort string (`downloads`, `trending`, `likes`, or `recent`).
    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value.trim().to_ascii_lowercase().as_str() {
            "" | "downloads" => Ok(Self::Downloads),
            "trending" => Ok(Self::Trending),
            "likes" => Ok(Self::Likes),
            "recent" | "last_modified" => Ok(Self::Recent),
            other => Err(format!(
                "Unsupported sort `{other}`. Use downloads, trending, likes, or recent."
            )),
        }
    }
}

/// One Hugging Face GGUF repository providing downloadable weights for a grouped search result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HubWeightSource {
    pub repo: String,
    pub author: String,
    pub downloads: u64,
    pub likes: u64,
    pub gated: bool,
    pub private: bool,
    pub license: Option<String>,
    pub last_modified: Option<String>,
}

/// Grouped Hugging Face search entry representing one clean model name across GGUF uploaders.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HubWeightGroup {
    pub id: String,
    pub display_name: String,
    pub base_repo: Option<String>,
    pub total_downloads: u64,
    pub max_likes: u64,
    #[serde(default)]
    pub last_modified: Option<String>,
    pub sources: Vec<HubWeightSource>,
}

/// Response payload for `GET /api/weights/search`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HubWeightSearchResponse {
    pub query: String,
    pub results: Vec<HubWeightGroup>,
}

/// Cleaned Hugging Face model card summary and structured GGUF facts for a selected model.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HubWeightCard {
    pub summary: String,
    pub architecture: Option<String>,
    pub parameters: Option<String>,
    pub context_length: Option<u64>,
    pub license: Option<String>,
    pub pipeline_tag: Option<String>,
    pub last_modified: Option<String>,
    pub source_url: String,
}

/// One downloadable GGUF precision variant (single file or grouped split shards) merged across
/// matching Hugging Face repositories for a model.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HubWeightVariant {
    pub weight_id: String,
    #[serde(default)]
    pub repo: String,
    pub quantization: String,
    pub files: Vec<String>,
    pub size_bytes: u64,
    pub download: WeightDownloadState,
}

/// Response payload for `GET /api/weights/search/files`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HubWeightFilesResponse {
    pub repo: String,
    pub variants: Vec<HubWeightVariant>,
    #[serde(default)]
    pub card: Option<HubWeightCard>,
}

/// Validated request payload for `POST /api/weights/download` to start a custom Hugging Face GGUF
/// download.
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
}
