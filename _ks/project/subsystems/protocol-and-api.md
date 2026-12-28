# Protocol, API, and Backend Subsystems

Source paths: `crates/protocol/`, `crates/api/`, `crates/backend/`.
Mirror tests: `tests/protocol/tests/protocol.rs`, `tests/api/tests/api.rs`, `tests/backend/tests/web_assets.rs`.

## `crates/protocol`
Pure target-agnostic wire DTO and parser crate compiled for both native and `wasm32-unknown-unknown`.
- `src/lib.rs` (facade): exports types and `pub mod sse`.
- `src/chat.rs`, `src/storage.rs`, `src/weights.rs`, `src/sandbox.rs`: `Role` (with canonical `as_str` and `FromStr`), `ChatMessage`, `ChatRequest`, `HealthResponse`, `EngineStatus`, `WeightHealthResponse`, `StreamEvent`, `GenerationParams`, `DEFAULT_CONVERSATION_TITLE`, `PROMPT_PRESET_NAME_MAX_CHARS`, sampling, idle-unload, and tool defaults/bounds (`DEFAULT_TEMPERATURE`, `DEFAULT_TOP_P`, `DEFAULT_ENABLE_THINKING`, `DEFAULT_ENABLE_PYTHON`, `TEMPERATURE_MIN`/`MAX`, `TOP_P_MIN`/`MAX`, `IDLE_UNLOAD_MINUTES_MIN`/`MAX`), `Settings` (including nullable `idle_unload_minutes`), `SettingsPatch` (tri-state `idle_unload_minutes`), `PromptPreset`, `CreatePromptPresetRequest`, `UpdatePromptPresetRequest`, `ConversationSummary`, `StoredMessage`, `Conversation` (with optional `prompt_preset_id` and `system_prompt`), `CreateConversationRequest` (optional `title`, `prompt_preset_id`, `system_prompt`), `UpdateConversationRequest` (partial patch for `title` and tri-state `prompt_preset_id` / `system_prompt`), `SendConversationMessageRequest`, `RegenerateReplyRequest`, `EditConversationMessageRequest`, `ForkConversationRequest`, `SandboxLanguage`, `SandboxRunStatus`, `SandboxRunRequest`, `SandboxRunResponse`, `PythonToolCall`, `PythonRunRecord`, `WeightsFormat`, `MemoryKind`, `HostMemory`, `MemoryFitLevel`, `MemoryFit`, `WeightDownloadState`, `WeightVariant` (with optional `fit`), `WeightRecord`, `WeightsResponse` (with optional `host_memory`), `HubWeightSort`, `HubWeightRepo`, `HubWeightSearchResponse`, `HubWeightCard`, `HubAuxiliaryRole`, `HubAuxiliaryFile`, `HubWeightVariant` (with optional `fit`), `HubWeightFilesResponse`, `DownloadHubWeightRequest`.
- `src/thinking.rs`: `THINK_OPEN_TAG`, `THINK_CLOSE_TAG`, and `ParsedMessage` separating `<think>...</think>` reasoning from final answers and hiding empty `<think></think>` blocks.
- `src/validate.rs`: declarative `garde` IO validation helpers (non-blank trimmed text, optional non-blank text, strict `owner/name` Hugging Face repo IDs, safe deduplicated relative `.gguf` file paths, finite numeric bounds) applied to inbound request DTOs per [`_ks/code/rust/rules/io-validation.md`](../../code/rust/rules/io-validation.md).
- `src/sse.rs`: SSE line/chunk parser (`protocol::sse`).

