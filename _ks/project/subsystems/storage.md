# Storage Subsystem (`crates/storage`)

Source paths: `crates/storage/src/`, `crates/storage/migrations/`.
Mirror tests: `tests/storage/tests/storage.rs`.

## Ownership and Exports
- Pure async SQLite persistence crate using `diesel`, `diesel-async`, `diesel_migrations`, and bundled `libsqlite3-sys` (zero HTTP server or UI coupling).
- `src/lib.rs` (facade) exports only `Storage` and `StorageError`.
- Internal modules: `error.rs`, `schema.rs`, `models.rs`, `db.rs`, `settings.rs`, `conversations.rs`, `store.rs`.

## Database Setup and Defaults
- Database file path: `localchat.db` under `LOCALCHAT_DATA_DIR` / `--data-dir`, or the platform local app data directory (`dirs::data_local_dir()/localchat/localchat.db`).
- Isolated test constructor: `Storage::in_memory()`.
- SQLite connection pragmas: `WAL` journal mode, `foreign_keys = ON`, `busy_timeout = 5000`.
- Compiled-in Diesel migrations (`embed_migrations!("migrations")`) run automatically on startup:
  - `2026-11-28-000001_initial_schema`
  - `2026-11-28-000002_soft_deletes`
  - `2026-11-28-000003_enable_thinking`
  - `2026-12-07-000001_selection_tickets` adds the last issued and applied ticket to the settings row. Both start at zero for existing databases.
  - `2026-12-14-000001_enable_python` adds `enable_python` (`INTEGER NOT NULL DEFAULT 1`) to `settings`.
  - `2026-12-27-000001_idle_unload_minutes` adds nullable `idle_unload_minutes` (`INTEGER`, `NULL` = off) to `settings`.

## Persisted Data and Domain Rules
- **Singleton `settings` row**: stores `active_weight_id`, `auto_load_last_weights`, `idle_unload_minutes` (nullable, `1..=1440`, default `None`), `active_conversation_id`, `system_prompt`, `temperature`, `top_p`, `enable_thinking` (defaults to `true`), `enable_web_search` (defaults to `true`), and `enable_python` (defaults to `true`). `patch_settings` reads the row, validates `active_conversation_id`, updates the row, and reads counts inside one atomic SQLite transaction.
- **Validation**: validates inbound `protocol` DTOs via `garde`'s `.validate()` before persisting changes (see [`_ks/code/rust/rules/io-validation.md`](../../code/rust/rules/io-validation.md)).
- **`conversations` and ordered `messages`**:
  - Uses canonical `protocol::Role` conversions and `DEFAULT_CONVERSATION_TITLE` (`"New chat"`), auto-titling default conversations from the first user message.
  - Enforces soft deletes per [`_ks/code/general/rules/soft-delete.md`](../../code/general/rules/soft-delete.md): sets `deleted_at` (Unix epoch ms) atomically on `conversations` and child `messages`, clears `settings.active_conversation_id` when the active conversation is deleted, and filters `deleted_at.is_null()` on all active queries so deleted records return `NotFound` / `InvalidInput`.
  - Supports atomic reply regeneration via `Storage::replace_last_assistant_message` and detached `Storage::spawn_replace_last_assistant_message`: verifies the active conversation exists, checks that `expected_message_id` is still the latest active assistant row (returning `StorageError::Conflict` otherwise), stamps `deleted_at` on the superseded row, inserts the replacement row with current `weights_name` and optional `sources`, and updates `conversations.updated_at` and `weight_id` while preserving `title` and active message counts.
