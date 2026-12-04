//! Embedded in-process GGUF inference domain crate powered by `llama-cpp-2` (with Apple Metal GPU
//! offload on macOS).
//!
//! Exports the minimal [`InferenceEngine`] trait, [`WeightsTarget`] descriptor, [`BoxFuture`]
//! alias, [`FormattedPrompt`] prompt formatter, and [`LlamaCppEngine`].

mod interface;
mod llama_cpp;
mod prompt;
mod state;
mod utf8;

pub use interface::{BoxFuture, InferenceEngine, WeightsTarget};
pub use llama_cpp::LlamaCppEngine;
pub use prompt::FormattedPrompt;
