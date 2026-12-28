//! Embedded in-process GGUF inference domain crate powered by `llama-cpp-2` (with Apple Metal GPU
//! offload on macOS).
//!
//! Exports the minimal [`InferenceEngine`] trait, [`WeightsTarget`] descriptor, [`BoxFuture`]
//! alias, [`UnloadError`], [`ActivityGuard`], [`WeightsLifecycle`], [`ContextWindow`] /
//! [`ContextSelection`] context-window planning, [`CachedPrefixUnit`] / [`ContextPoolConfig`] /
//! [`PrefixReusePlan`] / [`PartialCheckpoint`] / [`PartialCheckpointStore`] /
//! [`PrefixCacheTracker`] KV-cache reuse planning, [`ChatSession`] / [`ChatDelta`] / [`ChatStep`]
//! template-and-stream parser, and [`LlamaCppEngine`].

mod chat_session;
mod context;
mod error;
mod interface;
mod llama_cpp;
mod prefix_cache;
mod prompt;
mod state;
mod stop;
mod utf8;

pub use chat_session::{ChatDelta, ChatSession, ChatStep};
pub use context::{ContextSelection, ContextWindow};
pub use error::UnloadError;
pub use interface::{BoxFuture, InferenceEngine, WeightsTarget};
pub use llama_cpp::LlamaCppEngine;
pub use prefix_cache::{
    CachedPrefixUnit, ContextPoolConfig, PartialCheckpoint, PartialCheckpointStore,
    PrefixCacheTracker, PrefixReusePlan,
};
pub use state::{ActivityGuard, WeightsLifecycle};
