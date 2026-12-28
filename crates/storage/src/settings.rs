//! Async Diesel queries and updates for the singleton `settings` table.

use diesel::prelude::*;
use diesel_async::{AsyncConnection, RunQueryDsl};
use garde::Validate;
use protocol::{
    CONTEXT_LENGTH_MAX, CONTEXT_LENGTH_MIN, DEFAULT_CONTEXT_LENGTH, IDLE_UNLOAD_MINUTES_MAX,
    IDLE_UNLOAD_MINUTES_MIN, KvCacheQuant, MAX_OUTPUT_TOKENS_MAX, MAX_OUTPUT_TOKENS_MIN, Settings,
    SettingsPatch,
};
use uuid::Uuid;

use crate::{
    db::{AsyncSqliteConn, SETTINGS_ROW_ID, normalize_optional_text, now_millis},
    error::StorageError,
    models::SettingsRow,
    schema::{conversations, messages, settings},
    store::Storage,
};

impl Storage {
    /// Reads the current persisted [`Settings`] along with database path and history counts.
    ///
    /// # Errors
    /// Returns [`StorageError::Internal`] if querying `settings` or history counts fails.
    pub async fn get_settings(&self) -> Result<Settings, StorageError> {
        let mut conn = self.conn.lock().await;
        read_settings(&mut conn, &self.storage_path).await
    }

    /// Reserves the order of a conversation choice without changing the active chat.
    ///
    /// # Errors
    /// Returns [`StorageError::Internal`] if SQLite cannot allocate a ticket.
    pub async fn issue_selection_ticket(&self) -> Result<i64, StorageError> {
        let mut conn = self.conn.lock().await;
        diesel::update(settings::table.find(SETTINGS_ROW_ID))
            .set(settings::issued_selection_ticket.eq(settings::issued_selection_ticket + 1))
            .returning(settings::issued_selection_ticket)
            .get_result(&mut *conn)
            .await
            .map_err(StorageError::db_err("failed to issue selection ticket"))
    }

    /// Validates and applies a partial [`SettingsPatch`] atomically, returning the updated
    /// [`Settings`].
    ///
    /// # Errors
    /// Returns [`StorageError::InvalidInput`] if `temperature` is outside `0.0..=2.0`, `top_p` is
    /// outside `(0.0, 1.0]`, `idle_unload_minutes` is outside `1..=1440`, `context_length` is
    /// outside `512..=262144`, `max_output_tokens` is outside `128..=65536`, or the conversation
    /// or ticket is invalid. Returns [`StorageError::SelectionChanged`] if a newer selection has
    /// already been saved, or [`StorageError::Internal`] if updating SQLite fails.
    pub async fn patch_settings(&self, patch: SettingsPatch) -> Result<Settings, StorageError> {
        // Enforce declarative garde rules before opening a SQLite transaction.
        patch
            .validate()
            .map_err(|report| StorageError::InvalidInput(report.to_string()))?;

        // Read, validate foreign-key existence, write, and snapshot inside one atomic transaction.
        let mut conn = self.conn.lock().await;
        let storage_path = &self.storage_path;
        conn.transaction(async |tx| {
            let current = load_settings_row(tx).await?;
            let ticket = selection_order(&current, &patch)?;
            if patch.selection_ticket == Some(current.applied_selection_ticket) {
                return read_settings(tx, storage_path).await;
            }
            let openai_api_enabled = patch
                .openai_api_enabled
                .unwrap_or(current.openai_api_enabled);
            let openai_api_require_key = patch
                .openai_api_require_key
                .unwrap_or(current.openai_api_require_key);
            let openai_api_key = if openai_api_require_key && current.openai_api_key.is_none() {
                Some(generate_openai_api_key())
            } else {
                current.openai_api_key
            };
            let updated = SettingsRow {
                applied_selection_ticket: ticket,
                issued_selection_ticket: current.issued_selection_ticket.max(ticket),
                id: SETTINGS_ROW_ID,
                active_weight_id: apply_nullable_patch(
                    patch.active_weight_id,
                    current.active_weight_id,
                ),
                auto_load_last_weights: patch
                    .auto_load_last_weights
                    .unwrap_or(current.auto_load_last_weights),
                active_conversation_id: apply_nullable_patch(
                    patch.active_conversation_id,
                    current.active_conversation_id,
                ),
                system_prompt: apply_nullable_patch(patch.system_prompt, current.system_prompt),
                temperature: patch.temperature.unwrap_or(current.temperature),
                top_p: patch.top_p.unwrap_or(current.top_p),
                updated_at: now_millis(),
                enable_thinking: patch.enable_thinking.unwrap_or(current.enable_thinking),
                enable_web_search: patch.enable_web_search.unwrap_or(current.enable_web_search),
                enable_python: patch.enable_python.unwrap_or(current.enable_python),
                idle_unload_minutes: apply_nullable_u32_patch(
                    patch.idle_unload_minutes,
                    current.idle_unload_minutes,
                ),
                context_length: patch
                    .context_length
                    .and_then(|v| i32::try_from(v).ok())
                    .unwrap_or(current.context_length),
                max_output_tokens: apply_nullable_u32_patch(
                    patch.max_output_tokens,
                    current.max_output_tokens,
                ),
                kv_cache_quant: patch
                    .kv_cache_quant
                    .map(|q| q.as_str().to_string())
                    .unwrap_or(current.kv_cache_quant),
                openai_api_enabled,
                openai_api_require_key,
                openai_api_key,
            };

            // Reject unknown or soft-deleted conversation IDs cleanly as 400 InvalidInput.
            if let Some(conv_id) = updated.active_conversation_id.as_deref() {
                let exists: bool = diesel::select(diesel::dsl::exists(
                    conversations::table
                        .filter(conversations::id.eq(conv_id))
                        .filter(conversations::deleted_at.is_null()),
                ))
                .get_result(tx)
                .await
                .map_err(StorageError::db_err("failed to verify active conversation"))?;
                if !exists {
                    return Err(StorageError::InvalidInput(format!(
                        "conversation `{conv_id}` does not exist"
                    )));
                }
            }

            // Persist the merged singleton settings row and return one fresh snapshot with counts.
            diesel::update(settings::table.find(SETTINGS_ROW_ID))
                .set(&updated)
                .execute(tx)
                .await
                .map_err(StorageError::db_err("failed to update settings"))?;

            read_settings(tx, storage_path).await
        })
        .await
    }

