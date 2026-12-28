//! Safe filename sanitization, extension allowlisting, UTF-8 text validation, and bounded
//! pure-Rust PDF text extraction.

use std::io::Cursor;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::time::Duration;

use image::{
    GenericImageView, ImageDecoder, ImageFormat, ImageReader, Limits, codecs::jpeg::JpegEncoder,
    metadata::Orientation,
};
use protocol::{
    ATTACHMENT_MAX_EXTRACTED_BYTES, ATTACHMENT_MAX_FILENAME_CHARS, ATTACHMENT_MAX_IMAGE_PIXELS,
    ATTACHMENT_MAX_IMAGE_SIDE_PX, ATTACHMENT_MAX_IMAGE_UPLOAD_BYTES, ATTACHMENT_MAX_PDF_PAGES,
    ATTACHMENT_MAX_PDF_UPLOAD_BYTES, ATTACHMENT_MAX_TEXT_UPLOAD_BYTES, AttachmentKind,
};

use crate::error::AttachmentError;

/// Maximum wall-clock duration permitted for pure-Rust PDF or image decoding (`10 s`).
const EXTRACTION_TIMEOUT: Duration = Duration::from_secs(10);

/// Maximum heap allocation permitted inside the `image` decoder (`256 MiB`).
const IMAGE_DECODER_MAX_ALLOC_BYTES: u64 = 256 * 1024 * 1024;

/// JPEG quality used when transcoding rotated JPEGs or opaque WebP images.
const TRANSCODE_JPEG_QUALITY: u8 = 90;

/// Prefix scan window used to locate the `%PDF-` signature header inside uploaded PDF bytes.
const PDF_HEADER_SCAN_BYTES: usize = 1024;

/// Validated and extracted local file payload ready to persist as a staged attachment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtractedAttachment {
    pub filename: String,
    pub kind: AttachmentKind,
    pub media_type: String,
    pub size_bytes: u64,
    pub extracted_chars: u64,
    pub content_text: String,
    pub content_blob: Option<Vec<u8>>,
    pub page_count: Option<u32>,
    pub image_width: Option<u32>,
    pub image_height: Option<u32>,
    pub truncated: bool,
}

/// Validates uploaded file bytes and extracts normalized UTF-8 text for supported local file
/// formats (code, plain text, Markdown, JSON, CSV, and PDF).
pub struct AttachmentExtractor;

impl AttachmentExtractor {
    /// Sanitizes `filename`, classifies the file strictly from its verified extension allowlist,
    /// enforces size and content safety bounds, and extracts normalized UTF-8 text.
    ///
    /// PDF extraction runs on a blocking worker thread inside a 10-second timeout and unwind
    /// guard so malformed documents never block or crash the server runtime.
    ///
    /// # Errors
    /// Returns:
    /// - [`AttachmentError::InvalidInput`] if `filename` is blank/invalid, `bytes` is empty, a
    ///   PDF lacks a `%PDF-` header, or a PDF exceeds [`ATTACHMENT_MAX_PDF_PAGES`].
    /// - [`AttachmentError::UnsupportedMediaType`] if the file extension is outside the allowlist,
    ///   a text file contains NUL bytes, or a text file is not valid UTF-8.
    /// - [`AttachmentError::PayloadTooLarge`] if `bytes` exceeds the upload cap for its format.
    /// - [`AttachmentError::Unprocessable`] if a PDF is encrypted, unreadable, times out, or
    ///   contains no selectable text.
    /// - [`AttachmentError::Internal`] if the blocking PDF worker fails unexpectedly.
    pub async fn extract(
        filename: &str,
        bytes: Vec<u8>,
    ) -> Result<ExtractedAttachment, AttachmentError> {
        // Sanitize leaf filename and classify format from the extension allowlist before reading data.
        let clean_name = sanitize_filename(filename)?;
        let (kind, media_type) = classify_filename(&clean_name)?;

        if bytes.is_empty() {
            return Err(AttachmentError::InvalidInput("File is empty.".to_string()));
        }

        // Dispatch PDF and image uploads through bounded blocking workers and text uploads inline.
        match kind {
            AttachmentKind::Pdf => extract_pdf(clean_name, media_type, bytes).await,
            AttachmentKind::Image => extract_image(clean_name, bytes).await,
            _ => extract_text_file(clean_name, kind, media_type, bytes),
        }
    }
}

