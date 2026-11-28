//! Pure Axum HTTP/SSE adapter crate exposing `/api/health`, `/api/chat`, and `/api/weights/*`
//! over the `weights` and `inference` domain crates.
//!
//! Exports [`ApiConfig`] for startup wiring and [`ApiServer`] to build the Axum router; holds no
//! direct download client or filesystem I/O.

mod config;
mod handlers;
mod http_error;
mod server;
mod state;

pub use config::ApiConfig;
pub use server::ApiServer;
