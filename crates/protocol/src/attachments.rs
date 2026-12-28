//! Shared wire DTOs and conservative size limits for local chat file attachments.

use std::str::FromStr;

use serde::{Deserialize, Serialize};

/// Maximum number of attachments permitted on a single user message (`5`).
pub const ATTACHMENT_MAX_FILES_PER_MESSAGE: usize = 5;

/// Maximum raw upload size in bytes for text, code, Markdown, JSON, and CSV files (`2 MiB`).
pub const ATTACHMENT_MAX_TEXT_UPLOAD_BYTES: usize = 2 * 1024 * 1024;

/// Maximum raw upload size in bytes for PDF uploads (`10 MiB`).
pub const ATTACHMENT_MAX_PDF_UPLOAD_BYTES: usize = 10 * 1024 * 1024;

/// Maximum raw upload size in bytes for a single image upload (`10 MiB`).
pub const ATTACHMENT_MAX_IMAGE_UPLOAD_BYTES: usize = 10 * 1024 * 1024;

/// Maximum width or height in pixels accepted for an uploaded image (`8192 px`).
pub const ATTACHMENT_MAX_IMAGE_SIDE_PX: u32 = 8192;

/// Maximum total pixel count (`width * height`) accepted for an uploaded image (`25 MP`).
pub const ATTACHMENT_MAX_IMAGE_PIXELS: u64 = 25_000_000;

/// Maximum combined stored image byte size across all images attached to one message (`20 MiB`).
pub const ATTACHMENT_MAX_TOTAL_IMAGE_BYTES: usize = 20 * 1024 * 1024;

/// Maximum stored extracted UTF-8 text length in bytes per attachment (`2 MiB`).
pub const ATTACHMENT_MAX_EXTRACTED_BYTES: usize = 2 * 1024 * 1024;

/// Maximum combined stored extracted UTF-8 text length in bytes across all attachments on one
/// message (`5 MiB`).
pub const ATTACHMENT_MAX_TOTAL_EXTRACTED_BYTES: usize = 5 * 1024 * 1024;

/// Maximum number of pages accepted when extracting text from a PDF (`200`).
pub const ATTACHMENT_MAX_PDF_PAGES: u32 = 200;

/// Maximum character length allowed for a sanitized attachment filename (`180`).
pub const ATTACHMENT_MAX_FILENAME_CHARS: usize = 180;

/// Canonical read-only virtual directory exposing attached data files inside the Python sandbox.
pub const ATTACHMENT_SANDBOX_DIR: &str = "/attachments";

/// Supported file categories for local chat attachments.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AttachmentKind {
    Code,
    Text,
    Markdown,
    Json,
    Csv,
    Pdf,
    Image,
}

impl AttachmentKind {
    /// Returns the canonical wire and storage string for this attachment kind.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Code => "code",
            Self::Text => "text",
            Self::Markdown => "markdown",
            Self::Json => "json",
            Self::Csv => "csv",
            Self::Pdf => "pdf",
            Self::Image => "image",
        }
    }

    /// Returns `true` when this attachment kind should be exposed read-only under
    /// [`ATTACHMENT_SANDBOX_DIR`] inside the embedded Python sandbox (`false` for PDFs and images).
    pub fn is_sandbox_data_file(self) -> bool {
        !matches!(self, Self::Pdf | Self::Image)
    }

    /// Returns `true` when this attachment stores a binary image payload.
    pub fn is_image(self) -> bool {
        matches!(self, Self::Image)
    }
}

impl FromStr for AttachmentKind {
    type Err = String;

    /// Parses a canonical attachment kind string (`"code"`, `"text"`, `"markdown"`, `"json"`,
    /// `"csv"`, `"pdf"`, or `"image"`, case-insensitive).
    ///
    /// # Errors
    /// Returns an error message when `value` does not match a supported [`AttachmentKind`].
    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value.trim().to_ascii_lowercase().as_str() {
            "code" => Ok(Self::Code),
            "text" => Ok(Self::Text),
            "markdown" => Ok(Self::Markdown),
            "json" => Ok(Self::Json),
            "csv" => Ok(Self::Csv),
            "pdf" => Ok(Self::Pdf),
            "image" => Ok(Self::Image),
            other => Err(format!("unknown attachment kind `{other}`")),
        }
    }
}

/// Compact metadata describing one staged or message-bound attachment without its full extracted
/// body text or binary image payload.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttachmentSummary {
    pub id: String,
    pub filename: String,
    pub kind: AttachmentKind,
    pub media_type: String,
    pub size_bytes: u64,
    pub extracted_chars: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page_count: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image_width: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image_height: Option<u32>,
    #[serde(default)]
    pub truncated: bool,
    pub created_at: i64,
}

/// Full attachment payload returned by `GET /api/attachments/{id}` for read-only text preview.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttachmentDetail {
    pub summary: AttachmentSummary,
    pub content_text: String,
}
