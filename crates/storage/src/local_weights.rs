//! Async Diesel queries and soft-delete updates for the `local_weights` table.
//!
//! Persists externally linked `.gguf` files outside the Hugging Face cache with active-path
//! uniqueness, collision-free `active_label` disambiguation, and transactional soft deletes that
//! clear matching `settings.active_weight_id` references.

use std::collections::HashSet;
use std::path::Path;

use diesel::prelude::*;
use diesel::result::{DatabaseErrorKind, Error as DieselError};
use diesel_async::{AsyncConnection, RunQueryDsl};
use protocol::LinkedLocalWeight;
use uuid::Uuid;

use crate::{
    db::{SETTINGS_ROW_ID, now_millis},
    error::StorageError,
    models::{LocalWeightRow, NewLocalWeightRow},
    schema::{local_weights, settings},
    store::Storage,
};

/// Input metadata for persisting a verified linked local GGUF checkpoint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewLocalWeight {
    pub name: String,
    pub quantization: String,
    pub entry_path: String,
    pub files: Vec<String>,
    pub size_bytes: u64,
    pub mmproj_path: Option<String>,
    pub mmproj_size_bytes: Option<u64>,
}

impl Storage {
    /// Lists all active (non-deleted) linked local weights ordered by `created_at` ascending.
    ///
    /// # Errors
    /// Returns [`StorageError::Internal`] if querying SQLite or decoding `files_json` fails.
    pub async fn list_local_weights(&self) -> Result<Vec<LinkedLocalWeight>, StorageError> {
        let mut conn = self.conn.lock().await;
        let rows = local_weights::table
            .filter(local_weights::deleted_at.is_null())
            .select(LocalWeightRow::as_select())
            .order((local_weights::created_at.asc(), local_weights::id.asc()))
            .load(&mut *conn)
            .await
            .map_err(StorageError::db_err("failed to list local weights"))?;

        rows.into_iter().map(row_to_linked_local_weight).collect()
    }

    /// Persists a newly linked local GGUF checkpoint with a generated `local--<uuid>` ID and a
    /// collision-free immutable `active_label`.
    ///
    /// # Errors
    /// Returns [`StorageError::InvalidInput`] if required fields are blank, `files` is empty, or
    /// `size_bytes` exceeds SQLite signed integer bounds; [`StorageError::Conflict`] if an active
    /// row already links `entry_path`; or [`StorageError::Internal`] on SQLite failure.
    pub async fn create_local_weight(
        &self,
        input: NewLocalWeight,
    ) -> Result<LinkedLocalWeight, StorageError> {
        // Validate and normalize fields before opening the SQLite transaction.
        let name = input.name.trim().to_string();
        let quantization = input.quantization.trim().to_string();
        let entry_path = input.entry_path.trim().to_string();
        if name.is_empty() || quantization.is_empty() || entry_path.is_empty() {
            return Err(StorageError::InvalidInput(
                "local weight name, quantization, and entry_path must not be empty".to_string(),
            ));
        }
        if input.files.is_empty() || input.files.iter().any(|file| file.trim().is_empty()) {
            return Err(StorageError::InvalidInput(
                "local weight must include at least one non-empty file name".to_string(),
            ));
        }
        let size_bytes_i64 = i64::try_from(input.size_bytes).map_err(|_| {
            StorageError::InvalidInput("local weight size exceeds SQLite integer limit".to_string())
        })?;
        let mmproj_path = input
            .mmproj_path
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let mmproj_size_bytes_i64 = match (mmproj_path.is_some(), input.mmproj_size_bytes) {
            (true, Some(size)) => Some(i64::try_from(size).map_err(|_| {
                StorageError::InvalidInput(
                    "local Vision file size exceeds SQLite integer limit".to_string(),
                )
            })?),
            _ => None,
        };
        let files_json = serde_json::to_string(&input.files)
            .map_err(StorageError::db_err("failed to encode local weight files"))?;

        // Disambiguate active_label and insert atomically under the active-path unique index.
        let mut conn = self.conn.lock().await;
        conn.transaction(async |tx| {
            let existing_labels: Vec<String> = local_weights::table
                .filter(local_weights::deleted_at.is_null())
                .select(local_weights::active_label)
                .load(tx)
                .await
                .map_err(StorageError::db_err("failed to check local weight labels"))?;
            let used: HashSet<String> = existing_labels
                .into_iter()
                .map(|label| label.to_ascii_lowercase())
                .collect();

            let active_label = choose_unique_active_label(&name, &quantization, &entry_path, &used);
            let id = format!("local--{}", Uuid::new_v4());
            let now = now_millis();

            let new_row = NewLocalWeightRow {
                id: &id,
                name: &name,
                quantization: &quantization,
                entry_path: &entry_path,
                files_json: &files_json,
                size_bytes: size_bytes_i64,
                active_label: &active_label,
                created_at: now,
                updated_at: now,
                mmproj_path: mmproj_path.as_deref(),
                mmproj_size_bytes: mmproj_size_bytes_i64,
            };
            diesel::insert_into(local_weights::table)
                .values(&new_row)
                .execute(tx)
                .await
                .map_err(map_local_weight_write_error)?;

            Ok(LinkedLocalWeight {
                id,
                name,
                quantization,
                entry_path,
                files: input.files,
                size_bytes: input.size_bytes,
                active_label,
                created_at: now,
                mmproj_path,
                mmproj_size_bytes: mmproj_size_bytes_i64.and_then(|size| u64::try_from(size).ok()),
            })
        })
        .await
    }

