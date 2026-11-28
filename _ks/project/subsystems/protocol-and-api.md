# Protocol, API, and Backend Subsystems

Source paths: `crates/protocol/`, `crates/api/`, `crates/backend/`.
Mirror tests: `tests/protocol/tests/protocol.rs`, `tests/api/tests/api.rs`, `tests/backend/tests/web_assets.rs`.

## `crates/protocol`
Pure target-agnostic wire DTO and parser crate compiled for both native and `wasm32-unknown-unknown`.
- `src/lib.rs` (facade): exports types and `pub mod sse`.
- `src/chat.rs`, `src/storage.rs`, `src/weights.rs`: `Role`, `ChatMessage`, `ChatRequest`, `EngineStatus`, `HealthResponse`, `StreamEvent`, `GenerationParams`, `Settings`, `SettingsPatch`, `ConversationSummary`, `StoredMessage`, `Conversation`, `CreateConversationRequest`, `UpdateConversationRequest`, `SendConversationMessageRequest`, `WeightsFormat`, `WeightDownloadState`, `WeightRecord`, `WeightsResponse`.
- `src/thinking.rs`: `ParsedMessage` separates `<think>...</think>` reasoning from final answers and hides empty `<think></think>` blocks.
- `src/validate.rs`: declarative `garde` IO validation helpers (non-blank trimmed text, finite numeric bounds) applied to inbound request DTOs per [`_ks/code/rust/rules/io-validation.md`](../../code/rust/rules/io-validation.md).
- `src/sse.rs`: SSE line/chunk parser (`protocol::sse`).

## `crates/api`
Pure HTTP/SSE adapter crate exporting `ApiConfig`, `ApiServer`, and `StartupTask` (no `reqwest`, `dirs`, `anyhow`, or `tokio` dependencies).
- Core private modules:
  - `src/config.rs`: `ApiConfig` (`with_default_storage`, `with_data_dir`, `with_storage`, `with_weights`, `with_engine`).
  - `src/state.rs`: shared `AppState`.
  - `src/validated_json.rs`: shared `ValidatedJson<T>` Axum extractor enforcing `garde` validation at the HTTP boundary.
  - `src/http_error.rs`: maps storage, weights, validation, and inference errors to HTTP status codes.
  - `src/sse.rs`: SSE response stream builder.
  - `src/server.rs`: `ApiServer::build` and `ApiServer::build_with_restore` (background auto-load of cached `active_weight_id` when enabled).
- Route handler tree (`crates/api/src/handlers/`, mirroring HTTP path and verb 1:1):
  - `api/health/get.rs`: `GET /api/health`
  - `api/chat/post.rs`: `POST /api/chat` (stateless SSE streaming using persisted generation defaults)
  - `api/settings/{get,patch}.rs`: `GET /api/settings`, `PATCH /api/settings`
  - `api/conversations/{get,post}.rs`: `GET /api/conversations`, `POST /api/conversations`
  - `api/conversations/_id/{get,patch,delete}.rs`: `GET`, `PATCH`, `DELETE /api/conversations/{id}`
  - `api/conversations/_id/messages/post.rs`: `POST /api/conversations/{id}/messages`
  - `api/weights/get.rs`: `GET /api/weights`
  - `api/weights/_id/delete.rs`: `DELETE /api/weights/{id}` (clears stale saved `active_weight_id`)
  - `api/weights/_id/download/post.rs`: `POST /api/weights/{id}/download`
  - `api/weights/_id/cancel/post.rs`: `POST /api/weights/{id}/cancel`
  - `api/weights/_id/load/post.rs`: `POST /api/weights/{id}/load` (persists `active_weight_id`)

## `crates/backend`
Thin self-contained server binary exporting only `WebAssets`.
- `src/main.rs`: parses `--host`/`LCHAT_HOST` (default `127.0.0.1`; `just dev` defaults to `0.0.0.0`), `--port`/`LCHAT_PORT` (default `8080`), and `--data-dir`/`LCHAT_DATA_DIR`, mounts `ApiServer::build_with_restore`, and spawns the startup restore task.
- `build.rs`: embeds all compiled GPUI WebAssembly files from `crates/ui/dist` into `$OUT_DIR/embedded_web.rs` when `crates/ui/dist/index.html` exists; emits an empty table before `just web-build` so clean checkouts compile and test cleanly.
- `src/web_assets.rs`: `WebAssets::attach` serves embedded static assets with gzip compression (keeping SSE responses uncompressed), SPA fallback, and no `COOP`/`COEP` headers so iframe previews work.
