//! Target-agnostic wire contract shared between the `lchat` server (`api`, `storage`, `weights`,
//! `inference`) and the GPUI frontend (`ui` on native macOS and `wasm32-unknown-unknown`).
//!
//! Exports JSON DTOs for chat, health, weights, settings, and conversation endpoints, plus the
//! [`sse`] line-parsing module.

mod chat;
pub mod sse;
mod storage;
mod validate;
mod weights;

pub use chat::{ChatMessage, ChatRequest, EngineStatus, HealthResponse, Role, StreamEvent};
pub use storage::{
    Conversation, ConversationSummary, CreateConversationRequest, DEFAULT_TEMPERATURE,
    DEFAULT_TOP_P, GenerationParams, SendConversationMessageRequest, Settings, SettingsPatch,
    StoredMessage, UpdateConversationRequest,
};
pub use weights::{WeightDownloadState, WeightRecord, WeightsFormat, WeightsResponse};
