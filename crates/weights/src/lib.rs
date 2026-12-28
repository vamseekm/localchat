//! Local GGUF weights domain crate backed by `hf-hub` (with Xet chunk-deduplicated transfers)
//! and the standard shared Hugging Face Hub cache (`HF_HUB_CACHE` / `$HF_HOME/hub` /
//! `~/.cache/huggingface/hub`).
//!
//! Exports [`CatalogVariant`], [`CatalogWeight`], [`ResolvedWeights`], [`WeightStore`], and
//! [`WeightError`] with zero HTTP-server or UI dependencies.

mod catalog;
mod download_job;
mod downloader;
mod error;
mod hub;
mod memory;
mod progress;
mod queue;
mod resolved;
mod resume;
mod store;
mod xet;

pub use catalog::{CatalogVariant, CatalogWeight};
pub use error::WeightError;
pub use resolved::ResolvedWeights;
pub use store::WeightStore;
