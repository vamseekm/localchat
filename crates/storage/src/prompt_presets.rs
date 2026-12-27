//! Async Diesel queries and updates for the `prompt_presets` table.
//!
//! All deletions are soft deletes stamped with `deleted_at` that preserve active conversation
//! prompts inside the same transaction.

use diesel::prelude::*;
use diesel::result::{DatabaseErrorKind, Error as DieselError};
use diesel_async::{AsyncConnection, RunQueryDsl};
use garde::Validate;
use protocol::{CreatePromptPresetRequest, PromptPreset, UpdatePromptPresetRequest};
use uuid::Uuid;

use crate::{
    db::{AsyncSqliteConn, now_millis},
    error::StorageError,
    models::{NewPromptPresetRow, PromptPresetRow},
    schema::{conversations, prompt_presets},
    store::Storage,
};

impl Storage {
    /// Lists all active (non-deleted) prompt presets ordered case-insensitively by `name` and then
    /// by `created_at` ascending.
    ///
    /// # Errors
    /// Returns [`StorageError::Internal`] if querying SQLite fails.
    pub async fn list_prompt_presets(&self) -> Result<Vec<PromptPreset>, StorageError> {
        let mut conn = self.conn.lock().await;
        let rows = prompt_presets::table
            .filter(prompt_presets::deleted_at.is_null())
            .select(PromptPresetRow::as_select())
            .order((
                diesel::dsl::sql::<diesel::sql_types::Text>("name COLLATE NOCASE").asc(),
                prompt_presets::created_at.asc(),
            ))
            .load(&mut *conn)
            .await
            .map_err(StorageError::db_err("failed to list prompt presets"))?;

        Ok(rows.into_iter().map(Into::into).collect())
    }

    /// Validates and inserts a new active prompt preset, trimming `name` and `prompt`.
    ///
    /// # Errors
    /// Returns [`StorageError::InvalidInput`] if `garde` validation rejects `req`,
    /// [`StorageError::Conflict`] if an active preset with the same case-insensitive name already
    /// exists, or [`StorageError::Internal`] on SQLite failure.
    pub async fn create_prompt_preset(
        &self,
        req: CreatePromptPresetRequest,
    ) -> Result<PromptPreset, StorageError> {
        // Enforce declarative garde rules before normalizing and inserting into SQLite.
        req.validate()
            .map_err(|report| StorageError::InvalidInput(report.to_string()))?;
        let name = req.name.trim().to_string();
        let prompt = req.prompt.trim().to_string();
        let id = Uuid::new_v4().to_string();
        let now = now_millis();

        // Insert the new preset row, mapping active-name uniqueness collisions to 409 Conflict.
        let new_row = NewPromptPresetRow {
            id: &id,
            name: &name,
            prompt: &prompt,
            created_at: now,
            updated_at: now,
        };
        let mut conn = self.conn.lock().await;
        diesel::insert_into(prompt_presets::table)
            .values(&new_row)
            .execute(&mut *conn)
            .await
            .map_err(map_preset_write_error(
                &name,
                "failed to create prompt preset",
            ))?;

        Ok(PromptPreset {
            id,
            name,
            prompt,
            created_at: now,
            updated_at: now,
        })
    }

    /// Validates and applies a partial update to active prompt preset `id`.
    ///
    /// # Errors
    /// Returns [`StorageError::InvalidInput`] if `req` fails validation or omits both `name` and
    /// `prompt`, [`StorageError::NotFound`] if `id` does not exist or is soft-deleted,
    /// [`StorageError::Conflict`] if the new name collides case-insensitively with another active
    /// preset, or [`StorageError::Internal`] on SQLite failure.
    pub async fn update_prompt_preset(
        &self,
        id: &str,
        req: UpdatePromptPresetRequest,
    ) -> Result<PromptPreset, StorageError> {
        // Enforce declarative garde rules and reject empty patches before opening a transaction.
        req.validate()
            .map_err(|report| StorageError::InvalidInput(report.to_string()))?;
        if req.name.is_none() && req.prompt.is_none() {
            return Err(StorageError::InvalidInput(
                "prompt preset update must include name or prompt".to_string(),
            ));
        }

        // Load, merge, and persist the active preset atomically.
        let mut conn = self.conn.lock().await;
        conn.transaction(async |tx| {
            let current = prompt_presets::table
                .filter(prompt_presets::id.eq(id))
                .filter(prompt_presets::deleted_at.is_null())
                .select(PromptPresetRow::as_select())
                .first(tx)
                .await
                .optional()
                .map_err(StorageError::db_err("failed to load prompt preset"))?
                .ok_or_else(|| StorageError::preset_not_found(id))?;

            let next_name = req
                .name
                .map(|name| name.trim().to_string())
                .unwrap_or(current.name);
            let next_prompt = req
                .prompt
                .map(|prompt| prompt.trim().to_string())
                .unwrap_or(current.prompt);
            let now = now_millis();

            diesel::update(
                prompt_presets::table
                    .filter(prompt_presets::id.eq(id))
                    .filter(prompt_presets::deleted_at.is_null()),
            )
            .set((
                prompt_presets::name.eq(&next_name),
                prompt_presets::prompt.eq(&next_prompt),
                prompt_presets::updated_at.eq(now),
            ))
            .execute(tx)
            .await
            .map_err(map_preset_write_error(
                &next_name,
                "failed to update prompt preset",
            ))?;

            Ok(PromptPreset {
                id: current.id,
                name: next_name,
                prompt: next_prompt,
                created_at: current.created_at,
                updated_at: now,
            })
        })
        .await
    }

