//! Embedded in-process GGUF inference domain crate powered by `llama-cpp-2` (with Apple Metal GPU
//! offload on macOS).
//!
//! Exports the minimal [`InferenceEngine`] trait, [`WeightsTarget`] descriptor, [`BoxFuture`]
//! alias, [`UnloadError`], [`ActivityGuard`], [`WeightsLifecycle`], [`ContextWindow`] /
//! [`ContextSelection`] context-window planning, [`ChatSession`] / [`ChatDelta`] / [`ChatToolCall`]
//! template-and-stream parser, and [`LlamaCppEngine`].

mod chat_session;
mod context;
mod error;
mod interface;
mod llama_cpp;
mod prompt;
mod state;
mod utf8;

pub use chat_session::{ChatDelta, ChatSession, ChatToolCall};
pub use context::{ContextSelection, ContextWindow};
pub use error::UnloadError;
pub use interface::{BoxFuture, InferenceEngine, WeightsTarget};
pub use llama_cpp::LlamaCppEngine;
pub use state::{ActivityGuard, WeightsLifecycle};
