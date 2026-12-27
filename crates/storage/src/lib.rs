//! Local SQLite persistence domain crate powered by Diesel, owning settings, prompt presets,
//! conversations, and ordered chat messages.
//!
//! Exports [`Storage`], [`StorageError`], and [`UserMessageEdit`] with zero HTTP server or UI
//! coupling.

mod conversations;
mod db;
mod error;
mod models;
mod prompt_presets;
mod schema;
mod settings;
mod store;

pub use conversations::UserMessageEdit;
pub use error::StorageError;
pub use store::Storage;
