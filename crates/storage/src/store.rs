//! Public async [`Storage`] facade wrapping a `diesel-async` SQLite connection.

use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;

use protocol::{
    Conversation, ConversationSummary, Role, Settings, SettingsPatch, StoredMessage,
};
use tokio::sync::Mutex;

use crate::{
    conversations,
    db::{self, AsyncSqliteConn},
    error::StorageError,
    settings,
};

/// Embedded async SQLite store managing persisted backend settings and conversation history via
/// `diesel-async`.
pub struct Storage {
    conn: Mutex<AsyncSqliteConn>,
    storage_path: String,
}

impl Storage {
    /// Resolves the default SQLite database file path using `LCHAT_DATA_DIR` or the platform local
    /// app data directory (`lchat/lchat.db`).
    pub fn default_path() -> PathBuf {
        let base = std::env::var_os("LCHAT_DATA_DIR")
            .filter(|val| !val.is_empty())
            .map(PathBuf::from)
            .or_else(|| dirs::data_local_dir().map(|dir| dir.join("lchat")))
            .unwrap_or_else(|| PathBuf::from(".lchat"));
        base.join("lchat.db")
    }

    /// Opens or creates the SQLite database at [`Storage::default_path`].
    ///
    /// # Errors
    /// Returns [`StorageError::Internal`] if creating parent directories, opening SQLite, or
    /// initializing the schema fails.
    pub async fn open_default() -> Result<Self, StorageError> {
        Self::open(Self::default_path()).await
    }

    /// Opens or creates `lchat.db` inside `dir`.
    ///
    /// # Errors
    /// Returns [`StorageError::Internal`] if creating `dir`, opening SQLite, or initializing the
    /// schema fails.
    pub async fn open_in_dir(dir: &Path) -> Result<Self, StorageError> {
        Self::open(dir.join("lchat.db")).await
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
        let conn = db::open_and_initialize(db_url).await?;
        Ok(Self {
            conn: Mutex::new(conn),
            storage_path: path.display().to_string(),
        })
    }

    /// Opens an isolated in-memory SQLite database for tests.
    ///
    /// # Errors
    /// Returns [`StorageError::Internal`] if opening SQLite or initializing the schema fails.
    pub async fn in_memory() -> Result<Self, StorageError> {
        let conn = db::open_and_initialize(":memory:".to_string()).await?;
        Ok(Self {
            conn: Mutex::new(conn),
            storage_path: ":memory:".to_string(),
        })
    }

    /// Reads the current persisted [`Settings`] along with database path and history counts.
    ///
    /// # Errors
    /// Returns [`StorageError::Internal`] on SQLite query failure.
    pub async fn get_settings(&self) -> Result<Settings, StorageError> {
        let mut conn = self.conn.lock().await;
        settings::get_settings(&mut conn, &self.storage_path).await
    }

    /// Validates and applies a partial [`SettingsPatch`], returning the updated [`Settings`].
    ///
    /// # Errors
    /// Returns [`StorageError::InvalidInput`] for out-of-range parameters or unknown conversation
    /// IDs, or [`StorageError::Internal`] on SQLite failure.
    pub async fn patch_settings(&self, patch: SettingsPatch) -> Result<Settings, StorageError> {
        let mut conn = self.conn.lock().await;
        settings::patch_settings(&mut conn, &self.storage_path, patch).await
    }

    /// Saves `weight_id` as the active weights identifier in persisted settings.
    ///
    /// # Errors
    /// Returns [`StorageError::Internal`] on SQLite failure.
    pub async fn set_active_weight_id(&self, weight_id: Option<String>) -> Result<(), StorageError> {
        let mut conn = self.conn.lock().await;
        settings::set_active_weight_id(&mut conn, weight_id).await
    }

    /// Clears `active_weight_id` if it currently matches `weight_id`.
    ///
    /// # Errors
    /// Returns [`StorageError::Internal`] on SQLite failure.
    pub async fn clear_active_weight_if_matches(&self, weight_id: &str) -> Result<(), StorageError> {
        let mut conn = self.conn.lock().await;
        settings::clear_active_weight_if_matches(&mut conn, weight_id).await
    }