/// Validates and normalizes an uploaded UTF-8 text, code, Markdown, JSON, or CSV file.
fn extract_text_file(
    filename: String,
    kind: AttachmentKind,
    media_type: &'static str,
    bytes: Vec<u8>,
) -> Result<ExtractedAttachment, AttachmentError> {
    let raw_size = bytes.len();
    if raw_size > ATTACHMENT_MAX_TEXT_UPLOAD_BYTES {
        return Err(AttachmentError::PayloadTooLarge(
            "File exceeds the 2 MB limit for text and data files.".to_string(),
        ));
    }
    if bytes.contains(&0) {
        return Err(AttachmentError::UnsupportedMediaType(
            "Binary files are not supported.".to_string(),
        ));
    }

    let raw_text = String::from_utf8(bytes).map_err(|_| {
        AttachmentError::UnsupportedMediaType("File must be valid UTF-8 text.".to_string())
    })?;
    let normalized = normalize_text(&raw_text);
    let (content_text, truncated) = clip_utf8_owned(&normalized, ATTACHMENT_MAX_EXTRACTED_BYTES);
    let extracted_chars = u64::try_from(content_text.chars().count()).unwrap_or(u64::MAX);

    Ok(ExtractedAttachment {
        filename,
        kind,
        media_type: media_type.to_string(),
        size_bytes: u64::try_from(raw_size).unwrap_or(u64::MAX),
        extracted_chars,
        content_text,
        content_blob: None,
        page_count: None,
        image_width: None,
        image_height: None,
        truncated,
    })
}

/// Validates and normalizes an uploaded PNG, JPEG, WebP, or GIF image on a blocking worker thread
/// under a wall-clock timeout and panic guard.
///
/// Validates magic bytes and header dimensions before full pixel decode, applies EXIF orientation,
/// and transcodes WebP, GIF, and rotated images to upright PNG or JPEG so stored bytes render
/// identically in the browser and in `llama.cpp` `mtmd` (`stb_image`).
async fn extract_image(
    filename: String,
    bytes: Vec<u8>,
) -> Result<ExtractedAttachment, AttachmentError> {
    if bytes.len() > ATTACHMENT_MAX_IMAGE_UPLOAD_BYTES {
        return Err(AttachmentError::PayloadTooLarge(
            "Image exceeds the 10 MB size limit.".to_string(),
        ));
    }

    let task = tokio::task::spawn_blocking(move || extract_image_blocking(bytes));
    let outcome = match tokio::time::timeout(EXTRACTION_TIMEOUT, task).await {
        Ok(Ok(result)) => result?,
        Ok(Err(join_err)) => {
            return Err(AttachmentError::Internal(format!(
                "Image processing worker failed: {join_err}"
            )));
        }
        Err(_) => {
            return Err(AttachmentError::Unprocessable(
                "Timed out while processing image.".to_string(),
            ));
        }
    };

    let size_bytes = u64::try_from(outcome.bytes.len()).unwrap_or(u64::MAX);
    Ok(ExtractedAttachment {
        filename,
        kind: AttachmentKind::Image,
        media_type: outcome.media_type.to_string(),
        size_bytes,
        extracted_chars: 0,
        content_text: String::new(),
        content_blob: Some(outcome.bytes),
        page_count: None,
        image_width: Some(outcome.width),
        image_height: Some(outcome.height),
        truncated: false,
    })
}

struct ImageExtractionResult {
    bytes: Vec<u8>,
    media_type: &'static str,
    width: u32,
    height: u32,
}

