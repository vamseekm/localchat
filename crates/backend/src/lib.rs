//! Static web asset attachment library for the self-contained `localchat` server binary.
//!
//! Exports [`WebAssets`] to serve the compiled-in SvelteKit bundle with gzip compression
//! and SPA fallback.

mod web_assets;

pub use web_assets::WebAssets;
