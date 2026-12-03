//! Target-agnostic wire contract shared between the `lchat` server (`api`, `storage`, `weights`,
//! `inference`) and the GPUI frontend (`ui` on native macOS and `wasm32-unknown-unknown`).
//!
//! Exports JSON DTOs for chat, health, weights, settings, and conversation endpoints, plus the
//! [`sse`] line-parsing module.

mod chat;
pub mod sse;
mod storage;
mod thinking;
mod validate;
mod weights;

pub use chat::{
    ChatMessage, ChatRequest, EngineStatus, HealthResponse, Role, StreamEvent, WeightHealthResponse,
};
pub use storage::{
    Conversation, ConversationSummary, CreateConversationRequest, DEFAULT_CONVERSATION_TITLE,
    DEFAULT_ENABLE_THINKING, DEFAULT_TEMPERATURE, DEFAULT_TOP_P, GenerationParams,
    SendConversationMessageRequest, Settings, SettingsPatch, StoredMessage, TEMPERATURE_MAX,
    TEMPERATURE_MIN, TOP_P_MAX, TOP_P_MIN, UpdateConversationRequest,
};
pub use thinking::{ParsedMessage, THINK_CLOSE_TAG, THINK_OPEN_TAG};
pub use weights::{
    DownloadHubWeightRequest, HubWeightCard, HubWeightFilesResponse, HubWeightGroup,
    HubWeightSearchResponse, HubWeightSort, HubWeightSource, HubWeightVariant, WeightDownloadState,
    WeightRecord, WeightVariant, WeightsFormat, WeightsResponse,
};