    /// Soft-deletes active linked local weight `id` by stamping `deleted_at` and `updated_at`, and
    /// clears `settings.active_weight_id` inside the same transaction when it references `id`.
    ///
    /// # Errors
    /// Returns [`StorageError::NotFound`] if `id` does not exist or is already soft-deleted, or
    /// [`StorageError::Internal`] on SQLite failure.
    pub async fn delete_local_weight(&self, id: &str) -> Result<(), StorageError> {
        let mut conn = self.conn.lock().await;
        conn.transaction(async |tx| {
            // Stamp deleted_at on the active row; missing or deleted IDs return 404 NotFound.
            let now = now_millis();
            let affected = diesel::update(
                local_weights::table
                    .filter(local_weights::id.eq(id))
                    .filter(local_weights::deleted_at.is_null()),
            )
            .set((
                local_weights::deleted_at.eq(Some(now)),
                local_weights::updated_at.eq(now),
            ))
            .execute(tx)
            .await
            .map_err(StorageError::db_err("failed to delete local weight"))?;

            if affected == 0 {
                return Err(StorageError::local_weight_not_found(id));
            }

            // Explicitly clear matching active_weight_id in the same soft-delete transaction.
            diesel::update(
                settings::table
                    .filter(settings::id.eq(SETTINGS_ROW_ID))
                    .filter(settings::active_weight_id.eq(id)),
            )
            .set((
                settings::active_weight_id.eq(None::<String>),
                settings::updated_at.eq(now),
            ))
            .execute(tx)
            .await
            .map_err(StorageError::db_err(
                "failed to clear deleted local weight from settings",
            ))?;

            Ok(())
        })
        .await
    }
}

/// Converts a database [`LocalWeightRow`] into a shared [`LinkedLocalWeight`] DTO.
///
/// # Errors
/// Returns [`StorageError::Internal`] if `files_json` cannot be decoded or `size_bytes` is negative.
fn row_to_linked_local_weight(row: LocalWeightRow) -> Result<LinkedLocalWeight, StorageError> {
    let files: Vec<String> = serde_json::from_str(&row.files_json)
        .map_err(StorageError::db_err("failed to decode local weight files"))?;
    let size_bytes = u64::try_from(row.size_bytes).map_err(|_| {
        StorageError::Internal(format!("local weight `{}` has negative size_bytes", row.id))
    })?;
    let mmproj_size_bytes = match row.mmproj_size_bytes {
        Some(raw) => Some(u64::try_from(raw).map_err(|_| {
            StorageError::Internal(format!(
                "local weight `{}` has negative mmproj_size_bytes",
                row.id
            ))
        })?),
        None => None,
    };
    Ok(LinkedLocalWeight {
        id: row.id,
        name: row.name,
        quantization: row.quantization,
        entry_path: row.entry_path,
        files,
        size_bytes,
        active_label: row.active_label,
        created_at: row.created_at,
        mmproj_path: row.mmproj_path,
        mmproj_size_bytes,
    })
}

/// Picks a collision-free immutable `active_label` for a newly linked local weight, disambiguating
/// with the immediate parent folder name (and numeric suffix when needed) if another active linked
/// entry already shares the base label.
fn choose_unique_active_label(
    name: &str,
    quantization: &str,
    entry_path: &str,
    used_lower: &HashSet<String>,
) -> String {
    let base = format!("{name} · {quantization} · Local");
    if !used_lower.contains(&base.to_ascii_lowercase()) {
        return base;
    }

    let parent_folder = Path::new(entry_path)
        .parent()
        .and_then(Path::file_name)
        .and_then(|segment| segment.to_str())
        .map(str::trim)
        .filter(|segment| !segment.is_empty());

    if let Some(folder) = parent_folder {
        let with_folder = format!("{base} ({folder})");
        if !used_lower.contains(&with_folder.to_ascii_lowercase()) {
            return with_folder;
        }
        for suffix in 2u32.. {
            let candidate = format!("{base} ({folder} {suffix})");
            if !used_lower.contains(&candidate.to_ascii_lowercase()) {
                return candidate;
            }
        }
    }

    for suffix in 2u32.. {
        let candidate = format!("{base} ({suffix})");
        if !used_lower.contains(&candidate.to_ascii_lowercase()) {
            return candidate;
        }
    }
    base
}

/// Maps SQLite active-path unique constraint violations into [`StorageError::Conflict`] and all
/// other Diesel errors into [`StorageError::Internal`].
fn map_local_weight_write_error(err: DieselError) -> StorageError {
    match err {
        DieselError::DatabaseError(DatabaseErrorKind::UniqueViolation, _) => {
            StorageError::Conflict("This local GGUF file is already linked.".to_string())
        }
        other => StorageError::db_err("failed to save linked local weight")(other),
    }
}
