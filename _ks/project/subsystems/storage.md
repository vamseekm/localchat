# Storage Subsystem (`crates/storage`)

Source paths: `crates/storage/src/`, `crates/storage/migrations/`.
Mirror tests: `tests/storage/tests/storage.rs`.

## Ownership and Exports
- Pure async SQLite persistence crate using `diesel`, `diesel-async`, `diesel_migrations`, and bundled `libsqlite3-sys` (zero HTTP server or UI coupling).
- `src/lib.rs` (facade) exports only `Storage`, `StorageError`, `NewLocalWeight`, and `UserMessageEdit`.
- Internal modules: `error.rs`, `schema.rs`, `models.rs`, `db.rs`, `settings.rs`, `prompt_presets.rs`, `local_weights.rs`, `conversations.rs`, `store.rs`.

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
  - `2026-12-27-000002_prompt_presets` creates `prompt_presets` with a case-insensitive active-name unique index (`WHERE deleted_at IS NULL`) and adds nullable `system_prompt` and `prompt_preset_id` columns (with partial active index) to `conversations`.
  - `2026-12-28-000001_local_weights` creates `local_weights` (`id` `local--<uuid>`, `name`, `quantization`, `entry_path`, `files_json`, `size_bytes`, `active_label`, `created_at`, `updated_at`, nullable `deleted_at`) with a partial active unique index on `entry_path` (`WHERE deleted_at IS NULL`) and an active `created_at` index.
  - `2026-12-28-000002_context_settings` adds `context_length` (`INTEGER NOT NULL DEFAULT 8192`), nullable `max_output_tokens` (`INTEGER DEFAULT 4096`, `NULL` = Max), and `kv_cache_quant` (`TEXT NOT NULL DEFAULT 'f16'`) to `settings`.

## Persisted Data and Domain Rules
- **Singleton `settings` row**: stores `active_weight_id`, `auto_load_last_weights`, `idle_unload_minutes` (nullable, `1..=1440`, default `None`), `context_length` (`512..=262144`, default `8192`), `max_output_tokens` (nullable, `128..=65536`, default `Some(4096)`), `kv_cache_quant` (`f16`/`q8_0`/`q4_0`, default `f16`, with defensive read clamping and `F16` fallback), `active_conversation_id`, `system_prompt`, `temperature`, `top_p`, `enable_thinking` (defaults to `true`), `enable_web_search` (defaults to `true`), and `enable_python` (defaults to `true`). `patch_settings` reads the row, validates `active_conversation_id`, updates the row, and reads counts inside one atomic SQLite transaction. Overflow trimming during inference never mutates or truncates persisted `conversations` or `messages`.
- **Validation**: validates inbound `protocol` DTOs via `garde`'s `.validate()` before persisting changes (see [`_ks/code/rust/rules/io-validation.md`](../../code/rust/rules/io-validation.md)).
- **Reusable `prompt_presets`**:
  - Starts empty (no pre-seeded presets) and lists active rows ordered case-insensitively by `name` then `created_at ASC` via `Storage::list_prompt_presets`.
  - `Storage::create_prompt_preset` and `Storage::update_prompt_preset` validate DTOs via `.validate()`, trim `name` and `prompt`, enforce active case-insensitive name uniqueness (`StorageError::Conflict`), and reject empty patches (`StorageError::InvalidInput`).
  - `Storage::delete_prompt_preset` runs an atomic soft-delete transaction: stamps `deleted_at` and `updated_at` on the active preset row, copies the preset's text into `conversations.system_prompt` and clears `prompt_preset_id` on active referencing conversations without changing their `updated_at`, and clears `prompt_preset_id` on soft-deleted conversations.
- **Linked `local_weights`**:
  - `Storage::list_local_weights` lists active rows (`deleted_at IS NULL`) ordered by `created_at ASC, id ASC`.
  - `Storage::create_local_weight` generates a `local--<uuid>` ID, disambiguates immutable `active_label` inside the transaction when active rows share the same `name` and `quantization` (using parent folder name and numeric suffix when needed), and maps active `entry_path` unique index collisions to `StorageError::Conflict`.
  - `Storage::delete_local_weight` soft-deletes the active row (`deleted_at`, `updated_at`) and clears matching `settings.active_weight_id` inside one atomic transaction, allowing later re-linking of the same path.
- **`conversations` and ordered `messages`**:
  - Uses canonical `protocol::Role` conversions and `DEFAULT_CONVERSATION_TITLE` (`"New chat"`), auto-titling default conversations from the first user message.
  - Enforces mutually exclusive conversation prompt states (`Default` with both `prompt_preset_id` and `system_prompt` null, `Preset` linking an active preset row, or `Custom` storing trimmed `system_prompt`) across `create_conversation_with_key` and partial `update_conversation`. `Storage::resolve_conversation_system_prompt` resolves active linked preset text, then custom `system_prompt`, then global `settings.system_prompt` under one connection lock.
  - Enforces soft deletes per [`_ks/code/general/rules/soft-delete.md`](../../code/general/rules/soft-delete.md): sets `deleted_at` (Unix epoch ms) atomically on `conversations` and child `messages`, clears `settings.active_conversation_id` when the active conversation is deleted, and filters `deleted_at.is_null()` on all active queries so deleted records return `NotFound` / `InvalidInput`.
  - Supports atomic reply regeneration via `Storage::replace_last_assistant_message` and detached `Storage::spawn_replace_last_assistant_message`: verifies the active conversation exists, checks that `expected_message_id` is still the latest active assistant row (returning `StorageError::Conflict` otherwise), stamps `deleted_at` on the superseded row, inserts the replacement row with current `weights_name` and optional `sources`, and updates `conversations.updated_at` and `weight_id` while preserving `title` and active message counts.
  - Supports atomic editing of any past user message via `Storage::replace_from_user_message` and detached `Storage::spawn_replace_from_user_message` taking `UserMessageEdit`: validates positive IDs and non-blank contents, verifies the active conversation exists, checks `expected_last_message_id` against the latest active row first (returning `StorageError::Conflict` on concurrent edits), confirms the target row is an active `user` message, stamps `deleted_at` on all active rows with `id >= target_message_id`, inserts the trimmed edited user message and its replacement assistant reply, refreshes `updated_at` and optional `weight_id`, and updates `title` only when editing the first message of a default or auto-titled conversation (preserving manual custom titles).
  - Supports atomic conversation forking without schema migrations via `Storage::fork_conversation`: validates positive `message_id`, non-blank optional `title`, and optional UUID idempotency key (`fork-{uuid}`), replays existing active keyed forks (or returns `NotFound` when soft-deleted), verifies active source conversation and target message, clones active rows (`id <= message_id` for `assistant`, `id < message_id` for `user`) preserving `role`, `content`, `weights_name`, `sources_json`, and `created_at` in `id ASC` order, assigns a collision-free title (`<base> (fork)`, `<base> (fork 2)`, stripping trailing fork suffixes across active titles), inherits `active_weight_id.or(source.weight_id)` along with `prompt_preset_id` and `system_prompt`, and leaves `settings.active_conversation_id` unchanged.
