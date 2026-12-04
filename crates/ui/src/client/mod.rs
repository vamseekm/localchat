//! Cross-target HTTP JSON and SSE streaming client for talking to `crates/api` endpoints.
//!
//! Shares all typed endpoint definitions ([`endpoints`]) and SSE framing ([`sse`]) across targets,
//! delegating only low-level transport and stream cancellation to `native` (`reqwest` + Tokio) or
//! `wasm` (browser `fetch` + `ReadableStream` + `AbortController`).

mod endpoints;
#[cfg(not(target_family = "wasm"))]
mod native;
mod sse;
#[cfg(target_family = "wasm")]
mod wasm;

pub use endpoints::{
    cancel_weight_download, create_conversation, delete_conversation, delete_weight,
    fetch_conversation, fetch_conversations, fetch_hub_weight_files, fetch_settings, fetch_weights,
    fetch_weights_status, load_weight, patch_settings, pause_weight_download, rename_conversation,
    search_hub_weights, start_hub_weight_download, start_weight_download,
    stream_conversation_message,
};
#[cfg(not(target_family = "wasm"))]
pub use native::AbortGuard;
pub use sse::{SseChunkParser, endpoint_url};
#[cfg(target_family = "wasm")]
pub use wasm::AbortGuard;
