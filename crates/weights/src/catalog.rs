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
    /// Returns the built-in Hugging Face weights catalog containing both GGUF (`Q4_K_M`) and MLX
    /// (`4-bit`) variants of `Qwen3.5 0.8B`.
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
                files: vec![
                    "config.json".to_string(),
                    "tokenizer.json".to_string(),
                    "tokenizer_config.json".to_string(),
                    "chat_template.jinja".to_string(),
                    "model.safetensors.index.json".to_string(),
                    "model.safetensors".to_string(),
                ],
                size_bytes: 645_302_309,
            },
        ]
    }
}
