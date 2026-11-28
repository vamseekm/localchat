use protocol::WeightsFormat;

/// Static metadata describing a downloadable GGUF or MLX weights entry in the Hugging Face catalog.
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
    /// Returns the built-in Hugging Face weights catalog containing GGUF and MLX variants of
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
                id: "qwen3.5-0.8b-mlx-4bit".to_string(),
                name: "Qwen3.5 0.8B (MLX)".to_string(),
                format: WeightsFormat::Mlx,
                parameters: "0.8B".to_string(),
                quantization: "4-bit".to_string(),
                license: "Apache 2.0".to_string(),
                repo: "mlx-community/Qwen3.5-0.8B-MLX-4bit".to_string(),
                files: mlx_checkpoint_files(1),
                size_bytes: 645_302_309,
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
                id: "qwen3.6-35b-a3b-mlx-4bit".to_string(),
                name: "Qwen3.6 35B A3B 4-bit (MLX)".to_string(),
                format: WeightsFormat::Mlx,
                parameters: "35B-A3B".to_string(),
                quantization: "4-bit".to_string(),
                license: "Apache 2.0".to_string(),
                repo: "mlx-community/Qwen3.6-35B-A3B-4bit".to_string(),
                files: mlx_checkpoint_files(4),
                size_bytes: 20_422_441_863,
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
            Self {
                id: "inkling-2-mini-mlx-4bit".to_string(),
                name: "Inkling 2 Mini 4-bit (MLX)".to_string(),
                format: WeightsFormat::Mlx,
                parameters: "26.4B-A3.4B".to_string(),
                quantization: "4-bit".to_string(),
                license: "Apache 2.0".to_string(),
                repo: "mlx-community/Inkling-2-Mini-4bit".to_string(),
                files: mlx_checkpoint_files(4),
                size_bytes: 17_334_678_719,
            },
        ]
    }
}

/// Builds the required Hugging Face file list for a single-file (`shards == 1`) or multi-shard
/// MLX safetensors checkpoint.
fn mlx_checkpoint_files(shards: usize) -> Vec<String> {
    let mut files = vec![
        "config.json".to_string(),
        "tokenizer.json".to_string(),
        "tokenizer_config.json".to_string(),
        "chat_template.jinja".to_string(),
        "model.safetensors.index.json".to_string(),
    ];
    if shards <= 1 {
        files.push("model.safetensors".to_string());
    } else {
        for idx in 1..=shards {
            files.push(format!("model-{idx:05}-of-{shards:05}.safetensors"));
        }
    }
    files
}
