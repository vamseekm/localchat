//! Target-agnostic wire contract shared between the `lchat` server (`api`, `weights`, `inference`)
//! and the GPUI frontend (`ui` on native macOS and `wasm32-unknown-unknown`).
//!
//! Exports JSON DTOs for chat, health, and weights endpoints, plus the [`sse`] line-parsing
//! module.

mod chat;
pub mod sse;
mod weights;

pub use chat::{ChatMessage, ChatRequest, EngineStatus, HealthResponse, Role, StreamEvent};
pub use weights::{WeightDownloadState, WeightRecord, WeightsFormat, WeightsResponse};
