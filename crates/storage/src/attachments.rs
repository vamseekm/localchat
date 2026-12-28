//! Async Diesel queries and lifecycle helpers for staged and message-bound `attachments`.

use std::collections::{HashMap, HashSet};

use diesel::prelude::*;
use diesel_async::{AsyncConnection, RunQueryDsl};
use protocol::{
    ATTACHMENT_MAX_EXTRACTED_BYTES, ATTACHMENT_MAX_FILES_PER_MESSAGE,
    ATTACHMENT_MAX_IMAGE_UPLOAD_BYTES, ATTACHMENT_MAX_TOTAL_EXTRACTED_BYTES,
    ATTACHMENT_MAX_TOTAL_IMAGE_BYTES, AttachmentDetail, AttachmentKind, AttachmentSummary,
};
use uuid::Uuid;

use crate::{
    db::{AsyncSqliteConn, now_millis},
    error::StorageError,
    models::{AttachmentRow, AttachmentSummaryRow, NewAttachmentRow},
    schema::{attachments, conversations},
    store::Storage,
};

/// Input payload for creating a staged attachment row via [`Storage::create_staged_attachment`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewAttachment {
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

/// Active persisted attachment with its full extracted text or binary image payload, used for
/// prompt injection, vision inference, and Python sandbox mounting.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredAttachment {
    pub summary: AttachmentSummary,
    pub conversation_id: Option<String>,
    pub message_id: Option<i64>,
    pub position: i32,
    pub content_text: String,
    pub content_blob: Option<Vec<u8>>,
}

impl Storage {
    /// Persists one newly extracted file as an unstaged draft attachment (`conversation_id = NULL`,
    /// `message_id = NULL`) and returns its compact [`AttachmentSummary`].
    ///
    /// # Errors
    /// Returns [`StorageError::InvalidInput`] if `filename` or `media_type` is blank, if
    /// `content_text` exceeds [`ATTACHMENT_MAX_EXTRACTED_BYTES`], or if an image attachment lacks
    /// binary bytes or exceeds [`ATTACHMENT_MAX_IMAGE_UPLOAD_BYTES`]; or [`StorageError::Internal`]
    /// on SQLite failure.
    pub async fn create_staged_attachment(
        &self,
        input: NewAttachment,
    ) -> Result<AttachmentSummary, StorageError> {
        let filename = input.filename.trim();
        let media_type = input.media_type.trim();
        if filename.is_empty() || media_type.is_empty() {
            return Err(StorageError::InvalidInput(
                "attachment filename and media_type must not be empty".to_string(),
            ));
        }
        if input.content_text.len() > ATTACHMENT_MAX_EXTRACTED_BYTES {
            return Err(StorageError::InvalidInput(
                "attachment extracted text exceeds the 2 MB per-file limit".to_string(),
            ));
        }
        if input.kind.is_image() {
            let Some(blob) = input.content_blob.as_ref() else {
                return Err(StorageError::InvalidInput(
                    "image attachment must include binary image bytes".to_string(),
                ));
            };
            if blob.is_empty() {
                return Err(StorageError::InvalidInput(
                    "image attachment must not be empty".to_string(),
                ));
            }
            if blob.len() > ATTACHMENT_MAX_IMAGE_UPLOAD_BYTES {
                return Err(StorageError::InvalidInput(
                    "image attachment exceeds the 10 MB per-file limit".to_string(),
                ));
            }
        }

        let id = format!("att-{}", Uuid::new_v4());
        let now = now_millis();
        let size_bytes = i64::try_from(input.size_bytes).unwrap_or(i64::MAX);
        let extracted_chars = i64::try_from(input.extracted_chars).unwrap_or(i64::MAX);
        let page_count = input
            .page_count
            .map(|p| i32::try_from(p).unwrap_or(i32::MAX));
        let image_width = input
            .image_width
            .map(|w| i32::try_from(w).unwrap_or(i32::MAX));
        let image_height = input
            .image_height
            .map(|h| i32::try_from(h).unwrap_or(i32::MAX));

        let mut conn = self.conn.lock().await;
        let row = NewAttachmentRow {
            id: &id,
            conversation_id: None,
            message_id: None,
            position: 0,
            filename,
            kind: input.kind.as_str(),
            media_type,
            size_bytes,
            extracted_chars,
            content_text: &input.content_text,
            content_blob: input.content_blob.as_deref(),
            page_count,
            image_width,
            image_height,
            truncated: input.truncated,
            created_at: now,
        };
        diesel::insert_into(attachments::table)
            .values(&row)
            .execute(&mut *conn)
            .await
            .map_err(StorageError::db_err("failed to insert staged attachment"))?;

        Ok(AttachmentSummary {
            id,
            filename: filename.to_string(),
            kind: input.kind,
            media_type: media_type.to_string(),
            size_bytes: input.size_bytes,
            extracted_chars: input.extracted_chars,
            page_count: input.page_count,
            image_width: input.image_width,
            image_height: input.image_height,
            truncated: input.truncated,
            created_at: now,
        })
    }

