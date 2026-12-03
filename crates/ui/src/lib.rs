//! Shared GPUI frontend compiled for both native macOS desktop and browser WebAssembly
//! (`wasm32-unknown-unknown`).
//!
//! Exports [`LchatApp`] to launch the UI alongside the target-independent [`client`], [`input`],
//! and [`state`] modules.

mod app;
mod browser;
pub mod client;
mod components;
pub mod input;
mod screens;
pub mod state;
mod theme;

pub use app::LchatApp;
