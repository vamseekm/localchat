use std::path::PathBuf;

use protocol::WeightsFormat;

/// Verified local cache location for a downloaded GGUF weights entry ready to load into inference.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedWeights {
    pub name: String,
    pub format: WeightsFormat,
    /// Single `.gguf` file path for [`WeightsFormat::Gguf`].
    pub path: PathBuf,
    /// Optional paired Vision (`mmproj`) projector `.gguf` path when cached or linked.
    pub mmproj_path: Option<PathBuf>,
}