    /// Loads one active attachment's metadata and extracted text by `id`.
    ///
    /// # Errors
    /// Returns [`StorageError::NotFound`] if `id` does not exist or is soft-deleted, or
    /// [`StorageError::Internal`] on SQLite or parsing failure.
    pub async fn get_attachment(&self, id: &str) -> Result<AttachmentDetail, StorageError> {
        let mut conn = self.conn.lock().await;
        let row = attachments::table
            .filter(attachments::id.eq(id))
            .filter(attachments::deleted_at.is_null())
            .select(AttachmentRow::as_select())
            .first(&mut *conn)
            .await
            .optional()
            .map_err(StorageError::db_err("failed to load attachment"))?
            .ok_or_else(|| StorageError::attachment_not_found(id))?;
        let stored = attachment_row_to_stored(row)?;
        Ok(AttachmentDetail {
            summary: stored.summary,
            content_text: stored.content_text,
        })
    }

    /// Loads the raw binary payload and verified MIME media type for one active image attachment
    /// by `id`.
    ///
    /// # Errors
    /// Returns [`StorageError::NotFound`] if `id` does not exist, is soft-deleted, or has no
    /// binary content blob, or [`StorageError::Internal`] on SQLite failure.
    pub async fn get_attachment_content(
        &self,
        id: &str,
    ) -> Result<(String, Vec<u8>), StorageError> {
        let mut conn = self.conn.lock().await;
        let row = attachments::table
            .filter(attachments::id.eq(id))
            .filter(attachments::deleted_at.is_null())
            .select((attachments::media_type, attachments::content_blob))
            .first::<(String, Option<Vec<u8>>)>(&mut *conn)
            .await
            .optional()
            .map_err(StorageError::db_err("failed to load attachment content"))?
            .ok_or_else(|| StorageError::attachment_not_found(id))?;

        let Some(blob) = row.1.filter(|bytes| !bytes.is_empty()) else {
            return Err(StorageError::attachment_not_found(id));
        };
        Ok((row.0, blob))
    }

    /// Returns `true` when any active attachment ID in `attachment_ids` has kind
    /// [`AttachmentKind::Image`].
    ///
    /// Uses a lightweight metadata-only query without reading `content_text` or `content_blob`.
    ///
    /// # Errors
    /// Returns [`StorageError::Internal`] on SQLite query failure.
    pub async fn attachments_include_image(
        &self,
        attachment_ids: &[String],
    ) -> Result<bool, StorageError> {
        if attachment_ids.is_empty() {
            return Ok(false);
        }
        let mut conn = self.conn.lock().await;
        diesel::select(diesel::dsl::exists(
            attachments::table
                .filter(attachments::id.eq_any(attachment_ids))
                .filter(attachments::deleted_at.is_null())
                .filter(attachments::kind.eq(AttachmentKind::Image.as_str())),
        ))
        .get_result(&mut *conn)
        .await
        .map_err(StorageError::db_err("failed to inspect attachment kinds"))
    }

