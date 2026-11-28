//! Pure Axum HTTP/SSE adapter crate exposing `/api/health`, `/api/chat`, `/api/weights/*`,
//! `/api/settings`, and `/api/conversations/*` over the `weights`, `inference`, and `storage`
//! domain crates.
//!
//! Exports [`ApiConfig`] for startup wiring and [`ApiServer`] to build the Axum router; holds no
//! direct download client or filesystem I/O.

mod config;
mod handlers;
mod http_error;
mod server;
mod sse;
mod state;
mod validated_json;

pub use config::ApiConfig;
pub use server::{ApiServer, StartupTask};
