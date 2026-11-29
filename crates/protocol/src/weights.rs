use serde::{Deserialize, Serialize};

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
    Downloaded {
        size_bytes: u64,
    },
    Failed {
        message: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WeightRecord {
    pub id: String,
    pub name: String,
    pub format: WeightsFormat,
    pub parameters: String,
    pub quantization: String,
    pub license: String,
    pub repo: String,
    pub files: Vec<String>,
    pub size_bytes: u64,
    pub download: WeightDownloadState,
    pub active: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WeightsResponse {
    pub weights_dir: String,
    pub weights: Vec<WeightRecord>,
}
