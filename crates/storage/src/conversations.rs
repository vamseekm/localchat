//! Async Diesel queries and updates for `conversations` and `messages` tables.
//!
//! All deletions are soft deletes stamped with `deleted_at` and excluded from active reads.

use diesel::prelude::*;
use diesel_async::{AsyncConnection, RunQueryDsl};
use protocol::{Conversation, ConversationSummary, Role, StoredMessage};
use uuid::Uuid;

use crate::{
    db::{AsyncSqliteConn, SETTINGS_ROW_ID, now_millis},
    error::StorageError,
    models::{ConversationRow, MessageRow, NewConversationRow, NewMessageRow},
    schema::{conversations, messages, settings},
};

const DEFAULT_TITLE: &str = "New chat";
const MAX_AUTO_TITLE_CHARS: usize = 60;

/// Lists all active (non-deleted) persisted conversations ordered by most recently updated first.
///
/// # Errors
/// Returns [`StorageError::Internal`] if querying SQLite fails.
pub(crate) async fn list_conversations(
    conn: &mut AsyncSqliteConn,
) -> Result<Vec<ConversationSummary>, StorageError> {
    // Left-join active messages to include zero-message threads with accurate non-deleted counts.
    let rows: Vec<(ConversationRow, i64)> = conversations::table
        .left_join(
            messages::table.on(messages::conversation_id
                .eq(conversations::id)
                .and(messages::deleted_at.is_null())),
        )
        .filter(conversations::deleted_at.is_null())
        .group_by(conversations::id)
        .select((
            ConversationRow::as_select(),
            diesel::dsl::count(messages::id.nullable()),
        ))
        .order((
            conversations::updated_at.desc(),
            conversations::created_at.desc(),
        ))
        .load(conn)
        .await
        .map_err(|err| StorageError::Internal(format!("failed to query conversations: {err}")))?;

    Ok(rows
        .into_iter()
        .map(|(conv, count)| ConversationSummary {
            id: conv.id,
            title: conv.title,
            weight_id: conv.weight_id,
            message_count: u64::try_from(count).unwrap_or(0),
            created_at: conv.created_at,
            updated_at: conv.updated_at,
        })
        .collect())
}

/// Inserts a new empty conversation using `title` (or `"New chat"` when omitted/blank) and returns
/// the created [`Conversation`].
///
/// # Errors
/// Returns [`StorageError::Internal`] if the SQLite insert fails.
pub(crate) async fn create_conversation(
    conn: &mut AsyncSqliteConn,
    title: Option<&str>,
    weight_id: Option<&str>,
) -> Result<Conversation, StorageError> {
    // Normalize optional title and weight_id, falling back to "New chat" when blank.
    let id = Uuid::new_v4().to_string();
    let title = title
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or(DEFAULT_TITLE)
        .to_string();
    let weight_id = weight_id
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string);
    let now = now_millis();

    // Insert the empty conversation row with identical initial created_at and updated_at.
    let new_row = NewConversationRow {
        id: &id,
        title: &title,
        weight_id: weight_id.as_deref(),
        created_at: now,
        updated_at: now,
    };
    diesel::insert_into(conversations::table)
        .values(&new_row)
        .execute(conn)
        .await
        .map_err(|err| StorageError::Internal(format!("failed to create conversation: {err}")))?;

    Ok(Conversation {
        id,
        title,
        weight_id,
        created_at: now,
        updated_at: now,
        messages: Vec::new(),
    })
}