## `crates/api`
Pure HTTP/SSE adapter crate exporting `ApiConfig`, `ApiServer`, and `StartupTask` (no `reqwest`, `dirs`, `anyhow`, or `tokio` dependencies).
- Core private modules:
  - `src/config.rs`: `ApiConfig` backed by a mutually exclusive `StorageSource` enum (`InMemory`, `DefaultDir`, `DataDir`, `Custom`) plus optional `sandbox: Option<Arc<dyn SandboxRunner>>` (defaulting to `MontySandbox::default()`).
  - `src/state.rs`: shared `AppState` holding `storage`, `weights`, `engine`, and `sandbox`, distinguishing `active_weights_name` (`EngineStatus::Ready` only) from `protected_weights_name` (`Ready` or `Loading`, so `Failed` weights can be deleted), syncing `idle_unload_minutes` to `engine`, auto-reloading idle-unloaded weights before chat turns (`ensure_weights_ready_for_chat`), and wrapping chat streams in `GuardedStream` holding an `ActivityGuard` across web search and Python tool passes.
  - `src/validated_json.rs`: shared `ValidatedJson<T>` Axum extractor enforcing `garde` validation at the HTTP boundary.
  - `src/http_error.rs`: maps storage (including `StorageError::Conflict` -> `409 Conflict`), weights, validation, sandbox, and inference (`UnloadError`) errors to HTTP status codes.
  - `src/persisting_stream.rs`: shared `PersistingStream` SSE wrapper (`PersistTarget::Append`, `PersistTarget::ReplaceLastAssistant`, and `PersistTarget::ReplaceFromUserMessage`) with discriminated `PersistState` for at-most-once SQLite saves; drops its upstream `GuardedStream` immediately on terminal events to release `ActivityGuard`, surfaces save failures as `StreamEvent::Error` instead of masking them behind `Done`, and skips DB writes on pre-token aborts or errors.
  - `src/tool_loop.rs`: bounded hybrid Python tool-calling stream driver (`MAX_TOOL_STEPS = 4`) shared by `/api/chat`, `/api/conversations/{id}/messages`, `/api/conversations/{id}/messages/{message_id}/edit`, and `/api/conversations/{id}/regenerate`.
  - `src/sse.rs`: SSE response stream builder.
  - `src/server.rs`: `ApiServer::build` and `ApiServer::build_with_restore` (applies persisted `idle_unload_minutes` even when `auto_load_last_weights` is disabled, resumes queued downloads, and background auto-loads cached `active_weight_id` when enabled).