/// Validates image magic bytes, header dimensions, and full pixel decode, applying EXIF
/// orientation and transcoding WebP, GIF, or rotated images into upright PNG or JPEG inside
/// [`catch_unwind`].
fn extract_image_blocking(bytes: Vec<u8>) -> Result<ImageExtractionResult, AttachmentError> {
    let guarded = catch_unwind(AssertUnwindSafe(
        || -> Result<ImageExtractionResult, AttachmentError> {
            // 1. Validate magic bytes independent of the filename extension.
            let format = image::guess_format(&bytes).map_err(|_| {
                AttachmentError::UnsupportedMediaType(
                    "File is not a valid PNG, JPEG, WebP, or GIF image.".to_string(),
                )
            })?;
            if !matches!(
                format,
                ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::WebP | ImageFormat::Gif
            ) {
                return Err(AttachmentError::UnsupportedMediaType(
                    "Unsupported image format. Attach PNG, JPEG, WebP, or GIF images.".to_string(),
                ));
            }

            // 2. Inspect header dimensions and EXIF orientation BEFORE full pixel decode.
            let mut limits = Limits::default();
            limits.max_image_width = Some(ATTACHMENT_MAX_IMAGE_SIDE_PX);
            limits.max_image_height = Some(ATTACHMENT_MAX_IMAGE_SIDE_PX);
            limits.max_alloc = Some(IMAGE_DECODER_MAX_ALLOC_BYTES);

            let mut reader = ImageReader::with_format(Cursor::new(bytes.as_slice()), format);
            reader.limits(limits);
            let mut decoder = reader.into_decoder().map_err(|err| match err {
                image::ImageError::Limits(_) => AttachmentError::InvalidInput(format!(
                    "Image exceeds the {ATTACHMENT_MAX_IMAGE_SIDE_PX} px maximum side limit."
                )),
                _ => AttachmentError::Unprocessable("Could not read this image file.".to_string()),
            })?;
            let (raw_width, raw_height) = decoder.dimensions();
            if raw_width == 0 || raw_height == 0 {
                return Err(AttachmentError::Unprocessable(
                    "Image has zero dimensions.".to_string(),
                ));
            }
            if raw_width > ATTACHMENT_MAX_IMAGE_SIDE_PX || raw_height > ATTACHMENT_MAX_IMAGE_SIDE_PX
            {
                return Err(AttachmentError::InvalidInput(format!(
                    "Image exceeds the {ATTACHMENT_MAX_IMAGE_SIDE_PX} px maximum side limit."
                )));
            }
            let total_pixels = u64::from(raw_width).saturating_mul(u64::from(raw_height));
            if total_pixels > ATTACHMENT_MAX_IMAGE_PIXELS {
                return Err(AttachmentError::InvalidInput(
                    "Image exceeds the 25 megapixel limit.".to_string(),
                ));
            }
            let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);

            // 3. Always run full pixel decode to reject corrupt or truncated image files early.
            let mut decoded = image::DynamicImage::from_decoder(decoder).map_err(|_| {
                AttachmentError::Unprocessable("Could not decode this image file.".to_string())
            })?;

            // 4. Keep upright PNG and JPEG bytes as-is; normalize WebP, GIF, and rotated images.
            let needs_transcode = orientation != Orientation::NoTransforms
                || matches!(format, ImageFormat::WebP | ImageFormat::Gif);
            if !needs_transcode {
                let media_type = match format {
                    ImageFormat::Png => "image/png",
                    ImageFormat::Jpeg => "image/jpeg",
                    _ => unreachable!("non-PNG/JPEG formats always transcode"),
                };
                return Ok(ImageExtractionResult {
                    bytes,
                    media_type,
                    width: raw_width,
                    height: raw_height,
                });
            }

            if orientation != Orientation::NoTransforms {
                decoded.apply_orientation(orientation);
            }
            let (width, height) = decoded.dimensions();
            let has_alpha = decoded.color().has_alpha();
            let prefer_jpeg =
                format == ImageFormat::Jpeg || (format == ImageFormat::WebP && !has_alpha);

            let (encoded, media_type) = if prefer_jpeg {
                (encode_jpeg(&decoded)?, "image/jpeg")
            } else {
                let png = encode_png(&decoded)?;
                if png.len() <= ATTACHMENT_MAX_IMAGE_UPLOAD_BYTES || has_alpha {
                    (png, "image/png")
                } else {
                    (encode_jpeg(&decoded)?, "image/jpeg")
                }
            };

            if encoded.len() > ATTACHMENT_MAX_IMAGE_UPLOAD_BYTES {
                return Err(AttachmentError::PayloadTooLarge(
                    "Normalized image exceeds the 10 MB size limit.".to_string(),
                ));
            }

            Ok(ImageExtractionResult {
                bytes: encoded,
                media_type,
                width,
                height,
            })
        },
    ));

    match guarded {
        Ok(result) => result,
        Err(_) => Err(AttachmentError::Unprocessable(
            "Could not process this image file.".to_string(),
        )),
    }
}