/// Loads one active (non-deleted) conversation and its ordered active messages by `id`.
///
/// # Errors
/// Returns [`StorageError::NotFound`] if `id` does not exist or is soft-deleted, or
/// [`StorageError::Internal`] on SQLite query failure.
pub(crate) async fn get_conversation(
    conn: &mut AsyncSqliteConn,
    id: &str,
) -> Result<Conversation, StorageError> {
    // Load active conversation metadata first so missing or soft-deleted IDs return 404.
    let Some(conv) = conversations::table
        .filter(conversations::id.eq(id))
        .filter(conversations::deleted_at.is_null())
        .select(ConversationRow::as_select())
        .first(conn)
        .await
        .optional()
        .map_err(|err| StorageError::Internal(format!("failed to load conversation: {err}")))?
    else {
        return Err(StorageError::NotFound(format!(
            "conversation `{id}` was not found"
        )));
    };

    // Load all active messages in strict insertion order using the autoincrement primary key.
    let rows = messages::table
        .filter(messages::conversation_id.eq(&conv.id))
        .filter(messages::deleted_at.is_null())
        .order(messages::id.asc())
        .select(MessageRow::as_select())
        .load(conn)
        .await
        .map_err(|err| StorageError::Internal(format!("failed to query messages: {err}")))?;

    // Map persisted role strings back into domain Role variants.
    let messages = rows
        .into_iter()
        .map(|row| {
            let role = match row.role.as_str() {
                "user" => Role::User,
                "assistant" => Role::Assistant,
                other => {
                    return Err(StorageError::Internal(format!(
                        "unknown message role `{other}`"
                    )));
                }
            };
            Ok(StoredMessage {
                id: row.id,
                role,
                content: row.content,
                weights_name: row.weights_name,
                created_at: row.created_at,
            })
        })
        .collect::<Result<Vec<_>, _>>()?;

    Ok(Conversation {
        id: conv.id,
        title: conv.title,
        weight_id: conv.weight_id,
        created_at: conv.created_at,
        updated_at: conv.updated_at,
        messages,
    })
}

/// Renames active conversation `id` to the trimmed `title` and refreshes `updated_at`.
///
/// # Errors
/// Returns [`StorageError::InvalidInput`] if `title` is blank, [`StorageError::NotFound`] if `id`
/// does not exist or is soft-deleted, or [`StorageError::Internal`] on SQLite failure.
pub(crate) async fn rename_conversation(
    conn: &mut AsyncSqliteConn,
    id: &str,
    title: &str,
) -> Result<Conversation, StorageError> {
    // Reject blank titles before touching SQLite.
    let trimmed = title.trim();
    if trimmed.is_empty() {
        return Err(StorageError::InvalidInput(
            "conversation title must not be empty".to_string(),
        ));
    }

    // Update title and updated_at on active rows only, returning NotFound when no row matched.
    let affected = diesel::update(
        conversations::table
            .filter(conversations::id.eq(id))
            .filter(conversations::deleted_at.is_null()),
    )
    .set((
        conversations::title.eq(trimmed),
        conversations::updated_at.eq(now_millis()),
    ))
    .execute(conn)
    .await
    .map_err(|err| StorageError::Internal(format!("failed to rename conversation: {err}")))?;

    if affected == 0 {
        return Err(StorageError::NotFound(format!(
            "conversation `{id}` was not found"
        )));
    }

    // Return the refreshed conversation including its saved messages.
    get_conversation(conn, id).await
}

/// Soft-deletes active conversation `id` and all of its active messages by stamping `deleted_at`,
/// and clears `settings.active_conversation_id` when it references `id`.
///
/// # Errors
/// Returns [`StorageError::NotFound`] if `id` does not exist or is already soft-deleted, or
/// [`StorageError::Internal`] on SQLite failure.
pub(crate) async fn delete_conversation(
    conn: &mut AsyncSqliteConn,
    id: &str,
) -> Result<(), StorageError> {
    // Soft-delete conversation, child messages, and any active settings reference atomically.
    conn.transaction(async |tx| {
        let now = now_millis();

        // Mark the active conversation as deleted; reject unknown or already deleted IDs.
        let affected = diesel::update(
            conversations::table
                .filter(conversations::id.eq(id))
                .filter(conversations::deleted_at.is_null()),
        )
        .set((
            conversations::deleted_at.eq(Some(now)),
            conversations::updated_at.eq(now),
        ))
        .execute(tx)
        .await
        .map_err(|err| StorageError::Internal(format!("failed to delete conversation: {err}")))?;

        if affected == 0 {
            return Err(StorageError::NotFound(format!(
                "conversation `{id}` was not found"
            )));
        }

        // Soft-delete all active messages belonging to this conversation with the same timestamp.
        diesel::update(
            messages::table
                .filter(messages::conversation_id.eq(id))
                .filter(messages::deleted_at.is_null()),
        )
        .set(messages::deleted_at.eq(Some(now)))
        .execute(tx)
        .await
        .map_err(|err| {
            StorageError::Internal(format!("failed to delete conversation messages: {err}"))
        })?;

        // Clear active_conversation_id when settings currently point to the soft-deleted thread.
        diesel::update(
            settings::table
                .filter(settings::id.eq(SETTINGS_ROW_ID))
                .filter(settings::active_conversation_id.eq(id)),
        )
        .set((
            settings::active_conversation_id.eq(None::<String>),
            settings::updated_at.eq(now),
        ))
        .execute(tx)
        .await
        .map_err(|err| {
            StorageError::Internal(format!("failed to clear active conversation: {err}"))
        })?;

        Ok(())
    })
    .await
}

