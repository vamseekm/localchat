//! Static web asset attachment library for the self-contained `lchat` server binary.
//!
//! Exports [`WebAssets`] to serve the compiled-in GPUI WebAssembly bundle with gzip compression
//! and SPA fallback.

mod web_assets;

pub use web_assets::WebAssets;