/// Encodes `image` as RGB8 JPEG with [`TRANSCODE_JPEG_QUALITY`].
fn encode_jpeg(image: &image::DynamicImage) -> Result<Vec<u8>, AttachmentError> {
    let rgb = image.to_rgb8();
    let mut out = Vec::new();
    let mut encoder = JpegEncoder::new_with_quality(&mut out, TRANSCODE_JPEG_QUALITY);
    encoder.encode_image(&rgb).map_err(|_| {
        AttachmentError::Unprocessable("Could not encode normalized JPEG image.".to_string())
    })?;
    Ok(out)
}

/// Encodes `image` as PNG.
fn encode_png(image: &image::DynamicImage) -> Result<Vec<u8>, AttachmentError> {
    let mut out = Vec::new();
    image
        .write_to(&mut Cursor::new(&mut out), ImageFormat::Png)
        .map_err(|_| {
            AttachmentError::Unprocessable("Could not encode normalized PNG image.".to_string())
        })?;
    Ok(out)
}

/// Validates a PDF upload and runs pure-Rust text extraction on a blocking worker thread under a
/// wall-clock timeout and panic guard.
async fn extract_pdf(
    filename: String,
    media_type: &'static str,
    bytes: Vec<u8>,
) -> Result<ExtractedAttachment, AttachmentError> {
    let raw_size = bytes.len();
    if raw_size > ATTACHMENT_MAX_PDF_UPLOAD_BYTES {
        return Err(AttachmentError::PayloadTooLarge(
            "PDF exceeds the 10 MB size limit.".to_string(),
        ));
    }

    // Require a valid `%PDF-` signature within the leading 1 KiB window.
    let scan_end = raw_size.min(PDF_HEADER_SCAN_BYTES);
    if !bytes[..scan_end].windows(5).any(|w| w == b"%PDF-") {
        return Err(AttachmentError::InvalidInput(
            "File is not a valid PDF document.".to_string(),
        ));
    }

    // Isolate parsing and text extraction on a blocking thread with timeout and unwind safety.
    let task = tokio::task::spawn_blocking(move || extract_pdf_blocking(&bytes));
    let outcome = match tokio::time::timeout(EXTRACTION_TIMEOUT, task).await {
        Ok(Ok(result)) => result?,
        Ok(Err(join_err)) => {
            return Err(AttachmentError::Internal(format!(
                "PDF extraction worker failed: {join_err}"
            )));
        }
        Err(_) => {
            return Err(AttachmentError::Unprocessable(
                "Timed out while reading PDF text.".to_string(),
            ));
        }
    };

    let extracted_chars = u64::try_from(outcome.content_text.chars().count()).unwrap_or(u64::MAX);
    Ok(ExtractedAttachment {
        filename,
        kind: AttachmentKind::Pdf,
        media_type: media_type.to_string(),
        size_bytes: u64::try_from(raw_size).unwrap_or(u64::MAX),
        extracted_chars,
        content_text: outcome.content_text,
        content_blob: None,
        page_count: Some(outcome.page_count),
        image_width: None,
        image_height: None,
        truncated: outcome.truncated,
    })
}

struct PdfExtractionResult {
    content_text: String,
    page_count: u32,
    truncated: bool,
}