    /// Persists `weight_id` as the active weights identifier in the singleton `settings` row.
    ///
    /// # Errors
    /// Returns [`StorageError::Internal`] if the SQLite update fails.
    pub async fn set_active_weight_id(
        &self,
        weight_id: Option<String>,
    ) -> Result<(), StorageError> {
        let mut conn = self.conn.lock().await;
        let normalized = normalize_optional_text(weight_id.as_deref());
        diesel::update(settings::table.find(SETTINGS_ROW_ID))
            .set((
                settings::active_weight_id.eq(normalized),
                settings::updated_at.eq(now_millis()),
            ))
            .execute(&mut *conn)
            .await
            .map_err(StorageError::db_err("failed to update active weight"))?;
        Ok(())
    }

    /// Atomically generates and saves a fresh local OpenAI-compatible API key, ensuring
    /// `openai_api_require_key` is enabled, and returns the updated [`Settings`].
    ///
    /// # Errors
    /// Returns [`StorageError::Internal`] if updating SQLite or reading settings fails.
    pub async fn rotate_openai_api_key(&self) -> Result<Settings, StorageError> {
        let mut conn = self.conn.lock().await;
        let storage_path = &self.storage_path;
        conn.transaction(async |tx| {
            let next_key = generate_openai_api_key();
            diesel::update(settings::table.find(SETTINGS_ROW_ID))
                .set((
                    settings::openai_api_require_key.eq(true),
                    settings::openai_api_key.eq(Some(next_key)),
                    settings::updated_at.eq(now_millis()),
                ))
                .execute(tx)
                .await
                .map_err(StorageError::db_err("failed to rotate openai api key"))?;
            read_settings(tx, storage_path).await
        })
        .await
    }

    /// Clears `active_weight_id` in the singleton `settings` row when it matches `weight_id`.
    ///
    /// # Errors
    /// Returns [`StorageError::Internal`] if the SQLite update fails.
    pub async fn clear_active_weight_if_matches(
        &self,
        weight_id: &str,
    ) -> Result<(), StorageError> {
        let mut conn = self.conn.lock().await;
        diesel::update(
            settings::table
                .filter(settings::id.eq(SETTINGS_ROW_ID))
                .filter(settings::active_weight_id.eq(weight_id)),
        )
        .set((
            settings::active_weight_id.eq(None::<String>),
            settings::updated_at.eq(now_millis()),
        ))
        .execute(&mut *conn)
        .await
        .map_err(StorageError::db_err("failed to clear active weight"))?;
        Ok(())
    }
}

