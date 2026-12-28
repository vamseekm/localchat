//! Local file attachment validation, text and PDF extraction, KV-cache-friendly prompt
//! formatting, and read-only Python sandbox file projection.
//!
//! Exports [`AttachmentError`], [`AttachmentExtractor`], [`ExtractedAttachment`],
//! [`AttachmentPrompt`], [`PromptAttachment`], [`PromptMessage`], [`SandboxAttachment`], and
//! [`SandboxProjection`] with zero HTTP, storage, or inference coupling.

mod error;
mod extract;
mod prompt;
mod sandbox;

pub use error::AttachmentError;
pub use extract::{AttachmentExtractor, ExtractedAttachment};
pub use prompt::{AttachmentPrompt, PromptAttachment, PromptMessage};
pub use sandbox::{SandboxAttachment, SandboxProjection};
