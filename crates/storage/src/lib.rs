//! Local SQLite persistence domain crate powered by Diesel, owning settings, prompt presets,
//! linked local weights, conversations, ordered chat messages, and file attachments.
//!
//! Exports [`Storage`], [`StorageError`], [`NewLocalWeight`], [`NewAttachment`],
//! [`StoredAttachment`], and [`UserMessageEdit`] with zero HTTP server or UI coupling.

mod attachments;
mod conversations;
mod db;
mod error;
mod local_weights;
mod models;
mod prompt_presets;
mod schema;
mod settings;
mod store;

pub use attachments::{NewAttachment, StoredAttachment};
pub use conversations::UserMessageEdit;
pub use error::StorageError;
pub use local_weights::NewLocalWeight;
pub use store::Storage;
