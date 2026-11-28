//! Cross-target HTTP JSON and SSE streaming client for talking to `crates/api` endpoints.
//!
//! Selects the `reqwest` + Tokio implementation on native targets and the browser `fetch` +
//! `ReadableStream` + `AbortController` implementation on `wasm32`, sharing [`SseChunkParser`] and
//! [`endpoint_url`].

#[cfg(not(target_family = "wasm"))]
mod native;
mod sse;
#[cfg(target_family = "wasm")]
mod wasm;

#[cfg(not(target_family = "wasm"))]
pub use native::{
    AbortGuard, cancel_weight_download, delete_weight, fetch_health, fetch_weights, load_weight,
    start_weight_download, stream_chat,
};
pub use sse::{SseChunkParser, endpoint_url};
#[cfg(target_family = "wasm")]
pub use wasm::{
    AbortGuard, cancel_weight_download, delete_weight, fetch_health, fetch_weights, load_weight,
    start_weight_download, stream_chat,
};
