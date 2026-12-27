//! Async Diesel queries and updates for `conversations` and `messages` tables.
//!
//! All deletions are soft deletes stamped with `deleted_at` and excluded from active reads.

use std::collections::HashSet;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use diesel::prelude::*;
use diesel_async::{AsyncConnection, RunQueryDsl};
use protocol::{
    Conversation, ConversationSummary, DEFAULT_CONVERSATION_TITLE, Role, StoredMessage, WebSource,
};
use uuid::Uuid;

use crate::{
    db::{AsyncSqliteConn, SETTINGS_ROW_ID, normalize_optional_text, now_millis},
    error::StorageError,
    models::{ConversationRow, MessageRow, NewConversationRow, NewMessageRow},
    schema::{conversations, messages, settings},
    store::Storage,
};

const MAX_AUTO_TITLE_CHARS: usize = 60;
const LAST_REPLY_CHANGED_MSG: &str =
    "The last assistant reply changed before saving. Reload the chat and try again.";
const CONVERSATION_CHANGED_MSG: &str =
    "The conversation changed before saving. Reload the chat and try again.";

/// Parameters for atomically replacing an active user message and all later turns via
/// [`Storage::replace_from_user_message`] or [`Storage::spawn_replace_from_user_message`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserMessageEdit {
    pub conversation_id: String,
    pub target_message_id: i64,
    pub expected_last_message_id: i64,
    pub user_content: String,
    pub assistant_content: String,
    pub weights_name: Option<String>,
    pub weight_id: Option<String>,
    pub sources: Vec<WebSource>,
}

