use protocol::WeightsFormat;

use crate::hub::{
    ascii_slug, clean_display_name, custom_entry_display_name, deterministic_weight_id,
    non_empty_trimmed,
};

/// Static metadata for one downloadable GGUF quantization variant of a [`CatalogWeight`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogVariant {
    pub id: String,
    pub quantization: String,
    pub repo: String,
    pub files: Vec<String>,
    pub size_bytes: u64,
}

/// Static metadata describing one GGUF weights model and its selectable quantization variants.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogWeight {
    pub id: String,
    pub name: String,
    pub format: WeightsFormat,
    pub parameters: String,
    pub license: String,
    pub variants: Vec<CatalogVariant>,
}

/// Internal flattened lookup record pairing one [`CatalogVariant`] with its owning model metadata
/// and unique inference display label.
#[derive(Debug, Clone)]
pub(crate) struct VariantEntry {
    pub(crate) model_name: String,
    pub(crate) format: WeightsFormat,
    pub(crate) license: String,
    pub(crate) variant: CatalogVariant,
    pub(crate) active_label: String,
}

impl CatalogWeight {
    /// Returns the built-in Hugging Face weights catalog containing `Qwen3.5 0.8B` with selectable
    /// `Q4_K_M` (4-bit) and `Q8_0` (8-bit) GGUF variants.
    pub fn defaults() -> Vec<Self> {
        let repo = "unsloth/Qwen3.5-0.8B-GGUF";
        vec![Self {
            id: "qwen3.5-0.8b".to_string(),
            name: "Qwen3.5 0.8B".to_string(),
            format: WeightsFormat::Gguf,
            parameters: "0.8B".to_string(),
            license: "Apache 2.0".to_string(),
            variants: vec![
                CatalogVariant {
                    id: "qwen3.5-0.8b-gguf-q4_k_m".to_string(),
                    quantization: "Q4_K_M".to_string(),
                    repo: repo.to_string(),
                    files: vec!["Qwen3.5-0.8B-Q4_K_M.gguf".to_string()],
                    size_bytes: 532_517_120,
                },
                CatalogVariant {
                    id: "qwen3.5-0.8b-gguf-q8_0".to_string(),
                    quantization: "Q8_0".to_string(),
                    repo: repo.to_string(),
                    files: vec!["Qwen3.5-0.8B-Q8_0.gguf".to_string()],
                    size_bytes: 811_843_840,
                },
            ],
        }]
    }

    /// Returns the unique active-weights display label for a built-in `variant` of this model.
    pub(crate) fn active_label(&self, variant: &CatalogVariant) -> String {
        format_builtin_active_label(&self.name, &variant.quantization)
    }

    /// Converts one built-in `variant` belonging to this model into an internal [`VariantEntry`].
    pub(crate) fn variant_entry(&self, variant: &CatalogVariant) -> VariantEntry {
        VariantEntry {
            model_name: self.name.clone(),
            format: self.format,
            license: self.license.clone(),
            variant: variant.clone(),
            active_label: self.active_label(variant),
        }
    }
}

impl VariantEntry {
    /// Constructs a dynamically registered or cache-discovered custom Hugging Face GGUF variant
    /// with a deterministic variant ID, clean model name, and collision-free active label.
    pub(crate) fn custom_gguf(
        repo: String,
        display_name: Option<&str>,
        quantization: String,
        license: String,
        files: Vec<String>,
        size_bytes: u64,
    ) -> Self {
        let model_name = non_empty_trimmed(display_name)
            .map(str::to_string)
            .unwrap_or_else(|| clean_display_name(&repo));
        let id = deterministic_weight_id(&repo, &files, &quantization);
        let active_label = custom_entry_display_name(&repo, Some(&model_name), &quantization);
        Self {
            model_name,
            format: WeightsFormat::Gguf,
            license,
            variant: CatalogVariant {
                id,
                quantization,
                repo,
                files,
                size_bytes,
            },
            active_label,
        }
    }
}

/// Normalizes a model display name into a case-insensitive grouping key.
pub(crate) fn model_group_key(name: &str) -> String {
    name.trim().to_ascii_lowercase()
}

/// Builds a deterministic URL-safe model group ID for a dynamic Hugging Face model name.
pub(crate) fn model_group_id(name: &str) -> String {
    let clean = ascii_slug(name, usize::MAX);
    if clean.is_empty() {
        "model--custom".to_string()
    } else {
        format!("model--{clean}")
    }
}

/// Builds a distinct active-weights display label for a built-in model variant.
fn format_builtin_active_label(model_name: &str, quantization: &str) -> String {
    let quant = quantization.trim();
    if quant.is_empty() {
        model_name.to_string()
    } else {
        format!("{model_name} · {quant}")
    }
}