- Route handler tree (`crates/api/src/handlers/`, mirroring HTTP path and verb 1:1):
  - `api/health/get.rs`: `GET /api/health` (server liveness `{"status": "ok"}`)
  - `api/chat/post.rs`: `POST /api/chat` (stateless SSE streaming with `ActivityGuard` lease, automatic idle-unloaded reload, and persisted generation defaults)
  - `api/settings/{get,patch}.rs`: `GET /api/settings`, `PATCH /api/settings` (syncs `idle_unload_minutes` updates to `engine` only when patched). Selection writes accept an optional `selection_ticket`. Old clients can still select or clear a chat without a ticket.
  - `api/settings/selection_tickets/post.rs`: `POST /api/settings/selection-tickets` returns the next integer ticket. An older ticket cannot replace a newer saved choice. The server returns HTTP 409 on conflict.
  - `api/prompt_presets/{get,post}.rs`: `GET /api/prompt-presets`, `POST /api/prompt-presets` (`201 Created`, `400`, `409`)
  - `api/prompt_presets/_id/{patch,delete}.rs`: `PATCH /api/prompt-presets/{id}` (`200 OK`, `400`, `404`, `409`), `DELETE /api/prompt-presets/{id}` (`204 No Content`, `404`; preserves deleted preset text onto active referencing chats)
  - `api/conversations/{get,post}.rs`: `GET /api/conversations`, `POST /api/conversations` (accepts optional `title`, `prompt_preset_id`, or `system_prompt`)
  - `api/conversations/_id/{get,patch,delete}.rs`: `GET`, `PATCH` (partial title and/or prompt update), `DELETE /api/conversations/{id}`
  - `api/conversations/_id/fork/post.rs`: `POST /api/conversations/{id}/fork` (validates `ForkConversationRequest` via `garde`, supports optional UUID `Idempotency-Key` replay, clones active history and prompt settings into a new independent conversation via `Storage::fork_conversation`, and returns `201 Created` + `Conversation`)
  - `api/conversations/_id/messages/post.rs`: `POST /api/conversations/{id}/messages` (persists user turn, resolves effective per-conversation `system_prompt` atomically, holds `ActivityGuard` across optional idle auto-reload and streaming, and saves via `PersistingStream` in `Append` mode)
  - `api/conversations/_id/messages/_message_id/edit/post.rs`: `POST /api/conversations/{id}/messages/{message_id}/edit` (validates `EditConversationMessageRequest` via `garde`, enforces positive `message_id`, checks optional `expected_last_message_id` CAS against the latest active message before target lookup so concurrent edits report `409`, verifies target is an active `user` message, resolves effective per-conversation `system_prompt` atomically, holds `ActivityGuard` across optional idle auto-reload and streaming, and saves via `PersistingStream` in `ReplaceFromUserMessage` mode)
  - `api/conversations/_id/regenerate/post.rs`: `POST /api/conversations/{id}/regenerate` (accepts optional `ValidatedJson<RegenerateReplyRequest>`, verifies tail assistant reply + preceding user turn and optional `expected_message_id` CAS check, resolves effective per-conversation `system_prompt` atomically, holds `ActivityGuard` across optional idle auto-reload and streaming, and saves via `PersistingStream` in `ReplaceLastAssistant` mode)
  - `api/weights/get.rs`: `GET /api/weights` (returns `WeightsResponse` with cached `host_memory` and per-variant `fit` estimates)
  - `api/weights/status/get.rs`: `GET /api/weights/status` (loaded-weights `WeightHealthResponse`)
  - `api/weights/search/get.rs`: `GET /api/weights/search?q=<query>&sort=<trending|newest|downloads|likes>&limit=<n>` (flat Hugging Face GGUF search with sort)
  - `api/weights/search/files/get.rs`: `GET /api/weights/search/files?repos=<r1,r2>&base_repo=<owner/name>` (loadable GGUF precisions with per-variant `fit`, auxiliary sidecars, and cleaned model card)
  - `api/weights/download/post.rs`: `POST /api/weights/download` (validated `DownloadHubWeightRequest` starting custom Hugging Face GGUF downloads)
  - `api/weights/unload/post.rs`: `POST /api/weights/unload` (releases loaded/failed weights synchronously, returns `409 Conflict` when streaming or loading, clears `active_weight_id` without altering `auto_load_last_weights`, and returns updated `WeightsResponse`)
  - `api/weights/_id/delete.rs`: `DELETE /api/weights/{id}` (blocks only `Ready`/`Loading` or downloading weights, allowing `Failed` weights to be deleted, and clears stale saved `active_weight_id`)
  - `api/weights/_id/download/post.rs`: `POST /api/weights/{id}/download` (starts or resumes a download)
  - `api/weights/_id/pause/post.rs`: `POST /api/weights/{id}/pause` (pauses an active download while preserving `.incomplete` + `.incomplete.resume` blobs on disk)
  - `api/weights/_id/cancel/post.rs`: `POST /api/weights/{id}/cancel` (aborts the download and discards `.incomplete*` files)
  - `api/weights/_id/load/post.rs`: `POST /api/weights/{id}/load` (persists `active_weight_id`)
  - `api/sandbox/run/post.rs`: `POST /api/sandbox/run` (validates `SandboxRunRequest` via `garde` and executes code in `state.sandbox`)

## `crates/backend`
Thin self-contained server binary exporting only `WebAssets`.
- `src/main.rs`: builds the `localchat` executable, parses `--host`/`LOCALCHAT_HOST` (default `127.0.0.1`; `just dev` defaults to `0.0.0.0`), `--port`/`LOCALCHAT_PORT` (default `8080`), and `--data-dir`/`LOCALCHAT_DATA_DIR`, mounts `ApiServer::build_with_restore`, and spawns the startup restore task.
- `build.rs`: embeds all built SvelteKit assets from `web/build` into `$OUT_DIR/embedded_web.rs` when `web/build/index.html` exists; emits an empty table before `just web-build` so clean checkouts compile and test cleanly.
- `src/web_assets.rs`: `WebAssets::attach` serves embedded static assets with gzip compression (keeping SSE responses uncompressed), SPA `index.html` fallback for page routes (`/`, `/chat`, `/chat/{id}`, `/weights`, `/settings`), `404 Not Found` for unknown `/api/*` paths and missing static filenames, and no `COOP`/`COEP` headers so iframe previews work.
