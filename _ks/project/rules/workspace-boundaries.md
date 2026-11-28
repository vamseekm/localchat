# `lchat` Workspace Boundaries Rule

Extends [`_ks/code/rust/rules/modular-architecture.md`](../../code/rust/rules/modular-architecture.md) and [`_ks/code/general/rules/modular-architecture.md`](../../code/general/rules/modular-architecture.md) for `lchat`.

## Crate Ownership
- `crates/protocol`: Shared target-agnostic wire DTOs, `<think>` parser, `garde` IO validators, and `sse` parser (`native` and `wasm32`).
- `crates/storage`: Async embedded SQLite (`diesel` + `diesel-async`) persistence crate exporting `Storage` and `StorageError` (zero HTTP server or UI coupling).
- `crates/weights`: Local GGUF and MLX weights crate owning `CatalogWeight`, `WeightStore`, `ResolvedWeights`, and `WeightError` (zero HTTP server coupling).
- `crates/inference`: Embedded in-process inference crate (`llama-cpp-2` for GGUF, `oxinfer` for MLX) exporting `InferenceEngine`, `WeightsTarget`, `BoxFuture`, `EngineRouter`, `LlamaCppEngine`, and `OxinferEngine`.
- `crates/api`: Pure HTTP/SSE adapter crate wiring Axum handlers (`crates/api/src/handlers/api/.../<verb>.rs`) to `storage`, `weights`, and `inference`, exporting `ApiConfig`, `ApiServer`, and `StartupTask` (no `reqwest`, `dirs`, `anyhow`, or `tokio` dependencies).
- `crates/backend`: Thin self-contained server binary owning CLI flags, embedded static web asset serving (`WebAssets`), TCP listener setup, and graceful shutdown.
- `crates/ui`: Shared GPUI desktop and browser frontend (`client/`, `state/`, `input/`, `components/`, `screens/`, `theme.rs`) exporting `LchatApp` plus `client`, `input`, and `state`.

## Dependency Direction
- `protocol`: no runtime or UI dependencies.
- `storage`: depends on `protocol` (never `weights`, `inference`, `api`, `backend`, or `ui`).
- `weights`: depends on `protocol` (never `storage`, `inference`, `api`, `backend`, or `ui`).
- `inference`: depends on `protocol` (never `storage`, `weights`, `api`, `backend`, or `ui`).
- `api`: depends on `protocol`, `storage`, `weights`, and `inference` (never `backend` or `ui`).
- `backend`: depends on `api` (never duplicates domain or API logic).
- `ui`: depends on `protocol` (never `storage`, `weights`, `inference`, `api`, or `backend`).

## Mirror Test Crates
- `tests/protocol` (`protocol-tests`)
- `tests/storage` (`storage-tests`)
- `tests/weights` (`weights-tests`)
- `tests/inference` (`inference-tests`)
- `tests/api` (`api-tests`)
- `tests/backend` (`backend-tests`)
- `tests/ui` (`ui-tests`)

## Documentation Alignment
- Keep `README.md` aligned with [`_ks/project/architecture/workspace.md`](../architecture/workspace.md) and [`_ks/project/references/ui-guide.md`](../references/ui-guide.md) whenever crates, CLI flags, environment variables, `just` recipes, or major UI workflows change.
