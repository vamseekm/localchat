//! Async Diesel queries and updates for the singleton `settings` table.

use diesel::prelude::*;
use diesel_async::{AsyncConnection, RunQueryDsl};
use garde::Validate;
use protocol::{Settings, SettingsPatch};

use crate::{
    db::{AsyncSqliteConn, SETTINGS_ROW_ID, now_millis},
    error::StorageError,
    models::SettingsRow,
    schema::{conversations, messages, settings},
};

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
        .map_err(|err| StorageError::Internal(format!("failed to read settings: {err}")))
}

/// Reads the singleton `settings` row along with current conversation and message counts.
///
/// # Errors
/// Returns [`StorageError::Internal`] if querying `settings` or history counts fails.
pub(crate) async fn get_settings(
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
        .map_err(|err| StorageError::Internal(format!("failed to count conversations: {err}")))?;
    let message_count: i64 = messages::table
        .filter(messages::deleted_at.is_null())
        .count()
        .get_result(conn)
        .await
        .map_err(|err| StorageError::Internal(format!("failed to count messages: {err}")))?;

    Ok(Settings {
        active_weight_id: row.active_weight_id,
        auto_load_last_weights: row.auto_load_last_weights,
        active_conversation_id: row.active_conversation_id,
        system_prompt: row.system_prompt,
        temperature: row.temperature,
        top_p: row.top_p,
        enable_thinking: row.enable_thinking,
        storage_path: storage_path.to_string(),
        conversation_count: u64::try_from(conversation_count).unwrap_or(0),
        message_count: u64::try_from(message_count).unwrap_or(0),
    })
}

/// Validates and applies a partial [`SettingsPatch`] atomically, returning the updated [`Settings`].
///
/// # Errors
/// Returns [`StorageError::InvalidInput`] if `temperature` is outside `0.0..=2.0`, `top_p` is
/// outside `(0.0, 1.0]`, or `active_conversation_id` references a non-existent conversation, or
/// [`StorageError::Internal`] if updating SQLite fails.
pub(crate) async fn patch_settings(
    conn: &mut AsyncSqliteConn,
    storage_path: &str,
    patch: SettingsPatch,
) -> Result<Settings, StorageError> {
    // Enforce declarative garde rules before opening a SQLite transaction.
    patch
        .validate()
        .map_err(|report| StorageError::InvalidInput(report.to_string()))?;

    // Read, validate foreign-key existence, write, and snapshot inside one atomic transaction.
    conn.transaction(async |tx| {
        let current = load_settings_row(tx).await?;

        let active_weight_id = match patch.active_weight_id {
            Some(value) => normalize_optional_text(value),
            None => current.active_weight_id,
        };
        let auto_load_last_weights = patch
            .auto_load_last_weights
            .unwrap_or(current.auto_load_last_weights);
        let active_conversation_id = match patch.active_conversation_id {
            Some(value) => normalize_optional_text(value),
            None => current.active_conversation_id,
        };
        let system_prompt = match patch.system_prompt {
            Some(value) => normalize_optional_text(value),
            None => current.system_prompt,
        };
        let temperature = patch.temperature.unwrap_or(current.temperature);
        let top_p = patch.top_p.unwrap_or(current.top_p);
        let enable_thinking = patch.enable_thinking.unwrap_or(current.enable_thinking);

        // Reject unknown or soft-deleted conversation IDs cleanly as 400 InvalidInput.
        if let Some(conv_id) = active_conversation_id.as_deref() {
            let exists: bool = diesel::select(diesel::dsl::exists(
                conversations::table
                    .filter(conversations::id.eq(conv_id))
                    .filter(conversations::deleted_at.is_null()),
            ))
            .get_result(tx)
            .await
            .map_err(|err| {
                StorageError::Internal(format!("failed to verify active conversation: {err}"))
            })?;
            if !exists {
                return Err(StorageError::InvalidInput(format!(
                    "conversation `{conv_id}` does not exist"
                )));
            }
        }

        // Persist the merged singleton settings row and return one fresh snapshot with counts.
        let updated = SettingsRow {
            id: SETTINGS_ROW_ID,
            active_weight_id,
            auto_load_last_weights,
            active_conversation_id,
            system_prompt,
            temperature,
            top_p,
            updated_at: now_millis(),
            enable_thinking,
        };
        diesel::update(settings::table.find(SETTINGS_ROW_ID))
            .set(&updated)
            .execute(tx)
            .await
            .map_err(|err| StorageError::Internal(format!("failed to update settings: {err}")))?;

        get_settings(tx, storage_path).await
    })
    .await
}

/// Persists `weight_id` as the active weights identifier in the singleton `settings` row.
///
/// # Errors
/// Returns [`StorageError::Internal`] if the SQLite update fails.
pub(crate) async fn set_active_weight_id(
    conn: &mut AsyncSqliteConn,
    weight_id: Option<String>,
) -> Result<(), StorageError> {
    let normalized = normalize_optional_text(weight_id);
    diesel::update(settings::table.find(SETTINGS_ROW_ID))
        .set((
            settings::active_weight_id.eq(normalized),
            settings::updated_at.eq(now_millis()),
        ))
        .execute(conn)
        .await
        .map_err(|err| StorageError::Internal(format!("failed to update active weight: {err}")))?;
    Ok(())
}

/// Clears `active_weight_id` in the singleton `settings` row when it matches `weight_id`.
///
/// # Errors
/// Returns [`StorageError::Internal`] if the SQLite update fails.
pub(crate) async fn clear_active_weight_if_matches(
    conn: &mut AsyncSqliteConn,
    weight_id: &str,
) -> Result<(), StorageError> {
    diesel::update(
        settings::table
            .filter(settings::id.eq(SETTINGS_ROW_ID))
            .filter(settings::active_weight_id.eq(weight_id)),
    )
    .set((
        settings::active_weight_id.eq(None::<String>),
        settings::updated_at.eq(now_millis()),
    ))
    .execute(conn)
    .await
    .map_err(|err| StorageError::Internal(format!("failed to clear active weight: {err}")))?;
    Ok(())
}

/// Trims an optional string and converts empty/whitespace-only strings into `None`.
fn normalize_optional_text(value: Option<String>) -> Option<String> {
    value.and_then(|text| {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_string())
        }
    })
}
