//! Pure Axum HTTP/SSE adapter crate exposing `/api/health`, `/api/attachments/*`, `/api/chat`,
//! `/api/weights/*`, `/api/settings`, `/api/mcp-servers/*`, `/api/conversations/*`,
//! `/api/sandbox/*`, and optional loopback-only OpenAI-compatible `/v1/*` routes over the
//! `attachments`, `weights`, `inference`, `tools`, `sandbox`, and `storage` domain crates.
//!
//! Exports [`ApiConfig`] for startup wiring, [`ApiServer`] to build the Axum router, and
//! [`StartupTask`] / [`ShutdownTask`] lifecycle futures; holds no direct download client or
//! filesystem I/O.

mod attachment_context;
mod config;
mod handlers;
mod http_error;
mod loopback;
mod openai;
mod persisting_stream;
mod server;
mod sse;
mod state;
mod validated_json;
mod validated_query;

pub use config::ApiConfig;
pub use server::{ApiServer, ShutdownTask, StartupTask};
