//! Shared GPUI frontend compiled for both native macOS desktop and browser WebAssembly
//! (`wasm32-unknown-unknown`).
//!
//! Exports [`LchatApp`] to launch the UI alongside the target-independent [`client`], [`input`],
//! and [`state`] modules.

mod app;
pub mod client;
pub mod input;
pub mod state;
mod theme;
mod views;

pub use app::LchatApp;