    /// Soft-deletes an active unstaged draft attachment (`message_id IS NULL`) and clears its
    /// stored text body.
    ///
    /// # Errors
    /// Returns [`StorageError::NotFound`] if `id` does not exist or is already soft-deleted,
    /// [`StorageError::Conflict`] if the attachment is already bound to a sent message, or
    /// [`StorageError::Internal`] on SQLite failure.
    pub async fn delete_staged_attachment(&self, id: &str) -> Result<(), StorageError> {
        let mut conn = self.conn.lock().await;
        conn.transaction(async |tx| {
            let existing_message_id = attachments::table
                .filter(attachments::id.eq(id))
                .filter(attachments::deleted_at.is_null())
                .select(attachments::message_id)
                .first::<Option<i64>>(tx)
                .await
                .optional()
                .map_err(StorageError::db_err("failed to inspect attachment"))?
                .ok_or_else(|| StorageError::attachment_not_found(id))?;

            if existing_message_id.is_some() {
                return Err(StorageError::Conflict(
                    "Attachment is already attached to a sent message.".to_string(),
                ));
            }

            let now = now_millis();
            diesel::update(
                attachments::table
                    .filter(attachments::id.eq(id))
                    .filter(attachments::deleted_at.is_null())
                    .filter(attachments::message_id.is_null()),
            )
            .set((
                attachments::deleted_at.eq(Some(now)),
                attachments::content_text.eq(""),
                attachments::content_blob.eq(None::<Vec<u8>>),
            ))
            .execute(tx)
            .await
            .map_err(StorageError::db_err("failed to delete staged attachment"))?;

            Ok(())
        })
        .await
    }

    /// Soft-deletes unattached draft attachments created before `cutoff_ms` and clears their
    /// `content_text` payloads, returning the number of cleaned rows.
    ///
    /// # Errors
    /// Returns [`StorageError::Internal`] on SQLite failure.
    pub async fn cleanup_expired_staged_attachments(
        &self,
        cutoff_ms: i64,
    ) -> Result<u64, StorageError> {
        let mut conn = self.conn.lock().await;
        let now = now_millis();
        let affected = diesel::update(
            attachments::table
                .filter(attachments::deleted_at.is_null())
                .filter(attachments::message_id.is_null())
                .filter(attachments::created_at.lt(cutoff_ms)),
        )
        .set((
            attachments::deleted_at.eq(Some(now)),
            attachments::content_text.eq(""),
            attachments::content_blob.eq(None::<Vec<u8>>),
        ))
        .execute(&mut *conn)
        .await
        .map_err(StorageError::db_err(
            "failed to clean up expired staged attachments",
        ))?;
        Ok(u64::try_from(affected).unwrap_or(0))
    }

    /// Loads all active bound attachments for active conversation `conversation_id` in strict
    /// chronological order (`message_id ASC, position ASC, id ASC`) including `content_text`.
    ///
    /// # Errors
    /// Returns [`StorageError::NotFound`] if `conversation_id` does not exist or is soft-deleted,
    /// or [`StorageError::Internal`] on SQLite or parsing failure.
    pub async fn load_conversation_attachments(
        &self,
        conversation_id: &str,
    ) -> Result<Vec<StoredAttachment>, StorageError> {
        let mut conn = self.conn.lock().await;
        let exists: bool = diesel::select(diesel::dsl::exists(
            conversations::table
                .filter(conversations::id.eq(conversation_id))
                .filter(conversations::deleted_at.is_null()),
        ))
        .get_result(&mut *conn)
        .await
        .map_err(StorageError::db_err("failed to check conversation"))?;
        if !exists {
            return Err(StorageError::conv_not_found(conversation_id));
        }

        let rows = attachments::table
            .filter(attachments::conversation_id.eq(conversation_id))
            .filter(attachments::message_id.is_not_null())
            .filter(attachments::deleted_at.is_null())
            .order((
                attachments::message_id.asc(),
                attachments::position.asc(),
                attachments::id.asc(),
            ))
            .select(AttachmentRow::as_select())
            .load(&mut *conn)
            .await
            .map_err(StorageError::db_err(
                "failed to load conversation attachments",
            ))?;

        rows.into_iter().map(attachment_row_to_stored).collect()
    }