/// Appends one message to active conversation `conversation_id`, auto-titling default `"New chat"`
/// conversations from the first user message, and updates `updated_at` and optional `weight_id`.
///
/// # Errors
/// Returns [`StorageError::InvalidInput`] if `content` is empty/blank, [`StorageError::NotFound`]
/// if `conversation_id` does not exist or is soft-deleted, or [`StorageError::Internal`] on SQLite
/// failure.
pub(crate) async fn append_message(
    conn: &mut AsyncSqliteConn,
    conversation_id: &str,
    role: Role,
    content: &str,
    weights_name: Option<&str>,
    weight_id: Option<&str>,
) -> Result<StoredMessage, StorageError> {
    // Trim user prompts while preserving generated assistant whitespace; reject blank messages.
    let stored_content = match role {
        Role::User => content.trim(),
        Role::Assistant => content,
    };
    if stored_content.trim().is_empty() {
        return Err(StorageError::InvalidInput(
            "message content must not be empty".to_string(),
        ));
    }

    // Wrap message insert and conversation metadata update in one atomic async Diesel transaction.
    conn.transaction(async |tx| {
        // Verify the parent conversation exists and is active, reading its title and weight_id.
        let Some((current_title, current_weight_id)) = conversations::table
            .filter(conversations::id.eq(conversation_id))
            .filter(conversations::deleted_at.is_null())
            .select((conversations::title, conversations::weight_id))
            .first::<(String, Option<String>)>(tx)
            .await
            .optional()
            .map_err(|err| StorageError::Internal(format!("failed to check conversation: {err}")))?
        else {
            return Err(StorageError::NotFound(format!(
                "conversation `{conversation_id}` was not found"
            )));
        };

        // Insert the message row and capture its autoincrement ID via RETURNING.
        let now = now_millis();
        let role_str = match role {
            Role::User => "user",
            Role::Assistant => "assistant",
        };
        let new_message = NewMessageRow {
            conversation_id,
            role: role_str,
            content: stored_content,
            weights_name,
            created_at: now,
        };
        let message_id: i64 = diesel::insert_into(messages::table)
            .values(&new_message)
            .returning(messages::id)
            .get_result(tx)
            .await
            .map_err(|err| StorageError::Internal(format!("failed to insert message: {err}")))?;

        // Auto-title default "New chat" conversations from the first user prompt and refresh metadata.
        let next_title = if role == Role::User && current_title == DEFAULT_TITLE {
            derive_title(stored_content)
        } else {
            current_title
        };
        let next_weight_id = weight_id.map(str::to_string).or(current_weight_id);

        diesel::update(
            conversations::table
                .filter(conversations::id.eq(conversation_id))
                .filter(conversations::deleted_at.is_null()),
        )
        .set((
            conversations::title.eq(&next_title),
            conversations::weight_id.eq(&next_weight_id),
            conversations::updated_at.eq(now),
        ))
        .execute(tx)
        .await
        .map_err(|err| {
            StorageError::Internal(format!("failed to update conversation timestamp: {err}"))
        })?;

        Ok(StoredMessage {
            id: message_id,
            role,
            content: stored_content.to_string(),
            weights_name: weights_name.map(str::to_string),
            created_at: now,
        })
    })
    .await
}

/// Collapses whitespace in `text` into a single-line title capped at [`MAX_AUTO_TITLE_CHARS`]
/// characters.
fn derive_title(text: &str) -> String {
    let single_line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut chars = single_line.chars();
    let prefix: String = chars.by_ref().take(MAX_AUTO_TITLE_CHARS).collect();
    if chars.next().is_some() {
        format!("{}...", prefix.trim_end())
    } else if prefix.is_empty() {
        DEFAULT_TITLE.to_string()
    } else {
        prefix
    }
}
