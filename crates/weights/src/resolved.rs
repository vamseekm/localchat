use std::path::PathBuf;

use protocol::WeightsFormat;

/// Verified local cache location for a downloaded weights entry ready to load into inference.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedWeights {
    pub name: String,
    pub format: WeightsFormat,
    /// Single `.gguf` file path for [`WeightsFormat::Gguf`], or snapshot directory for
    /// [`WeightsFormat::Mlx`].
    pub path: PathBuf,
}