impl Storage {
    /// Lists all active (non-deleted) persisted conversations ordered by most recently updated first.
    ///
    /// # Errors
    /// Returns [`StorageError::Internal`] if querying SQLite fails.
    pub async fn list_conversations(&self) -> Result<Vec<ConversationSummary>, StorageError> {
        let mut conn = self.conn.lock().await;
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
            .load(&mut *conn)
            .await
            .map_err(StorageError::db_err("failed to query conversations"))?;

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

    /// Inserts a new empty conversation using `title` (or `"New chat"` when omitted/blank) and
    /// returns the created [`Conversation`].
    ///
    /// # Errors
    /// Returns [`StorageError::Internal`] if the SQLite insert fails.
    pub async fn create_conversation(
        &self,
        title: Option<&str>,
        weight_id: Option<&str>,
    ) -> Result<Conversation, StorageError> {
        self.create_conversation_with_key(title, weight_id, None)
            .await
    }

    /// Replays a keyed creation using its original conversation. Unkeyed calls create a new row.
    ///
    /// # Errors
    /// Returns an error for an invalid UUID, a deleted conversation, or a database failure.
    pub async fn create_conversation_with_key(
        &self,
        title: Option<&str>,
        weight_id: Option<&str>,
        key: Option<&str>,
    ) -> Result<Conversation, StorageError> {
        // Separate client keys from server-generated conversation IDs.
        let id = match key {
            Some(key) => format!(
                "chat-{}",
                Uuid::parse_str(key)
                    .map_err(|_| StorageError::InvalidInput("Invalid creation key".into()))?
            ),
            None => Uuid::new_v4().to_string(),
        };
        // Normalize optional title and weight_id, falling back to "New chat" when blank.
        let title = normalize_optional_text(title)
            .unwrap_or_else(|| DEFAULT_CONVERSATION_TITLE.to_string());
        let weight_id = normalize_optional_text(weight_id);
        let now = now_millis();

        // Insert the empty conversation row with identical initial created_at and updated_at.
        let new_row = NewConversationRow {
            id: &id,
            title: &title,
            weight_id: weight_id.as_deref(),
            created_at: now,
            updated_at: now,
        };
        let mut conn = self.conn.lock().await;
        let inserted = diesel::insert_into(conversations::table)
            .values(&new_row)
            .on_conflict(conversations::id)
            .do_nothing()
            .execute(&mut *conn)
            .await
            .map_err(StorageError::db_err("failed to create conversation"))?;

        if inserted == 0 {
            return load_conversation(&mut conn, &id).await;
        }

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
    pub async fn get_conversation(&self, id: &str) -> Result<Conversation, StorageError> {
        let mut conn = self.conn.lock().await;
        load_conversation(&mut conn, id).await
    }

    /// Renames active conversation `id` to the trimmed `title` and refreshes `updated_at`.
    ///
    /// # Errors
    /// Returns [`StorageError::InvalidInput`] if `title` is blank, [`StorageError::NotFound`] if
    /// `id` does not exist or is soft-deleted, or [`StorageError::Internal`] on SQLite failure.
    pub async fn rename_conversation(
        &self,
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
        let mut conn = self.conn.lock().await;
        let affected = diesel::update(
            conversations::table
                .filter(conversations::id.eq(id))
                .filter(conversations::deleted_at.is_null()),
        )
        .set((
            conversations::title.eq(trimmed),
            conversations::updated_at.eq(now_millis()),
        ))
        .execute(&mut *conn)
        .await
        .map_err(StorageError::db_err("failed to rename conversation"))?;

        if affected == 0 {
            return Err(StorageError::conv_not_found(id));
        }

        // Return the refreshed conversation including its saved messages.
        load_conversation(&mut conn, id).await
    }

    /// Atomically clones active history from `source_conversation_id` into a new independent
    /// conversation without mutating `settings.active_conversation_id`.
    ///
    /// Assistant targets clone active messages inclusively (`id <= message_id`), whereas user
    /// targets clone strictly prior active context (`id < message_id`) so callers can prefill the
    /// user prompt for editing. When `key` is provided, repeated calls with the same UUID replay
    /// the original forked conversation (or return [`StorageError::NotFound`] if that fork was
    /// soft-deleted).
    ///
    /// # Errors
    /// Returns [`StorageError::InvalidInput`] if `message_id <= 0`, `title` is explicitly blank,
    /// or `key` is not a valid UUID; [`StorageError::NotFound`] if `source_conversation_id` or
    /// `message_id` does not exist or is soft-deleted (or if a keyed fork was soft-deleted); or
    /// [`StorageError::Internal`] on SQLite query failure.
    pub async fn fork_conversation(
        &self,
        source_conversation_id: &str,
        message_id: i64,
        title: Option<&str>,
        active_weight_id: Option<&str>,
        key: Option<&str>,
    ) -> Result<Conversation, StorageError> {
        // Validate input bounds and parse optional idempotency key before locking SQLite.
        if message_id <= 0 {
            return Err(StorageError::InvalidInput(
                "message id must be positive".to_string(),
            ));
        }
        let explicit_title = match title {
            Some(raw) => {
                let trimmed = raw.trim();
                if trimmed.is_empty() {
                    return Err(StorageError::InvalidInput(
                        "conversation title must not be empty".to_string(),
                    ));
                }
                Some(trimmed.to_string())
            }
            None => None,
        };
        let new_id = match key {
            Some(raw_key) => format!(
                "fork-{}",
                Uuid::parse_str(raw_key)
                    .map_err(|_| StorageError::InvalidInput("Invalid fork key".into()))?
            ),
            None => Uuid::new_v4().to_string(),
        };
        let active_weight_id = normalize_optional_text(active_weight_id);

        // Execute idempotency replay, source/target checks, auto-naming, and cloning atomically.
        let mut conn = self.conn.lock().await;
        conn.transaction(async |tx| {
            // Replay an existing keyed fork (active -> Conversation, soft-deleted -> NotFound).
            if key.is_some() {
                let existing = conversations::table
                    .filter(conversations::id.eq(&new_id))
                    .select(conversations::id)
                    .first::<String>(tx)
                    .await
                    .optional()
                    .map_err(StorageError::db_err("failed to check fork key"))?;
                if existing.is_some() {
                    return load_conversation(tx, &new_id).await;
                }
            }

            // Verify active source conversation and target message inside the same transaction.
            let (source_title, source_weight_id) = conversations::table
                .filter(conversations::id.eq(source_conversation_id))
                .filter(conversations::deleted_at.is_null())
                .select((conversations::title, conversations::weight_id))
                .first::<(String, Option<String>)>(tx)
                .await
                .optional()
                .map_err(StorageError::db_err("failed to load source conversation"))?
                .ok_or_else(|| StorageError::conv_not_found(source_conversation_id))?;

            let target_role_raw = messages::table
                .filter(messages::id.eq(message_id))
                .filter(messages::conversation_id.eq(source_conversation_id))
                .filter(messages::deleted_at.is_null())
                .select(messages::role)
                .first::<String>(tx)
                .await
                .optional()
                .map_err(StorageError::db_err("failed to load target message"))?
                .ok_or_else(|| {
                    StorageError::NotFound(format!(
                        "message `{message_id}` was not found in conversation `{source_conversation_id}`"
                    ))
                })?;
            let target_role = target_role_raw
                .parse::<Role>()
                .map_err(StorageError::Internal)?;

            // Load active source messages up to (assistant) or strictly before (user) target_id.
            let source_messages: Vec<MessageRow> = match target_role {
                Role::Assistant => messages::table
                    .filter(messages::conversation_id.eq(source_conversation_id))
                    .filter(messages::deleted_at.is_null())
                    .filter(messages::id.le(message_id))
                    .order(messages::id.asc())
                    .select(MessageRow::as_select())
                    .load(tx)
                    .await
                    .map_err(StorageError::db_err("failed to load messages to fork"))?,
                Role::User => messages::table
                    .filter(messages::conversation_id.eq(source_conversation_id))
                    .filter(messages::deleted_at.is_null())
                    .filter(messages::id.lt(message_id))
                    .order(messages::id.asc())
                    .select(MessageRow::as_select())
                    .load(tx)
                    .await
                    .map_err(StorageError::db_err("failed to load messages to fork"))?,
            };

            // Derive a collision-free title from active conversations unless explicitly provided.
            let next_title = match explicit_title {
                Some(title) => title,
                None => {
                    let active_titles: HashSet<String> = conversations::table
                        .filter(conversations::deleted_at.is_null())
                        .select(conversations::title)
                        .load::<String>(tx)
                        .await
                        .map_err(StorageError::db_err("failed to list conversation titles"))?
                        .into_iter()
                        .collect();
                    derive_fork_title(&source_title, &active_titles)
                }
            };

            // Insert the forked conversation and clone active messages preserving order and metadata.
            let now = now_millis();
            let next_weight_id = active_weight_id.or(source_weight_id);
            let new_conv = NewConversationRow {
                id: &new_id,
                title: &next_title,
                weight_id: next_weight_id.as_deref(),
                created_at: now,
                updated_at: now,
            };
            diesel::insert_into(conversations::table)
                .values(&new_conv)
                .execute(tx)
                .await
                .map_err(StorageError::db_err("failed to create forked conversation"))?;

            for msg in &source_messages {
                let cloned = NewMessageRow {
                    conversation_id: &new_id,
                    role: &msg.role,
                    content: &msg.content,
                    weights_name: msg.weights_name.as_deref(),
                    sources_json: msg.sources_json.as_deref(),
                    created_at: msg.created_at,
                };
                diesel::insert_into(messages::table)
                    .values(&cloned)
                    .execute(tx)
                    .await
                    .map_err(StorageError::db_err("failed to clone forked message"))?;
            }

            // Return the newly inserted conversation with its freshly assigned message IDs.
            load_conversation(tx, &new_id).await
        })
        .await
    }

    /// Soft-deletes active conversation `id` and all of its active messages by stamping
    /// `deleted_at`, and clears `settings.active_conversation_id` when it references `id`.
    ///
    /// # Errors
    /// Returns [`StorageError::NotFound`] if `id` does not exist or is already soft-deleted, or
    /// [`StorageError::Internal`] on SQLite failure.
    pub async fn delete_conversation(&self, id: &str) -> Result<(), StorageError> {
        // Soft-delete conversation, child messages, and any active settings reference atomically.
        let mut conn = self.conn.lock().await;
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
            .map_err(StorageError::db_err("failed to delete conversation"))?;

            if affected == 0 {
                return Err(StorageError::conv_not_found(id));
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
            .map_err(StorageError::db_err(
                "failed to delete conversation messages",
            ))?;

            // Clear active_conversation_id when settings currently point to the soft-deleted thread.
            diesel::update(
                settings::table
                    .filter(settings::id.eq(SETTINGS_ROW_ID))
                    .filter(settings::active_conversation_id.eq(id)),
            )
            .set((
                settings::active_conversation_id.eq(None::<String>),
                settings::applied_selection_ticket.eq(settings::issued_selection_ticket + 1),
                settings::issued_selection_ticket.eq(settings::issued_selection_ticket + 1),
                settings::updated_at.eq(now),
            ))
            .execute(tx)
            .await
            .map_err(StorageError::db_err("failed to clear active conversation"))?;

            Ok(())
        })
        .await
    }

    /// Appends one message to active conversation `conversation_id`, auto-titling default
    /// `"New chat"` conversations from the first user message, and updates `updated_at` and
    /// optional `weight_id`.
    ///
    /// # Errors
    /// Returns [`StorageError::InvalidInput`] if `content` is empty/blank,
    /// [`StorageError::NotFound`] if `conversation_id` does not exist or is soft-deleted, or
    /// [`StorageError::Internal`] on SQLite failure.
    pub async fn append_message(
        &self,
        conversation_id: &str,
        role: Role,
        content: &str,
        weights_name: Option<&str>,
        weight_id: Option<&str>,
    ) -> Result<StoredMessage, StorageError> {
        self.append_message_with_sources(
            conversation_id,
            role,
            content,
            weights_name,
            weight_id,
            &[],
        )
        .await
    }

    /// Appends one message with optional cited [`WebSource`] entries to active conversation
    /// `conversation_id`, auto-titling default `"New chat"` conversations from the first user
    /// message, and updates `updated_at` and optional `weight_id`.
    ///
    /// # Errors
    /// Returns [`StorageError::InvalidInput`] if `content` is empty/blank,
    /// [`StorageError::NotFound`] if `conversation_id` does not exist or is soft-deleted, or
    /// [`StorageError::Internal`] on SQLite or serialization failure.
    pub async fn append_message_with_sources(
        &self,
        conversation_id: &str,
        role: Role,
        content: &str,
        weights_name: Option<&str>,
        weight_id: Option<&str>,
        sources: &[WebSource],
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

        let sources_json = encode_sources(sources)?;

        // Wrap message insert and conversation metadata update in one atomic async Diesel transaction.
        let mut conn = self.conn.lock().await;
        conn.transaction(async |tx| {
            // Verify the parent conversation exists and is active, reading its title and weight_id.
            let (current_title, current_weight_id) = conversations::table
                .filter(conversations::id.eq(conversation_id))
                .filter(conversations::deleted_at.is_null())
                .select((conversations::title, conversations::weight_id))
                .first::<(String, Option<String>)>(tx)
                .await
                .optional()
                .map_err(StorageError::db_err("failed to check conversation"))?
                .ok_or_else(|| StorageError::conv_not_found(conversation_id))?;

            // Insert the message row and capture its autoincrement ID via RETURNING.
            let now = now_millis();
            let new_message = NewMessageRow {
                conversation_id,
                role: role.as_str(),
                content: stored_content,
                weights_name,
                sources_json: sources_json.as_deref(),
                created_at: now,
            };
            let message_id: i64 = diesel::insert_into(messages::table)
                .values(&new_message)
                .returning(messages::id)
                .get_result(tx)
                .await
                .map_err(StorageError::db_err("failed to insert message"))?;

            // Auto-title default "New chat" conversations from the first user prompt and refresh metadata.
            let next_title = if role == Role::User && current_title == DEFAULT_CONVERSATION_TITLE {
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
            .map_err(StorageError::db_err(
                "failed to update conversation timestamp",
            ))?;

            Ok(StoredMessage {
                id: message_id,
                role,
                content: stored_content.to_string(),
                weights_name: weights_name.map(str::to_string),
                sources: sources.to_vec(),
                created_at: now,
            })
        })
        .await
    }

    /// Atomically soft-deletes the latest active assistant message (`expected_message_id`) in
    /// `conversation_id`, inserts a replacement assistant reply with optional cited [`WebSource`]
    /// entries, and refreshes `updated_at` and optional `weight_id` while preserving the
    /// conversation title.
    ///
    /// # Errors
    /// Returns [`StorageError::InvalidInput`] if `expected_message_id <= 0` or `content` is
    /// empty/blank, [`StorageError::NotFound`] if `conversation_id` does not exist or is
    /// soft-deleted, [`StorageError::Conflict`] if `expected_message_id` is no longer the latest
    /// active assistant message, or [`StorageError::Internal`] on SQLite or serialization failure.
    pub async fn replace_last_assistant_message(
        &self,
        conversation_id: &str,
        expected_message_id: i64,
        content: &str,
        weights_name: Option<&str>,
        weight_id: Option<&str>,
        sources: &[WebSource],
    ) -> Result<StoredMessage, StorageError> {
        // Guard input bounds and serialize optional sources before opening a SQLite transaction.
        if expected_message_id <= 0 {
            return Err(StorageError::InvalidInput(
                "expected message id must be positive".to_string(),
            ));
        }
        if content.trim().is_empty() {
            return Err(StorageError::InvalidInput(
                "message content must not be empty".to_string(),
            ));
        }
        let sources_json = encode_sources(sources)?;

        // Soft-delete the expected tail reply, insert the replacement, and refresh metadata atomically.
        let mut conn = self.conn.lock().await;
        conn.transaction(async |tx| {
            // Verify the parent conversation exists and is active, reading its current weight_id.
            let current_weight_id = conversations::table
                .filter(conversations::id.eq(conversation_id))
                .filter(conversations::deleted_at.is_null())
                .select(conversations::weight_id)
                .first::<Option<String>>(tx)
                .await
                .optional()
                .map_err(StorageError::db_err("failed to check conversation"))?
                .ok_or_else(|| StorageError::conv_not_found(conversation_id))?;

            // Enforce compare-and-swap against the latest active message in this conversation.
            let latest = messages::table
                .filter(messages::conversation_id.eq(conversation_id))
                .filter(messages::deleted_at.is_null())
                .order(messages::id.desc())
                .select((messages::id, messages::role))
                .first::<(i64, String)>(tx)
                .await
                .optional()
                .map_err(StorageError::db_err("failed to check latest message"))?;
            match latest {
                Some((latest_id, latest_role))
                    if latest_id == expected_message_id
                        && latest_role == Role::Assistant.as_str() => {}
                _ => {
                    return Err(StorageError::Conflict(LAST_REPLY_CHANGED_MSG.to_string()));
                }
            }

            // Stamp deleted_at on the superseded assistant row using one shared transaction timestamp.
            let now = now_millis();
            let affected = diesel::update(
                messages::table
                    .filter(messages::id.eq(expected_message_id))
                    .filter(messages::conversation_id.eq(conversation_id))
                    .filter(messages::role.eq(Role::Assistant.as_str()))
                    .filter(messages::deleted_at.is_null()),
            )
            .set(messages::deleted_at.eq(Some(now)))
            .execute(tx)
            .await
            .map_err(StorageError::db_err(
                "failed to soft-delete replaced assistant message",
            ))?;
            if affected != 1 {
                return Err(StorageError::Conflict(LAST_REPLY_CHANGED_MSG.to_string()));
            }

            // Insert the replacement assistant row and capture its autoincrement ID via RETURNING.
            let new_message = NewMessageRow {
                conversation_id,
                role: Role::Assistant.as_str(),
                content,
                weights_name,
                sources_json: sources_json.as_deref(),
                created_at: now,
            };
            let message_id: i64 = diesel::insert_into(messages::table)
                .values(&new_message)
                .returning(messages::id)
                .get_result(tx)
                .await
                .map_err(StorageError::db_err("failed to insert replacement message"))?;

            // Refresh conversation weight_id and updated_at while preserving the existing title.
            let next_weight_id = weight_id.map(str::to_string).or(current_weight_id);
            diesel::update(
                conversations::table
                    .filter(conversations::id.eq(conversation_id))
                    .filter(conversations::deleted_at.is_null()),
            )
            .set((
                conversations::weight_id.eq(&next_weight_id),
                conversations::updated_at.eq(now),
            ))
            .execute(tx)
            .await
            .map_err(StorageError::db_err(
                "failed to update conversation timestamp",
            ))?;

            Ok(StoredMessage {
                id: message_id,
                role: Role::Assistant,
                content: content.to_string(),
                weights_name: weights_name.map(str::to_string),
                sources: sources.to_vec(),
                created_at: now,
            })
        })
        .await
    }

    /// Atomically soft-deletes an active user message (`edit.target_message_id`) and every later
    /// active message in `edit.conversation_id`, inserts the edited user message and its
    /// replacement assistant reply, refreshes `updated_at` and optional `weight_id`, and updates
    /// an auto-derived title when editing the first message of the conversation.
    ///
    /// # Errors
    /// Returns [`StorageError::InvalidInput`] if either ID is non-positive, either message body is
    /// blank, or the target row is not a user message; [`StorageError::NotFound`] if the
    /// conversation or target message does not exist or is soft-deleted;
    /// [`StorageError::Conflict`] if `edit.expected_last_message_id` is no longer the latest active
    /// message in the conversation; or [`StorageError::Internal`] on SQLite or serialization
    /// failure.
    pub async fn replace_from_user_message(
        &self,
        edit: &UserMessageEdit,
    ) -> Result<Conversation, StorageError> {
        // Guard input bounds and serialize optional sources before opening a SQLite transaction.
        if edit.target_message_id <= 0 {
            return Err(StorageError::InvalidInput(
                "target message id must be positive".to_string(),
            ));
        }
        if edit.expected_last_message_id <= 0 {
            return Err(StorageError::InvalidInput(
                "expected last message id must be positive".to_string(),
            ));
        }
        let trimmed_user = edit.user_content.trim();
        if trimmed_user.is_empty() || edit.assistant_content.trim().is_empty() {
            return Err(StorageError::InvalidInput(
                "message content must not be empty".to_string(),
            ));
        }
        let sources_json = encode_sources(&edit.sources)?;

        // Soft-delete the edited user turn and downstream turns, insert replacements, and refresh
        // conversation metadata inside one atomic SQLite transaction.
        let mut conn = self.conn.lock().await;
        conn.transaction(async |tx| {
            // Verify the parent conversation exists and is active, reading its title and weight_id.
            let (current_title, current_weight_id) = conversations::table
                .filter(conversations::id.eq(&edit.conversation_id))
                .filter(conversations::deleted_at.is_null())
                .select((conversations::title, conversations::weight_id))
                .first::<(String, Option<String>)>(tx)
                .await
                .optional()
                .map_err(StorageError::db_err("failed to check conversation"))?
                .ok_or_else(|| StorageError::conv_not_found(&edit.conversation_id))?;

            // Enforce compare-and-swap against the latest active message before looking up the
            // target row so concurrent edits report Conflict even if the target was soft-deleted.
            let latest_id = messages::table
                .filter(messages::conversation_id.eq(&edit.conversation_id))
                .filter(messages::deleted_at.is_null())
                .order(messages::id.desc())
                .select(messages::id)
                .first::<i64>(tx)
                .await
                .optional()
                .map_err(StorageError::db_err("failed to check latest message"))?;
            if latest_id != Some(edit.expected_last_message_id) {
                return Err(StorageError::Conflict(CONVERSATION_CHANGED_MSG.to_string()));
            }

            // Confirm the target row is active in this conversation and belongs to the user role.
            let (target_role, old_user_content) = messages::table
                .filter(messages::id.eq(edit.target_message_id))
                .filter(messages::conversation_id.eq(&edit.conversation_id))
                .filter(messages::deleted_at.is_null())
                .select((messages::role, messages::content))
                .first::<(String, String)>(tx)
                .await
                .optional()
                .map_err(StorageError::db_err("failed to load target message"))?
                .ok_or_else(|| {
                    StorageError::NotFound(format!(
                        "message `{}` was not found",
                        edit.target_message_id
                    ))
                })?;
            if target_role != Role::User.as_str() {
                return Err(StorageError::InvalidInput(
                    "only user messages can be edited".to_string(),
                ));
            }

            // Detect whether any active message precedes the edited turn so auto-title updates only
            // trigger when editing the first message of the conversation.
            let has_earlier = messages::table
                .filter(messages::conversation_id.eq(&edit.conversation_id))
                .filter(messages::deleted_at.is_null())
                .filter(messages::id.lt(edit.target_message_id))
                .select(messages::id)
                .first::<i64>(tx)
                .await
                .optional()
                .map_err(StorageError::db_err("failed to check earlier messages"))?
                .is_some();

            // Soft-delete the target message and every later active message with one timestamp.
            let now = now_millis();
            let affected = diesel::update(
                messages::table
                    .filter(messages::conversation_id.eq(&edit.conversation_id))
                    .filter(messages::id.ge(edit.target_message_id))
                    .filter(messages::deleted_at.is_null()),
            )
            .set(messages::deleted_at.eq(Some(now)))
            .execute(tx)
            .await
            .map_err(StorageError::db_err(
                "failed to soft-delete replaced messages",
            ))?;
            if affected == 0 {
                return Err(StorageError::Conflict(CONVERSATION_CHANGED_MSG.to_string()));
            }

            // Insert the edited user message first, then its replacement assistant reply so
            // autoincrement IDs preserve strict chronological order after kept turns.
            let new_user = NewMessageRow {
                conversation_id: &edit.conversation_id,
                role: Role::User.as_str(),
                content: trimmed_user,
                weights_name: None,
                sources_json: None,
                created_at: now,
            };
            diesel::insert_into(messages::table)
                .values(&new_user)
                .execute(tx)
                .await
                .map_err(StorageError::db_err("failed to insert edited user message"))?;

            let new_assistant = NewMessageRow {
                conversation_id: &edit.conversation_id,
                role: Role::Assistant.as_str(),
                content: &edit.assistant_content,
                weights_name: edit.weights_name.as_deref(),
                sources_json: sources_json.as_deref(),
                created_at: now,
            };
            diesel::insert_into(messages::table)
                .values(&new_assistant)
                .execute(tx)
                .await
                .map_err(StorageError::db_err(
                    "failed to insert replacement assistant message",
                ))?;

            // Keep manual custom titles intact; refresh only default or auto-derived first-turn titles.
            let next_title = if !has_earlier
                && (current_title == DEFAULT_CONVERSATION_TITLE
                    || current_title == derive_title(&old_user_content))
            {
                derive_title(trimmed_user)
            } else {
                current_title
            };
            let next_weight_id = edit.weight_id.clone().or(current_weight_id);
            diesel::update(
                conversations::table
                    .filter(conversations::id.eq(&edit.conversation_id))
                    .filter(conversations::deleted_at.is_null()),
            )
            .set((
                conversations::title.eq(&next_title),
                conversations::weight_id.eq(&next_weight_id),
                conversations::updated_at.eq(now),
            ))
            .execute(tx)
            .await
            .map_err(StorageError::db_err(
                "failed to update conversation metadata",
            ))?;

            load_conversation(tx, &edit.conversation_id).await
        })
        .await
    }

    /// Spawns [`Storage::append_message_with_sources`] onto the async runtime so callers can
    /// either await completion or detach on stream drop without cancelling the in-flight SQLite
    /// write.
    pub fn spawn_append_message(
        self: &Arc<Self>,
        conversation_id: String,
        role: Role,
        content: String,
        weights_name: Option<String>,
        weight_id: Option<String>,
        sources: Vec<WebSource>,
    ) -> Pin<Box<dyn Future<Output = Result<StoredMessage, StorageError>> + Send + 'static>> {
        let storage = Arc::clone(self);
        let handle = tokio::spawn(async move {
            storage
                .append_message_with_sources(
                    &conversation_id,
                    role,
                    &content,
                    weights_name.as_deref(),
                    weight_id.as_deref(),
                    &sources,
                )
                .await
        });
        Box::pin(async move {
            handle
                .await
                .map_err(StorageError::db_err("detached message save task failed"))?
        })
    }

    /// Spawns [`Storage::replace_last_assistant_message`] onto the async runtime so callers can
    /// either await completion or detach on stream drop without cancelling the in-flight SQLite
    /// replacement write.
    pub fn spawn_replace_last_assistant_message(
        self: &Arc<Self>,
        conversation_id: String,
        expected_message_id: i64,
        content: String,
        weights_name: Option<String>,
        weight_id: Option<String>,
        sources: Vec<WebSource>,
    ) -> Pin<Box<dyn Future<Output = Result<StoredMessage, StorageError>> + Send + 'static>> {
        let storage = Arc::clone(self);
        let handle = tokio::spawn(async move {
            storage
                .replace_last_assistant_message(
                    &conversation_id,
                    expected_message_id,
                    &content,
                    weights_name.as_deref(),
                    weight_id.as_deref(),
                    &sources,
                )
                .await
        });
        Box::pin(async move {
            handle
                .await
                .map_err(StorageError::db_err("detached message replace task failed"))?
        })
    }

