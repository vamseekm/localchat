use protocol::WeightsFormat;

use crate::hub::{custom_entry_display_name, deterministic_weight_id};

/// Static metadata describing a downloadable GGUF weights entry in the Hugging Face catalog.
#[derive(Debug, Clone)]
pub struct CatalogWeight {
    pub id: String,
    pub name: String,
    pub format: WeightsFormat,
    pub parameters: String,
    pub quantization: String,
    pub license: String,
    pub repo: String,
    pub files: Vec<String>,
    pub size_bytes: u64,
}

impl CatalogWeight {
    /// Returns the built-in Hugging Face weights catalog containing GGUF variants of
    /// `Qwen3.5 0.8B`, `Qwen3.6 35B A3B` (4-bit and 8-bit), and `Inkling 2 Mini` (4-bit and
    /// 8-bit).
    pub fn defaults() -> Vec<Self> {
        vec![
            Self {
                id: "qwen3.5-0.8b-gguf-q4_k_m".to_string(),
                name: "Qwen3.5 0.8B (GGUF)".to_string(),
                format: WeightsFormat::Gguf,
                parameters: "0.8B".to_string(),
                quantization: "Q4_K_M".to_string(),
                license: "Apache 2.0".to_string(),
                repo: "unsloth/Qwen3.5-0.8B-GGUF".to_string(),
                files: vec!["Qwen3.5-0.8B-Q4_K_M.gguf".to_string()],
                size_bytes: 532_517_120,
            },
            Self {
                id: "qwen3.6-35b-a3b-gguf-ud-q4_k_m".to_string(),
                name: "Qwen3.6 35B A3B 4-bit (GGUF)".to_string(),
                format: WeightsFormat::Gguf,
                parameters: "35B-A3B".to_string(),
                quantization: "UD-Q4_K_M".to_string(),
                license: "Apache 2.0".to_string(),
                repo: "unsloth/Qwen3.6-35B-A3B-GGUF".to_string(),
                files: vec!["Qwen3.6-35B-A3B-UD-Q4_K_M.gguf".to_string()],
                size_bytes: 22_134_528_992,
            },
            Self {
                id: "qwen3.6-35b-a3b-gguf-q8_0".to_string(),
                name: "Qwen3.6 35B A3B 8-bit (GGUF)".to_string(),
                format: WeightsFormat::Gguf,
                parameters: "35B-A3B".to_string(),
                quantization: "Q8_0".to_string(),
                license: "Apache 2.0".to_string(),
                repo: "unsloth/Qwen3.6-35B-A3B-GGUF".to_string(),
                files: vec!["Qwen3.6-35B-A3B-Q8_0.gguf".to_string()],
                size_bytes: 36_903_140_320,
            },
            Self {
                id: "inkling-2-mini-gguf-ud-q4_k_m".to_string(),
                name: "Inkling 2 Mini 4-bit (GGUF)".to_string(),
                format: WeightsFormat::Gguf,
                parameters: "26.4B-A3.4B".to_string(),
                quantization: "UD-Q4_K_M".to_string(),
                license: "Apache 2.0".to_string(),
                repo: "unsloth/Inkling-2-Mini-GGUF".to_string(),
                files: vec!["Inkling-2-Mini-UD-Q4_K_M.gguf".to_string()],
                size_bytes: 16_610_544_608,
            },
            Self {
                id: "inkling-2-mini-gguf-ud-q8_k_xl".to_string(),
                name: "Inkling 2 Mini 8-bit (GGUF)".to_string(),
                format: WeightsFormat::Gguf,
                parameters: "26.4B-A3.4B".to_string(),
                quantization: "UD-Q8_K_XL".to_string(),
                license: "Apache 2.0".to_string(),
                repo: "unsloth/Inkling-2-Mini-GGUF".to_string(),
                files: vec!["Inkling-2-Mini-UD-Q8_K_XL.gguf".to_string()],
                size_bytes: 22_867_452_896,
            },
        ]
    }

    /// Constructs a dynamically registered or cache-discovered custom Hugging Face GGUF entry
    /// with a deterministic ID and collision-free display name.
    pub(crate) fn custom_gguf(
        repo: String,
        display_name: Option<&str>,
        quantization: String,
        license: String,
        files: Vec<String>,
        size_bytes: u64,
    ) -> Self {
        let id = deterministic_weight_id(&repo, &files, &quantization);
        let name = custom_entry_display_name(&repo, display_name, &quantization);
        Self {
            id,
            name,
            format: WeightsFormat::Gguf,
            parameters: String::new(),
            quantization,
            license,
            repo,
            files,
            size_bytes,
        }
    }
}