    /// Lists all conversations ordered by most recently updated first.
    ///
    /// # Errors
    /// Returns [`StorageError::Internal`] on SQLite failure.
    pub async fn list_conversations(&self) -> Result<Vec<ConversationSummary>, StorageError> {
        let mut conn = self.conn.lock().await;
        conversations::list_conversations(&mut conn).await
    }

    /// Creates a new conversation with an optional title (defaulting to `"New chat"`).
    ///
    /// # Errors
    /// Returns [`StorageError::Internal`] on SQLite failure.
    pub async fn create_conversation(
        &self,
        title: Option<&str>,
        weight_id: Option<&str>,
    ) -> Result<Conversation, StorageError> {
        let mut conn = self.conn.lock().await;
        conversations::create_conversation(&mut conn, title, weight_id).await
    }

    /// Loads one conversation and all of its messages in insertion order.
    ///
    /// # Errors
    /// Returns [`StorageError::NotFound`] if `id` does not exist, or [`StorageError::Internal`] on
    /// SQLite failure.
    pub async fn get_conversation(&self, id: &str) -> Result<Conversation, StorageError> {
        let mut conn = self.conn.lock().await;
        conversations::get_conversation(&mut conn, id).await
    }

    /// Renames an existing conversation to `title` after trimming outer whitespace.
    ///
    /// # Errors
    /// Returns [`StorageError::InvalidInput`] if `title` is blank, [`StorageError::NotFound`] if
    /// `id` does not exist, or [`StorageError::Internal`] on SQLite failure.
    pub async fn rename_conversation(
        &self,
        id: &str,
        title: &str,
    ) -> Result<Conversation, StorageError> {
        let mut conn = self.conn.lock().await;
        conversations::rename_conversation(&mut conn, id, title).await
    }

    /// Soft-deletes a conversation and its messages by stamping `deleted_at`.
    ///
    /// # Errors
    /// Returns [`StorageError::NotFound`] if `id` does not exist or is already deleted, or
    /// [`StorageError::Internal`] on SQLite failure.
    pub async fn delete_conversation(&self, id: &str) -> Result<(), StorageError> {
        let mut conn = self.conn.lock().await;
        conversations::delete_conversation(&mut conn, id).await
    }

    /// Appends one message to conversation `conversation_id`, auto-titling default `"New chat"`
    /// conversations from the first user prompt, and updates `updated_at`.
    ///
    /// # Errors
    /// Returns [`StorageError::InvalidInput`] if `content` is empty, [`StorageError::NotFound`] if
    /// the conversation does not exist, or [`StorageError::Internal`] on SQLite failure.
    pub async fn append_message(
        &self,
        conversation_id: &str,
        role: Role,
        content: &str,
        weights_name: Option<&str>,
        weight_id: Option<&str>,
    ) -> Result<StoredMessage, StorageError> {
        let mut conn = self.conn.lock().await;
        conversations::append_message(
            &mut conn,
            conversation_id,
            role,
            content,
            weights_name,
            weight_id,
        )
        .await
    }

    /// Spawns [`Storage::append_message`] onto the async runtime so callers can either await
    /// completion or detach on stream drop without cancelling the in-flight SQLite write.
    pub fn spawn_append_message(
        self: &Arc<Self>,
        conversation_id: String,
        role: Role,
        content: String,
        weights_name: Option<String>,
        weight_id: Option<String>,
    ) -> Pin<Box<dyn Future<Output = Result<StoredMessage, StorageError>> + Send + 'static>> {
        let storage = Arc::clone(self);
        let handle = tokio::spawn(async move {
            storage
                .append_message(
                    &conversation_id,
                    role,
                    &content,
                    weights_name.as_deref(),
                    weight_id.as_deref(),
                )
                .await
        });
        Box::pin(async move {
            handle.await.map_err(|err| {
                StorageError::Internal(format!("detached message save task failed: {err}"))
            })?
        })
    }
}