/// Parses `bytes` as a PDF document, checks encryption and page limits, and extracts bounded
/// UTF-8 text inside [`catch_unwind`].
fn extract_pdf_blocking(bytes: &[u8]) -> Result<PdfExtractionResult, AttachmentError> {
    let guarded = catch_unwind(AssertUnwindSafe(
        || -> Result<PdfExtractionResult, AttachmentError> {
            let mut doc = pdf_extract::Document::load_mem(bytes).map_err(|_| {
                AttachmentError::Unprocessable("Could not read this PDF file.".to_string())
            })?;

            if doc.is_encrypted() && doc.decrypt("").is_err() {
                return Err(AttachmentError::Unprocessable(
                    "Password-protected or encrypted PDFs are not supported.".to_string(),
                ));
            }

            let pages = doc.get_pages().len();
            if pages == 0 {
                return Err(AttachmentError::Unprocessable(
                    "PDF contains no pages.".to_string(),
                ));
            }
            let page_count = u32::try_from(pages).unwrap_or(u32::MAX);
            if page_count > ATTACHMENT_MAX_PDF_PAGES {
                return Err(AttachmentError::InvalidInput(format!(
                    "PDF exceeds the {ATTACHMENT_MAX_PDF_PAGES}-page limit."
                )));
            }

            let mut raw_text = String::new();
            {
                let mut output = pdf_extract::PlainTextOutput::new(&mut raw_text);
                pdf_extract::output_doc(&doc, &mut output).map_err(|_| {
                    AttachmentError::Unprocessable(
                        "Could not extract text from this PDF file.".to_string(),
                    )
                })?;
            }

            let normalized = normalize_text(&raw_text);
            let trimmed = normalized.trim();
            if trimmed.is_empty() {
                return Err(AttachmentError::Unprocessable(
                    "No selectable text found in this PDF. Scanned image PDFs are not supported."
                        .to_string(),
                ));
            }

            let (content_text, truncated) =
                clip_utf8_owned(trimmed, ATTACHMENT_MAX_EXTRACTED_BYTES);
            Ok(PdfExtractionResult {
                content_text,
                page_count,
                truncated,
            })
        },
    ));

    match guarded {
        Ok(result) => result,
        Err(_) => Err(AttachmentError::Unprocessable(
            "Could not read this PDF file.".to_string(),
        )),
    }
}

/// Extracts and sanitizes the leaf filename component, stripping directory separators and control
/// characters and capping total length to [`ATTACHMENT_MAX_FILENAME_CHARS`].
fn sanitize_filename(raw: &str) -> Result<String, AttachmentError> {
    if raw.ends_with('/') || raw.ends_with('\\') {
        return Err(AttachmentError::InvalidInput(
            "Attachment filename is invalid.".to_string(),
        ));
    }
    let leaf = raw.rsplit(['/', '\\']).next().unwrap_or("");
    let cleaned: String = leaf
        .chars()
        .filter(|ch| !ch.is_control())
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");

    if cleaned.is_empty() || cleaned == "." || cleaned == ".." {
        return Err(AttachmentError::InvalidInput(
            "Attachment filename is invalid.".to_string(),
        ));
    }

    Ok(cap_filename_chars(&cleaned, ATTACHMENT_MAX_FILENAME_CHARS))
}

/// Caps `filename` to at most `max_chars` Unicode scalar values while preserving its extension
/// suffix when present.
fn cap_filename_chars(filename: &str, max_chars: usize) -> String {
    if filename.chars().count() <= max_chars {
        return filename.to_string();
    }
    if let Some((stem, ext)) = filename.rsplit_once('.')
        && !stem.is_empty()
        && !ext.is_empty()
    {
        let ext_len = ext.chars().count() + 1;
        if ext_len < max_chars {
            let keep_stem: String = stem.chars().take(max_chars - ext_len).collect();
            return format!("{keep_stem}.{ext}");
        }
    }
    filename.chars().take(max_chars).collect()
}

