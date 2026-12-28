//! Pure Markdown and standalone HTML conversation export formatters, multi-segment reply parser,
//! and safe download filename helpers.
//!
//! Exports only wire types and cohesive operations for converting saved [`crate::Conversation`]
//! records into downloadable Markdown (`.md`) and standalone print-ready HTML (`.html`) documents
//! without OS or runtime dependencies.

mod filename;
mod html;
mod markdown;
mod segments;
mod types;

pub use segments::ReplySegment;
pub use types::{
    ConversationExporter, ExportConversationQuery, ExportFormat, ExportMode, ExportedConversation,
};
