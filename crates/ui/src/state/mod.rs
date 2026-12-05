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

pub use chat::{ChatState, ComposerWeightsLabel, ConnectionState, DisplayMessage};
pub use conversations::{ConversationGroup, ConversationsState, current_unix_ms};
pub use navigation::{ActivePage, AppRoute, LoadStatus};
pub use settings::{SettingsSaveState, SettingsState, ToggleSettingField};
pub use thinking::{ThinkingPreview, thinking_tail_preview};
pub use weights::{
    GroupDetailState, HubSearchStatus, WeightAction, WeightSummary, WeightsSearchState,
    WeightsState, card_source_repo, download_progress_percent, download_progress_ratio,
    format_bytes, format_compact_count, format_context_length, format_eta, format_group_publishers,
    format_speed, format_weight_metadata, primary_group_repo,
};