    /// Resolves and validates the exact attachment set that an inline edit of
    /// `(conversation_id, target_message_id)` would carry before streaming starts.
    ///
    /// When `attachment_ids` is `None`, returns the target message's existing active attachments.
    /// When `attachment_ids` is `Some(ids)`, verifies each ID is active and either already belongs
    /// to `(conversation_id, target_message_id)` or is an unstaged draft, enforcing the per-message
    /// count and total extracted-byte limits.
    ///
    /// # Errors
    /// Returns [`StorageError::InvalidInput`] on count, duplicate, blank, missing, or total-size
    /// violations, [`StorageError::Conflict`] if an ID belongs to another message, or
    /// [`StorageError::Internal`] on SQLite failure.
    pub async fn resolve_edit_attachments(
        &self,
        conversation_id: &str,
        target_message_id: i64,
        attachment_ids: Option<&[String]>,
    ) -> Result<Vec<StoredAttachment>, StorageError> {
        let mut conn = self.conn.lock().await;
        let rows = match attachment_ids {
            None => {
                load_message_attachment_rows(&mut conn, conversation_id, target_message_id).await?
            }
            Some(ids) => {
                resolve_edit_attachment_rows(&mut conn, conversation_id, target_message_id, ids)
                    .await?
            }
        };
        rows.into_iter().map(attachment_row_to_stored).collect()
    }
}

/// Validates a slice of attachment IDs for per-message count, non-blankness, and uniqueness.
pub(crate) fn validate_attachment_id_list(ids: &[String]) -> Result<(), StorageError> {
    if ids.len() > ATTACHMENT_MAX_FILES_PER_MESSAGE {
        return Err(StorageError::InvalidInput(format!(
            "at most {ATTACHMENT_MAX_FILES_PER_MESSAGE} files may be attached per message"
        )));
    }
    let mut seen = HashSet::with_capacity(ids.len());
    for id in ids {
        let trimmed = id.trim();
        if trimmed.is_empty() || trimmed != id {
            return Err(StorageError::InvalidInput(
                "attachment id must not be blank".to_string(),
            ));
        }
        if !seen.insert(trimmed) {
            return Err(StorageError::InvalidInput(
                "duplicate attachment id".to_string(),
            ));
        }
    }
    Ok(())
}

/// Loads all active [`AttachmentSummaryRow`] entries for `conversation_id` (excluding
/// `content_text`) grouped by `message_id` in `(position ASC, id ASC)` order.
pub(crate) async fn load_conversation_attachment_summaries(
    conn: &mut AsyncSqliteConn,
    conversation_id: &str,
) -> Result<HashMap<i64, Vec<AttachmentSummary>>, StorageError> {
    let rows = attachments::table
        .filter(attachments::conversation_id.eq(conversation_id))
        .filter(attachments::message_id.is_not_null())
        .filter(attachments::deleted_at.is_null())
        .order((
            attachments::message_id.asc(),
            attachments::position.asc(),
            attachments::id.asc(),
        ))
        .select(AttachmentSummaryRow::as_select())
        .load(conn)
        .await
        .map_err(StorageError::db_err(
            "failed to query conversation attachment summaries",
        ))?;

    let mut grouped: HashMap<i64, Vec<AttachmentSummary>> = HashMap::new();
    for row in rows {
        let Some(message_id) = row.message_id else {
            continue;
        };
        let summary = summary_row_to_dto(row)?;
        grouped.entry(message_id).or_default().push(summary);
    }
    Ok(grouped)
}

/// Loads active [`AttachmentRow`] records bound to one `(conversation_id, message_id)` pair in
/// display order.
pub(crate) async fn load_message_attachment_rows(
    conn: &mut AsyncSqliteConn,
    conversation_id: &str,
    message_id: i64,
) -> Result<Vec<AttachmentRow>, StorageError> {
    attachments::table
        .filter(attachments::conversation_id.eq(conversation_id))
        .filter(attachments::message_id.eq(message_id))
        .filter(attachments::deleted_at.is_null())
        .order((attachments::position.asc(), attachments::id.asc()))
        .select(AttachmentRow::as_select())
        .load(conn)
        .await
        .map_err(StorageError::db_err("failed to load message attachments"))
}

