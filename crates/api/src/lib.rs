//! Pure Axum HTTP/SSE adapter crate exposing `/api/health`, `/api/attachments/*`, `/api/chat`,
//! `/api/weights/*`, `/api/settings`, `/api/conversations/*`, and `/api/sandbox/*` over the
//! `attachments`, `weights`, `inference`, `sandbox`, and `storage` domain crates.
//!
//! Exports [`ApiConfig`] for startup wiring and [`ApiServer`] to build the Axum router; holds no
//! direct download client or filesystem I/O.

mod attachment_context;
mod config;
mod handlers;
mod http_error;
mod persisting_stream;
mod server;
mod sse;
mod state;
mod tool_loop;
mod validated_json;

pub use config::ApiConfig;
pub use server::{ApiServer, StartupTask};
