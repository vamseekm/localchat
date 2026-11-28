//! Target-independent UI state models, reducers, and display formatters shared across desktop and
//! WebAssembly views.
//!
//! Splits state by domain (`navigation`, `chat`, `thinking`, `conversations`, `weights`, and
//! `settings`) with zero GPUI or transport coupling.

mod chat;
mod conversations;
mod navigation;
mod settings;
mod thinking;
mod weights;

pub use chat::{ChatState, ConnectionState, DisplayMessage};
pub use conversations::{ConversationsState, current_unix_ms};
pub use navigation::ActivePage;
pub use settings::SettingsState;
pub use thinking::{ThinkingPreview, thinking_tail_preview};
pub use weights::{
    WeightsState, download_progress_percent, download_progress_ratio, format_bytes, format_speed,
};