/// Loads and validates unstaged draft attachments requested for a new message, enforcing
/// existence, unstaged status, and the combined [`ATTACHMENT_MAX_TOTAL_EXTRACTED_BYTES`] cap.
pub(crate) async fn load_validated_staged_rows(
    conn: &mut AsyncSqliteConn,
    attachment_ids: &[String],
) -> Result<Vec<AttachmentRow>, StorageError> {
    validate_attachment_id_list(attachment_ids)?;
    if attachment_ids.is_empty() {
        return Ok(Vec::new());
    }

    let rows = attachments::table
        .filter(attachments::id.eq_any(attachment_ids))
        .filter(attachments::deleted_at.is_null())
        .select(AttachmentRow::as_select())
        .load(conn)
        .await
        .map_err(StorageError::db_err("failed to load staged attachments"))?;

    let mut by_id: HashMap<String, AttachmentRow> =
        rows.into_iter().map(|row| (row.id.clone(), row)).collect();

    let mut ordered = Vec::with_capacity(attachment_ids.len());
    let mut total_text_bytes = 0usize;
    let mut total_image_bytes = 0usize;
    for id in attachment_ids {
        let row = by_id.remove(id).ok_or_else(|| {
            StorageError::InvalidInput(format!("attachment `{id}` was not found"))
        })?;
        if row.message_id.is_some() || row.conversation_id.is_some() {
            return Err(StorageError::Conflict(format!(
                "attachment `{id}` is already attached to a message"
            )));
        }
        total_text_bytes = total_text_bytes.saturating_add(row.content_text.len());
        if let Some(blob) = row.content_blob.as_ref() {
            total_image_bytes = total_image_bytes.saturating_add(blob.len());
        }
        ordered.push(row);
    }

    if total_text_bytes > ATTACHMENT_MAX_TOTAL_EXTRACTED_BYTES {
        return Err(StorageError::InvalidInput(
            "Combined attachment text exceeds the 5 MB per-message limit.".to_string(),
        ));
    }
    if total_image_bytes > ATTACHMENT_MAX_TOTAL_IMAGE_BYTES {
        return Err(StorageError::InvalidInput(
            "Combined image size exceeds the 20 MB per-message limit.".to_string(),
        ));
    }

    Ok(ordered)
}

/// Loads and validates attachments requested for editing `(conversation_id, target_message_id)`,
/// permitting active rows already bound to that exact message as well as unstaged draft rows.
pub(crate) async fn resolve_edit_attachment_rows(
    conn: &mut AsyncSqliteConn,
    conversation_id: &str,
    target_message_id: i64,
    attachment_ids: &[String],
) -> Result<Vec<AttachmentRow>, StorageError> {
    validate_attachment_id_list(attachment_ids)?;
    if attachment_ids.is_empty() {
        return Ok(Vec::new());
    }

    let rows = attachments::table
        .filter(attachments::id.eq_any(attachment_ids))
        .filter(attachments::deleted_at.is_null())
        .select(AttachmentRow::as_select())
        .load(conn)
        .await
        .map_err(StorageError::db_err("failed to load edit attachments"))?;

    let mut by_id: HashMap<String, AttachmentRow> =
        rows.into_iter().map(|row| (row.id.clone(), row)).collect();

    let mut ordered = Vec::with_capacity(attachment_ids.len());
    let mut total_text_bytes = 0usize;
    let mut total_image_bytes = 0usize;
    for id in attachment_ids {
        let row = by_id.remove(id).ok_or_else(|| {
            StorageError::InvalidInput(format!("attachment `{id}` was not found"))
        })?;
        let is_unstaged = row.message_id.is_none() && row.conversation_id.is_none();
        let belongs_to_target = row.conversation_id.as_deref() == Some(conversation_id)
            && row.message_id == Some(target_message_id);
        if !is_unstaged && !belongs_to_target {
            return Err(StorageError::Conflict(format!(
                "attachment `{id}` belongs to another message"
            )));
        }
        total_text_bytes = total_text_bytes.saturating_add(row.content_text.len());
        if let Some(blob) = row.content_blob.as_ref() {
            total_image_bytes = total_image_bytes.saturating_add(blob.len());
        }
        ordered.push(row);
    }

    if total_text_bytes > ATTACHMENT_MAX_TOTAL_EXTRACTED_BYTES {
        return Err(StorageError::InvalidInput(
            "Combined attachment text exceeds the 5 MB per-message limit.".to_string(),
        ));
    }
    if total_image_bytes > ATTACHMENT_MAX_TOTAL_IMAGE_BYTES {
        return Err(StorageError::InvalidInput(
            "Combined image size exceeds the 20 MB per-message limit.".to_string(),
        ));
    }

    Ok(ordered)
}