    /// Spawns [`Storage::replace_from_user_message`] onto the async runtime so callers can either
    /// await completion or detach on stream drop without cancelling the in-flight SQLite
    /// replacement write.
    pub fn spawn_replace_from_user_message(
        self: &Arc<Self>,
        edit: UserMessageEdit,
    ) -> Pin<Box<dyn Future<Output = Result<Conversation, StorageError>> + Send + 'static>> {
        let storage = Arc::clone(self);
        let handle = tokio::spawn(async move { storage.replace_from_user_message(&edit).await });
        Box::pin(async move {
            handle.await.map_err(StorageError::db_err(
                "detached user message edit task failed",
            ))?
        })
    }
}

/// Loads one active conversation and its ordered messages on an already-locked connection.
///
/// # Errors
/// Returns [`StorageError::NotFound`] if `id` does not exist or is soft-deleted, or
/// [`StorageError::Internal`] on SQLite query failure.
async fn load_conversation(
    conn: &mut AsyncSqliteConn,
    id: &str,
) -> Result<Conversation, StorageError> {
    // Load active conversation metadata first so missing or soft-deleted IDs return 404.
    let conv = conversations::table
        .filter(conversations::id.eq(id))
        .filter(conversations::deleted_at.is_null())
        .select(ConversationRow::as_select())
        .first(conn)
        .await
        .optional()
        .map_err(StorageError::db_err("failed to load conversation"))?
        .ok_or_else(|| StorageError::conv_not_found(id))?;

    // Load all active messages in strict insertion order using the autoincrement primary key.
    let rows = messages::table
        .filter(messages::conversation_id.eq(&conv.id))
        .filter(messages::deleted_at.is_null())
        .order(messages::id.asc())
        .select(MessageRow::as_select())
        .load(conn)
        .await
        .map_err(StorageError::db_err("failed to query messages"))?;

    // Map persisted role strings and optional source JSON back into domain types.
    let messages = rows
        .into_iter()
        .map(|row| {
            let role = row.role.parse::<Role>().map_err(StorageError::Internal)?;
            let sources = match row.sources_json {
                Some(raw) if !raw.trim().is_empty() => {
                    serde_json::from_str(&raw).map_err(|err| {
                        StorageError::Internal(format!("invalid sources JSON: {err}"))
                    })?
                }
                _ => Vec::new(),
            };
            Ok(StoredMessage {
                id: row.id,
                role,
                content: row.content,
                weights_name: row.weights_name,
                sources,
                created_at: row.created_at,
            })
        })
        .collect::<Result<Vec<_>, StorageError>>()?;

    Ok(Conversation {
        id: conv.id,
        title: conv.title,
        weight_id: conv.weight_id,
        created_at: conv.created_at,
        updated_at: conv.updated_at,
        messages,
    })
}

