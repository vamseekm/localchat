//! Async SQLite connection bootstrap, embedded Diesel migrations, and monotonic timestamps.

use std::sync::atomic::{AtomicI64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use diesel::Connection;
use diesel::connection::SimpleConnection;
use diesel::sqlite::SqliteConnection;
use diesel_async::RunQueryDsl;
use diesel_async::sync_connection_wrapper::SyncConnectionWrapper;
use diesel_migrations::{EmbeddedMigrations, MigrationHarness, embed_migrations};
use protocol::{
    DEFAULT_CONTEXT_LENGTH, DEFAULT_ENABLE_PYTHON, DEFAULT_ENABLE_THINKING,
    DEFAULT_ENABLE_WEB_SEARCH, DEFAULT_MAX_OUTPUT_TOKENS, DEFAULT_OPENAI_API_ENABLED,
    DEFAULT_OPENAI_API_REQUIRE_KEY, DEFAULT_TEMPERATURE, DEFAULT_TOP_P, KvCacheQuant,
};

use crate::{error::StorageError, models::SettingsRow, schema::settings, search};

pub(crate) type AsyncSqliteConn = SyncConnectionWrapper<SqliteConnection>;

pub(crate) const SETTINGS_ROW_ID: i32 = 1;

const MIGRATIONS: EmbeddedMigrations = embed_migrations!("migrations");

/// Returns a strictly monotonic wall-clock timestamp in Unix epoch milliseconds so sub-millisecond
/// consecutive updates still produce deterministic `updated_at` ordering.
pub(crate) fn now_millis() -> i64 {
    static LAST_MS: AtomicI64 = AtomicI64::new(0);
    let wall = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or(0);
    let mut prev = LAST_MS.load(Ordering::Relaxed);
    loop {
        let next = wall.max(prev.saturating_add(1));
        match LAST_MS.compare_exchange_weak(prev, next, Ordering::SeqCst, Ordering::Relaxed) {
            Ok(_) => return next,
            Err(actual) => prev = actual,
        }
    }
}

/// Trims an optional string and converts empty or whitespace-only strings into `None`.
pub(crate) fn normalize_optional_text(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_string)
}

/// Opens SQLite off the async executor thread, configures pragmas, runs embedded Diesel
/// migrations, wraps the connection in [`SyncConnectionWrapper`], and seeds default settings.
///
/// # Errors
/// Returns [`StorageError::Internal`] if opening SQLite, configuring pragmas, running migrations,
/// or seeding the default settings row fails.
pub(crate) async fn open_and_initialize(db_url: String) -> Result<AsyncSqliteConn, StorageError> {
    // Open SQLite, configure WAL/FK pragmas, and apply compiled-in migrations off the async worker.
    let sync_conn =
        tokio::task::spawn_blocking(move || -> Result<SqliteConnection, StorageError> {
            let mut conn = SqliteConnection::establish(&db_url)
                .map_err(StorageError::db_err("failed to open database"))?;

            conn.batch_execute(
                "PRAGMA journal_mode = WAL;
             PRAGMA foreign_keys = ON;
             PRAGMA busy_timeout = 5000;",
            )
            .map_err(StorageError::db_err("failed to configure sqlite pragmas"))?;

            conn.run_pending_migrations(MIGRATIONS)
                .map_err(StorageError::db_err("failed to run database migrations"))?;

            search::sanitize_legacy_search_docs(&mut conn)?;

            Ok(conn)
        })
        .await
        .map_err(StorageError::db_err("database bootstrap task failed"))??;

    // Wrap the migrated connection for diesel-async queries and seed the singleton settings row.
    let mut conn = SyncConnectionWrapper::new(sync_conn);
    let defaults = SettingsRow {
        id: SETTINGS_ROW_ID,
        active_weight_id: None,
        auto_load_last_weights: true,
        active_conversation_id: None,
        system_prompt: None,
        temperature: DEFAULT_TEMPERATURE,
        top_p: DEFAULT_TOP_P,
        updated_at: now_millis(),
        enable_thinking: DEFAULT_ENABLE_THINKING,
        applied_selection_ticket: 0,
        issued_selection_ticket: 0,
        enable_web_search: DEFAULT_ENABLE_WEB_SEARCH,
        enable_python: DEFAULT_ENABLE_PYTHON,
        idle_unload_minutes: None,
        context_length: DEFAULT_CONTEXT_LENGTH as i32,
        max_output_tokens: DEFAULT_MAX_OUTPUT_TOKENS.map(|v| v as i32),
        kv_cache_quant: KvCacheQuant::default().as_str().to_string(),
        openai_api_enabled: DEFAULT_OPENAI_API_ENABLED,
        openai_api_require_key: DEFAULT_OPENAI_API_REQUIRE_KEY,
        openai_api_key: None,
    };
    diesel::insert_into(settings::table)
        .values(&defaults)
        .on_conflict_do_nothing()
        .execute(&mut conn)
        .await
        .map_err(StorageError::db_err("failed to seed default settings"))?;

    Ok(conn)
}