    /// Soft-deletes active prompt preset `id`, preserving its text as a custom `system_prompt` on
    /// active referencing conversations without changing their `updated_at`, and clearing
    /// `prompt_preset_id` on all referencing conversations.
    ///
    /// # Errors
    /// Returns [`StorageError::NotFound`] if `id` does not exist or is already soft-deleted, or
    /// [`StorageError::Internal`] on SQLite failure.
    pub async fn delete_prompt_preset(&self, id: &str) -> Result<(), StorageError> {
        // Soft-delete the preset and preserve referencing chat prompts inside one transaction.
        let mut conn = self.conn.lock().await;
        conn.transaction(async |tx| {
            // Load the active preset text first so missing or deleted IDs return 404 NotFound.
            let preset_prompt: String = prompt_presets::table
                .filter(prompt_presets::id.eq(id))
                .filter(prompt_presets::deleted_at.is_null())
                .select(prompt_presets::prompt)
                .first(tx)
                .await
                .optional()
                .map_err(StorageError::db_err("failed to load prompt preset"))?
                .ok_or_else(|| StorageError::preset_not_found(id))?;

            // Stamp deleted_at and updated_at on the preset row.
            let now = now_millis();
            diesel::update(
                prompt_presets::table
                    .filter(prompt_presets::id.eq(id))
                    .filter(prompt_presets::deleted_at.is_null()),
            )
            .set((
                prompt_presets::deleted_at.eq(Some(now)),
                prompt_presets::updated_at.eq(now),
            ))
            .execute(tx)
            .await
            .map_err(StorageError::db_err("failed to delete prompt preset"))?;

            // Copy the deleted preset's prompt into active chats without bumping updated_at so
            // sidebar date buckets remain unchanged.
            diesel::update(
                conversations::table
                    .filter(conversations::prompt_preset_id.eq(id))
                    .filter(conversations::deleted_at.is_null()),
            )
            .set((
                conversations::system_prompt.eq(Some(&preset_prompt)),
                conversations::prompt_preset_id.eq(None::<String>),
            ))
            .execute(tx)
            .await
            .map_err(StorageError::db_err(
                "failed to preserve deleted prompt preset on active conversations",
            ))?;

            // Clear dangling preset links from already soft-deleted conversations.
            diesel::update(
                conversations::table
                    .filter(conversations::prompt_preset_id.eq(id))
                    .filter(conversations::deleted_at.is_not_null()),
            )
            .set(conversations::prompt_preset_id.eq(None::<String>))
            .execute(tx)
            .await
            .map_err(StorageError::db_err(
                "failed to clear deleted prompt preset from deleted conversations",
            ))?;

            Ok(())
        })
        .await
    }
}

/// Verifies that `preset_id` refers to an active (non-deleted) row in `prompt_presets`.
///
/// # Errors
/// Returns [`StorageError::InvalidInput`] if `preset_id` does not exist or is soft-deleted, or
/// [`StorageError::Internal`] on SQLite query failure.
pub(crate) async fn ensure_active_preset_exists(
    conn: &mut AsyncSqliteConn,
    preset_id: &str,
) -> Result<(), StorageError> {
    let exists: bool = diesel::select(diesel::dsl::exists(
        prompt_presets::table
            .filter(prompt_presets::id.eq(preset_id))
            .filter(prompt_presets::deleted_at.is_null()),
    ))
    .get_result(conn)
    .await
    .map_err(StorageError::db_err("failed to verify prompt preset"))?;

    if !exists {
        return Err(StorageError::InvalidInput(format!(
            "prompt preset `{preset_id}` does not exist"
        )));
    }
    Ok(())
}

/// Maps SQLite active-name unique constraint violations into [`StorageError::Conflict`] and all
/// other Diesel errors into [`StorageError::Internal`].
fn map_preset_write_error<'a>(
    name: &'a str,
    context: &'static str,
) -> impl FnOnce(DieselError) -> StorageError + 'a {
    move |err| match err {
        DieselError::DatabaseError(DatabaseErrorKind::UniqueViolation, _) => {
            StorageError::Conflict(format!("prompt preset `{name}` already exists"))
        }
        other => StorageError::db_err(context)(other),
    }
}

impl From<PromptPresetRow> for PromptPreset {
    /// Converts a database [`PromptPresetRow`] into a wire [`PromptPreset`].
    fn from(row: PromptPresetRow) -> Self {
        Self {
            id: row.id,
            name: row.name,
            prompt: row.prompt,
            created_at: row.created_at,
            updated_at: row.updated_at,
        }
    }
}