/// Inserts a fresh cloned copy of `source` bound to `(conversation_id, message_id, position)`.
pub(crate) async fn clone_attachment_row(
    conn: &mut AsyncSqliteConn,
    source: &AttachmentRow,
    conversation_id: &str,
    message_id: i64,
    position: i32,
) -> Result<(), StorageError> {
    let new_id = format!("att-{}", Uuid::new_v4());
    let row = NewAttachmentRow {
        id: &new_id,
        conversation_id: Some(conversation_id),
        message_id: Some(message_id),
        position,
        filename: &source.filename,
        kind: &source.kind,
        media_type: &source.media_type,
        size_bytes: source.size_bytes,
        extracted_chars: source.extracted_chars,
        content_text: &source.content_text,
        content_blob: source.content_blob.as_deref(),
        page_count: source.page_count,
        image_width: source.image_width,
        image_height: source.image_height,
        truncated: source.truncated,
        created_at: source.created_at,
    };
    diesel::insert_into(attachments::table)
        .values(&row)
        .execute(conn)
        .await
        .map_err(StorageError::db_err("failed to clone attachment"))?;
    Ok(())
}

/// Converts a full [`AttachmentRow`] into [`StoredAttachment`].
pub(crate) fn attachment_row_to_stored(
    row: AttachmentRow,
) -> Result<StoredAttachment, StorageError> {
    let kind = row
        .kind
        .parse::<AttachmentKind>()
        .map_err(StorageError::Internal)?;
    Ok(StoredAttachment {
        summary: AttachmentSummary {
            id: row.id,
            filename: row.filename,
            kind,
            media_type: row.media_type,
            size_bytes: u64::try_from(row.size_bytes).unwrap_or(0),
            extracted_chars: u64::try_from(row.extracted_chars).unwrap_or(0),
            page_count: row.page_count.and_then(|p| u32::try_from(p).ok()),
            image_width: row.image_width.and_then(|w| u32::try_from(w).ok()),
            image_height: row.image_height.and_then(|h| u32::try_from(h).ok()),
            truncated: row.truncated,
            created_at: row.created_at,
        },
        conversation_id: row.conversation_id,
        message_id: row.message_id,
        position: row.position,
        content_text: row.content_text,
        content_blob: row.content_blob,
    })
}

/// Converts a full [`AttachmentRow`] into its wire [`AttachmentSummary`].
pub(crate) fn attachment_row_to_summary(
    row: &AttachmentRow,
) -> Result<AttachmentSummary, StorageError> {
    let kind = row
        .kind
        .parse::<AttachmentKind>()
        .map_err(StorageError::Internal)?;
    Ok(AttachmentSummary {
        id: row.id.clone(),
        filename: row.filename.clone(),
        kind,
        media_type: row.media_type.clone(),
        size_bytes: u64::try_from(row.size_bytes).unwrap_or(0),
        extracted_chars: u64::try_from(row.extracted_chars).unwrap_or(0),
        page_count: row.page_count.and_then(|p| u32::try_from(p).ok()),
        image_width: row.image_width.and_then(|w| u32::try_from(w).ok()),
        image_height: row.image_height.and_then(|h| u32::try_from(h).ok()),
        truncated: row.truncated,
        created_at: row.created_at,
    })
}

/// Converts a lightweight [`AttachmentSummaryRow`] into its wire [`AttachmentSummary`].
fn summary_row_to_dto(row: AttachmentSummaryRow) -> Result<AttachmentSummary, StorageError> {
    let kind = row
        .kind
        .parse::<AttachmentKind>()
        .map_err(StorageError::Internal)?;
    Ok(AttachmentSummary {
        id: row.id,
        filename: row.filename,
        kind,
        media_type: row.media_type,
        size_bytes: u64::try_from(row.size_bytes).unwrap_or(0),
        extracted_chars: u64::try_from(row.extracted_chars).unwrap_or(0),
        page_count: row.page_count.and_then(|p| u32::try_from(p).ok()),
        image_width: row.image_width.and_then(|w| u32::try_from(w).ok()),
        image_height: row.image_height.and_then(|h| u32::try_from(h).ok()),
        truncated: row.truncated,
        created_at: row.created_at,
    })
}
