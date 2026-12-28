use std::str::FromStr;

use garde::Validate;
use serde::{Deserialize, Serialize};

use crate::{
    export::{filename, html, markdown},
    storage::Conversation,
    validate,
};

/// Supported end-user file formats produced by `GET /api/conversations/{id}/export`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ExportFormat {
    #[default]
    Markdown,
    Html,
}

impl ExportFormat {
    /// Returns the canonical lowercase query and wire identifier (`"markdown"` or `"html"`).
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Markdown => "markdown",
            Self::Html => "html",
        }
    }

    /// Returns the lowercase file extension without a leading dot (`"md"` or `"html"`).
    pub fn extension(self) -> &'static str {
        match self {
            Self::Markdown => "md",
            Self::Html => "html",
        }
    }

    /// Returns the UTF-8 HTTP `Content-Type` header value for this export format.
    pub fn content_type(self) -> &'static str {
        match self {
            Self::Markdown => "text/markdown; charset=utf-8",
            Self::Html => "text/html; charset=utf-8",
        }
    }
}

impl FromStr for ExportFormat {
    type Err = String;

    /// Parses `"markdown"` or `"html"` (case-insensitive) into an [`ExportFormat`].
    ///
    /// # Errors
    /// Returns an error message when `value` is not a supported export format.
    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value.trim().to_ascii_lowercase().as_str() {
            "markdown" => Ok(Self::Markdown),
            "html" => Ok(Self::Html),
            other => Err(format!("unsupported export format `{other}`")),
        }
    }
}

/// Rendering mode for exported documents.
///
/// [`ExportMode::Print`] applies print-ready white-paper styling and expanded disclosures to HTML
/// exports for PDF preview and browser print-to-PDF workflows.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ExportMode {
    #[default]
    Standard,
    Print,
}

impl FromStr for ExportMode {
    type Err = String;

    /// Parses `"standard"` or `"print"` (case-insensitive) into an [`ExportMode`].
    ///
    /// # Errors
    /// Returns an error message when `value` is not a supported export mode.
    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value.trim().to_ascii_lowercase().as_str() {
            "standard" => Ok(Self::Standard),
            "print" => Ok(Self::Print),
            other => Err(format!("unsupported export mode `{other}`")),
        }
    }
}

/// Validated query parameters accepted by `GET /api/conversations/{id}/export`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, Validate)]
pub struct ExportConversationQuery {
    #[serde(default)]
    #[garde(skip)]
    pub format: ExportFormat,
    #[serde(default)]
    #[garde(custom(validate::export_mode_for_format(self.format)))]
    pub mode: ExportMode,
}

/// Formatted export artifact ready to serve over HTTP with safe download headers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportedConversation {
    pub format: ExportFormat,
    pub mode: ExportMode,
    pub filename: String,
    pub content_type: &'static str,
    pub content_disposition: String,
    pub body: String,
}

/// Stateless formatter turning a persisted [`Conversation`] into downloadable Markdown or
/// standalone print-ready HTML.
pub struct ConversationExporter;

impl ConversationExporter {
    /// Formats `conversation` in the requested `format` and `mode`, computing safe download
    /// metadata (`filename`, `content_type`, and RFC 5987 `content_disposition`) alongside the
    /// rendered UTF-8 document body.
    pub fn export(
        conversation: &Conversation,
        format: ExportFormat,
        mode: ExportMode,
    ) -> ExportedConversation {
        let (download_name, content_disposition) =
            filename::build_download_headers(&conversation.title, format);
        let body = match format {
            ExportFormat::Markdown => markdown::render_markdown(conversation),
            ExportFormat::Html => html::render_html(conversation, mode),
        };
        ExportedConversation {
            format,
            mode,
            filename: download_name,
            content_type: format.content_type(),
            content_disposition,
            body,
        }
    }
}
