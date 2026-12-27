//! Public async [`Storage`] handle wrapping a `diesel-async` SQLite connection.

use std::path::{Path, PathBuf};

use tokio::sync::Mutex;

use crate::{
    db::{self, AsyncSqliteConn},
    error::StorageError,
};

/// Embedded async SQLite store managing persisted backend settings and conversation history via
/// `diesel-async`.
pub struct Storage {
    pub(crate) conn: Mutex<AsyncSqliteConn>,
    pub(crate) storage_path: String,
}

impl Storage {
    /// Resolves the default SQLite database file path using `LOCALCHAT_DATA_DIR` or the platform
    /// local app data directory (`localchat/localchat.db`).
    pub fn default_path() -> PathBuf {
        let base = std::env::var_os("LOCALCHAT_DATA_DIR")
            .filter(|val| !val.is_empty())
            .map(PathBuf::from)
            .or_else(|| dirs::data_local_dir().map(|dir| dir.join("localchat")))
            .unwrap_or_else(|| PathBuf::from(".localchat"));
        base.join("localchat.db")
    }

    /// Opens or creates the SQLite database at [`Storage::default_path`].
    ///
    /// # Errors
    /// Returns [`StorageError::Internal`] if creating parent directories, opening SQLite, or
    /// initializing the schema fails.
    pub async fn open_default() -> Result<Self, StorageError> {
        Self::open(Self::default_path()).await
    }

    /// Opens or creates `localchat.db` inside `dir`.
    ///
    /// # Errors
    /// Returns [`StorageError::Internal`] if creating `dir`, opening SQLite, or initializing the
    /// schema fails.
    pub async fn open_in_dir(dir: &Path) -> Result<Self, StorageError> {
        Self::open(dir.join("localchat.db")).await
    }

    /// Opens or creates a SQLite database at `path` and applies embedded Diesel migrations.
    ///
    /// # Errors
    /// Returns [`StorageError::Internal`] if creating parent directories, opening SQLite, or
    /// initializing the schema fails.
    pub async fn open(path: impl AsRef<Path>) -> Result<Self, StorageError> {
        // Ensure parent folders exist before opening or creating the SQLite file.
        let path = path.as_ref();
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent).map_err(|err| {
                StorageError::Internal(format!(
                    "failed to create storage directory `{}`: {err}",
                    parent.display()
                ))
            })?;
        }

        // Open SQLite through diesel-async and run pragmas plus embedded schema migrations.
        let db_url = path
            .to_str()
            .ok_or_else(|| {
                StorageError::Internal(format!(
                    "storage path `{}` is not valid UTF-8",
                    path.display()
                ))
            })?
            .to_string();
        Self::open_db(db_url).await
    }

    /// Opens an isolated ephemeral in-memory SQLite database.
    ///
    /// # Errors
    /// Returns [`StorageError::Internal`] if opening SQLite or initializing the schema fails.
    pub async fn in_memory() -> Result<Self, StorageError> {
        Self::open_db(":memory:".to_string()).await
    }

    /// Initializes the async SQLite connection for `db_url` and wraps it in [`Storage`].
    async fn open_db(db_url: String) -> Result<Self, StorageError> {
        let conn = db::open_and_initialize(db_url.clone()).await?;
        Ok(Self {
            conn: Mutex::new(conn),
            storage_path: db_url,
        })
    }
}