/// Serializes non-empty cited [`WebSource`] entries into JSON for SQLite storage.
///
/// # Errors
/// Returns [`StorageError::Internal`] if JSON encoding fails.
fn encode_sources(sources: &[WebSource]) -> Result<Option<String>, StorageError> {
    if sources.is_empty() {
        return Ok(None);
    }
    serde_json::to_string(sources)
        .map(Some)
        .map_err(|err| StorageError::Internal(format!("failed to encode sources: {err}")))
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
        DEFAULT_CONVERSATION_TITLE.to_string()
    } else {
        prefix
    }
}

/// Strips trailing ` (fork)` or ` (fork N)` (`N >= 2`) suffixes from `title` to find the base
/// conversation name for collision-free fork naming.
fn strip_fork_suffix(title: &str) -> &str {
    let mut current = title.trim();
    loop {
        let stripped = if let Some(prefix) = current.strip_suffix(" (fork)") {
            Some(prefix.trim_end())
        } else if let Some(without_close) = current.strip_suffix(')')
            && let Some((prefix, digits)) = without_close.rsplit_once(" (fork ")
            && !digits.is_empty()
            && !digits.starts_with('0')
            && digits.bytes().all(|b| b.is_ascii_digit())
            && digits.parse::<u64>().is_ok_and(|n| n >= 2)
        {
            Some(prefix.trim_end())
        } else {
            None
        };
        match stripped {
            Some(next) if !next.is_empty() => current = next,
            _ => break,
        }
    }
    if current.is_empty() {
        DEFAULT_CONVERSATION_TITLE
    } else {
        current
    }
}

/// Picks the lowest unused `<base> (fork)` or `<base> (fork N)` (`N >= 2`) title among active
/// conversations.
fn derive_fork_title(source_title: &str, active_titles: &HashSet<String>) -> String {
    let base = strip_fork_suffix(source_title);
    let first = format!("{base} (fork)");
    if !active_titles.contains(&first) {
        return first;
    }
    let mut n = 2u64;
    loop {
        let candidate = format!("{base} (fork {n})");
        if !active_titles.contains(&candidate) {
            return candidate;
        }
        n = n.saturating_add(1);
    }
}