/// Classifies a sanitized filename into its [`AttachmentKind`] and canonical media type strictly
/// from the supported extension allowlist.
fn classify_filename(filename: &str) -> Result<(AttachmentKind, &'static str), AttachmentError> {
    let lower = filename.to_ascii_lowercase();

    // Check known dotfiles and extensionless project files first.
    match lower.as_str() {
        "dockerfile" | "makefile" | "justfile" | "gemfile" | "rakefile" | "procfile"
        | "brewfile" => return Ok((AttachmentKind::Code, "text/plain")),
        "readme" | "license" | "changelog" | "authors" | "notice" | ".gitignore" | ".env"
        | ".editorconfig" | ".dockerignore" | ".npmrc" => {
            return Ok((AttachmentKind::Text, "text/plain"));
        }
        _ => {}
    }

    let ext = lower
        .rsplit_once('.')
        .filter(|(stem, ext)| !stem.is_empty() && !ext.is_empty())
        .map(|(_, ext)| ext);

    match ext {
        Some("png") => Ok((AttachmentKind::Image, "image/png")),
        Some("jpg" | "jpeg") => Ok((AttachmentKind::Image, "image/jpeg")),
        Some("webp") => Ok((AttachmentKind::Image, "image/webp")),
        Some("gif") => Ok((AttachmentKind::Image, "image/gif")),
        Some("pdf") => Ok((AttachmentKind::Pdf, "application/pdf")),
        Some("csv") => Ok((AttachmentKind::Csv, "text/csv")),
        Some("tsv") => Ok((AttachmentKind::Csv, "text/tab-separated-values")),
        Some("json") => Ok((AttachmentKind::Json, "application/json")),
        Some("jsonl" | "ndjson") => Ok((AttachmentKind::Json, "application/x-ndjson")),
        Some("md" | "markdown" | "mdx") => Ok((AttachmentKind::Markdown, "text/markdown")),
        Some(
            "txt" | "log" | "ini" | "cfg" | "conf" | "env" | "properties" | "diff" | "patch"
            | "lock",
        ) => Ok((AttachmentKind::Text, "text/plain")),
        Some(
            "rs" | "py" | "js" | "mjs" | "cjs" | "ts" | "mts" | "cts" | "jsx" | "tsx" | "svelte"
            | "vue" | "html" | "htm" | "css" | "scss" | "sass" | "less" | "xml" | "svg" | "yaml"
            | "yml" | "toml" | "sql" | "sh" | "bash" | "zsh" | "fish" | "ps1" | "bat" | "cmd" | "c"
            | "h" | "cc" | "cpp" | "cxx" | "hpp" | "hh" | "cs" | "java" | "kt" | "kts" | "scala"
            | "go" | "rb" | "php" | "swift" | "m" | "mm" | "r" | "lua" | "pl" | "pm" | "ex" | "exs"
            | "erl" | "hrl" | "hs" | "ml" | "mli" | "clj" | "cljs" | "dart" | "zig" | "nim" | "v"
            | "elm" | "fs" | "fsx" | "groovy" | "gradle" | "tf" | "hcl" | "proto" | "graphql"
            | "gql" | "prisma" | "nix" | "dockerfile" | "makefile" | "cmake" | "just",
        ) => Ok((AttachmentKind::Code, "text/plain")),
        _ => Err(AttachmentError::UnsupportedMediaType(
            "Unsupported file type. Attach PNG, JPEG, WebP, GIF images, or code, plain text, Markdown, JSON, CSV, or PDF files."
                .to_string(),
        )),
    }
}

/// Strips a leading UTF-8 BOM and normalizes CRLF and CR line endings to LF.
fn normalize_text(raw: &str) -> String {
    let without_bom = raw.strip_prefix('\u{feff}').unwrap_or(raw);
    without_bom.replace("\r\n", "\n").replace('\r', "\n")
}

/// Clips `text` to at most `max_bytes` UTF-8 bytes on a valid character boundary, returning the
/// clipped string and whether truncation occurred.
fn clip_utf8_owned(text: &str, max_bytes: usize) -> (String, bool) {
    if text.len() <= max_bytes {
        return (text.to_string(), false);
    }
    let mut end = max_bytes;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    (text[..end].to_string(), true)
}
