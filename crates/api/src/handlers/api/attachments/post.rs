use std::sync::Arc;

use attachments::AttachmentExtractor;
use axum::{
    Json,
    extract::{Multipart, State},
    http::StatusCode,
};
use protocol::AttachmentSummary;
use storage::NewAttachment;

use crate::{http_error::ApiError, state::AppState};

/// Handles `POST /api/attachments`, reading a single multipart `file` field, validating and
/// extracting text via [`AttachmentExtractor`], persisting an unstaged draft attachment in SQLite,
/// and returning `201 Created` with its [`AttachmentSummary`].
///
/// # Error responses
/// - `400 Bad Request` if the multipart request is malformed, missing a `file` field, or contains
///   an empty/invalid filename or over-limit PDF page count.
/// - `413 Payload Too Large` if the upload exceeds the route body limit or format size cap.
/// - `415 Unsupported Media Type` if the file extension is unsupported, contains NUL bytes, or is
///   not valid UTF-8.
/// - `422 Unprocessable Entity` if a PDF is encrypted, corrupt, times out, or has no selectable
///   text.
pub(crate) async fn handle(
    State(state): State<Arc<AppState>>,
    mut multipart: Multipart,
) -> Result<(StatusCode, Json<AttachmentSummary>), ApiError> {
    // Locate the first `file` field in the multipart upload and read its raw bytes.
    let mut upload: Option<(String, Vec<u8>)> = None;
    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|err| ApiError::new(err.status(), err.body_text()))?
    {
        if field.name() != Some("file") {
            continue;
        }
        let filename = field
            .file_name()
            .map(str::to_string)
            .ok_or_else(|| ApiError::new(StatusCode::BAD_REQUEST, "Missing upload filename."))?;
        let bytes = field
            .bytes()
            .await
            .map_err(|err| ApiError::new(err.status(), err.body_text()))?;
        upload = Some((filename, bytes.to_vec()));
        break;
    }

    let Some((filename, bytes)) = upload else {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "Missing multipart `file` field.",
        ));
    };

    // Extract normalized text or validated image bytes and persist the unstaged draft attachment.
    let extracted = AttachmentExtractor::extract(&filename, bytes).await?;
    let summary = state
        .storage
        .create_staged_attachment(NewAttachment {
            filename: extracted.filename,
            kind: extracted.kind,
            media_type: extracted.media_type,
            size_bytes: extracted.size_bytes,
            extracted_chars: extracted.extracted_chars,
            content_text: extracted.content_text,
            content_blob: extracted.content_blob,
            page_count: extracted.page_count,
            image_width: extracted.image_width,
            image_height: extracted.image_height,
            truncated: extracted.truncated,
        })
        .await?;

    Ok((StatusCode::CREATED, Json(summary)))
}