/// Finds the ticket to save with this patch. Legacy selection writes take the next ticket.
///
/// # Errors
/// Returns an input error for an unissued or misplaced ticket, or a conflict for a stale choice.
fn selection_order(current: &SettingsRow, patch: &SettingsPatch) -> Result<i64, StorageError> {
    let Some(ticket) = patch.selection_ticket else {
        return Ok(if patch.active_conversation_id.is_some() {
            current.issued_selection_ticket + 1
        } else {
            current.applied_selection_ticket
        });
    };
    let Some(choice) = &patch.active_conversation_id else {
        return Err(StorageError::InvalidInput(
            "A selection ticket needs a conversation selection".into(),
        ));
    };
    if ticket > current.issued_selection_ticket {
        return Err(StorageError::InvalidInput(
            "Unknown selection ticket".into(),
        ));
    }
    if ticket < current.applied_selection_ticket
        || (ticket == current.applied_selection_ticket
            && normalize_optional_text(choice.as_deref()) != current.active_conversation_id)
    {
        return Err(StorageError::SelectionChanged);
    }
    Ok(ticket)
}

/// Loads the singleton `settings` row (`id = 1`) without running history count queries.
///
/// # Errors
/// Returns [`StorageError::Internal`] if querying `settings` fails.
async fn load_settings_row(conn: &mut AsyncSqliteConn) -> Result<SettingsRow, StorageError> {
    settings::table
        .find(SETTINGS_ROW_ID)
        .select(SettingsRow::as_select())
        .first(conn)
        .await
        .map_err(StorageError::db_err("failed to read settings"))
}

/// Reads the singleton `settings` row along with live conversation and message counts.
///
/// # Errors
/// Returns [`StorageError::Internal`] if querying `settings` or history counts fails.
async fn read_settings(
    conn: &mut AsyncSqliteConn,
    storage_path: &str,
) -> Result<Settings, StorageError> {
    // Load the singleton settings row (id = 1) seeded during database bootstrap.
    let row = load_settings_row(conn).await?;

    // Compute live active conversation and message totals for the Settings storage summary.
    let conversation_count: i64 = conversations::table
        .filter(conversations::deleted_at.is_null())
        .count()
        .get_result(conn)
        .await
        .map_err(StorageError::db_err("failed to count conversations"))?;
    let message_count: i64 = messages::table
        .filter(messages::deleted_at.is_null())
        .count()
        .get_result(conn)
        .await
        .map_err(StorageError::db_err("failed to count messages"))?;

    Ok(Settings {
        active_weight_id: row.active_weight_id,
        auto_load_last_weights: row.auto_load_last_weights,
        idle_unload_minutes: row
            .idle_unload_minutes
            .and_then(|minutes| u32::try_from(minutes).ok())
            .filter(|minutes| {
                (IDLE_UNLOAD_MINUTES_MIN..=IDLE_UNLOAD_MINUTES_MAX).contains(minutes)
            }),
        active_conversation_id: row.active_conversation_id,
        system_prompt: row.system_prompt,
        temperature: row.temperature,
        top_p: row.top_p,
        enable_thinking: row.enable_thinking,
        enable_web_search: row.enable_web_search,
        enable_python: row.enable_python,
        context_length: u32::try_from(row.context_length)
            .map(|tokens| tokens.clamp(CONTEXT_LENGTH_MIN, CONTEXT_LENGTH_MAX))
            .unwrap_or(DEFAULT_CONTEXT_LENGTH),
        max_output_tokens: row
            .max_output_tokens
            .and_then(|tokens| u32::try_from(tokens).ok())
            .map(|tokens| tokens.clamp(MAX_OUTPUT_TOKENS_MIN, MAX_OUTPUT_TOKENS_MAX)),
        kv_cache_quant: row
            .kv_cache_quant
            .parse::<KvCacheQuant>()
            .unwrap_or_default(),
        openai_api_enabled: row.openai_api_enabled,
        openai_api_require_key: row.openai_api_require_key,
        openai_api_key: row.openai_api_key,
        openai_api_base_url: None,
        storage_path: storage_path.to_string(),
        conversation_count: u64::try_from(conversation_count).unwrap_or(0),
        message_count: u64::try_from(message_count).unwrap_or(0),
    })
}

/// Generates a CSPRNG local API key prefixed with `lc-` (244 bits of random entropy).
fn generate_openai_api_key() -> String {
    format!("lc-{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple())
}

/// Applies a tri-state nullable string patch, keeping `current` when omitted or normalizing updates.
fn apply_nullable_patch(patch: Option<Option<String>>, current: Option<String>) -> Option<String> {
    match patch {
        Some(value) => normalize_optional_text(value.as_deref()),
        None => current,
    }
}

/// Applies a tri-state nullable `u32` patch, keeping `current` when omitted or clearing on `None`.
fn apply_nullable_u32_patch(patch: Option<Option<u32>>, current: Option<i32>) -> Option<i32> {
    match patch {
        Some(Some(value)) => i32::try_from(value).ok(),
        Some(None) => None,
        None => current,
    }
}
