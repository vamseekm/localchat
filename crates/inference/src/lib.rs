//! Embedded in-process inference domain crate supporting GGUF weights via `llama-cpp-2` (with
//! Apple Metal GPU offload on macOS) and MLX safetensors plus `inkling2`/`inkling2_loop` GGUF
//! weights via `oxinfer` (with runtime Metal GPU acceleration).
//!
//! Exports the minimal [`InferenceEngine`] trait, [`WeightsTarget`] descriptor, [`BoxFuture`]
//! alias, [`EngineRouter`], [`LlamaCppEngine`], and [`OxinferEngine`].

mod gguf;
mod interface;
mod llama_cpp;
mod oxinfer;
mod prompt;
mod router;
mod state;
mod utf8;

pub use interface::{BoxFuture, InferenceEngine, WeightsTarget};
pub use llama_cpp::LlamaCppEngine;
pub use oxinfer::OxinferEngine;
pub use router::EngineRouter;
