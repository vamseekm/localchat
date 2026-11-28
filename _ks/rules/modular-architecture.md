# Modular Architecture Rule

Organize the repository into workspace crates and focused modules with explicit module boundaries.

## Core Principles
1. **Give each domain object and major subsystem its own crate**:
   - `crates/protocol`: Shared target-agnostic wire DTOs and framing parsers (`native` and `wasm32`).
   - `crates/weights`: Domain crate for local GGUF and MLX weights owning the Hugging Face catalog (`CatalogWeight`), shared HF cache and multi-file Xet downloads (`WeightStore`), loadable location descriptors (`ResolvedWeights`), and pure domain errors (`WeightError`) with zero HTTP server coupling (named `weights` rather than generic `models` to avoid clashing with ORM/data-model conventions).
   - `crates/inference`: Domain crate for embedded in-process inference (`llama-cpp-2` for GGUF, `oxinfer` for MLX safetensors, Metal GPU on macOS) exposing `InferenceEngine`, `WeightsTarget`, `BoxFuture`, `EngineRouter`, `LlamaCppEngine`, and `OxinferEngine`.
   - `crates/api`: Pure HTTP/SSE adapter crate wiring Axum routes (`handlers/<http_path>/<verb>.rs`) to `weights` and `inference` behind a small public facade (`ApiConfig`, `ApiServer`).
   - `crates/backend`: Thin self-contained executable server binary owning CLI flags, embedded static web asset serving (`WebAssets`), TCP listener setup, and graceful shutdown.
   - `crates/ui`: Shared GPUI desktop and browser frontend organized into focused modules (`client`, `input`, `state`, `views/`, `theme.rs`) exporting `LchatApp`.
2. **Keep `lib.rs` and `mod.rs` as pure facades exporting only types and modules (explicit exports only)**:
   - Crate roots (`lib.rs`) and module roots (`mod.rs`) must export only types (structs, enums, traits, type aliases) and modules (`pub mod ...;`, explicit `pub use module::Type;`); never export free functions directly from a crate root.
   - Always use explicit named exports (`pub use module::Type;`); never use wildcard (`pub use module::*;`) or blanket barrel re-exports.
   - Attach crate operations as methods on owning types (for example, `ApiServer::build`, `CatalogWeight::defaults`, `WebAssets::attach`, `LchatApp::run`) or place them inside a public module (`protocol::sse`).
   - Place all implementation logic in separate private module files.
   - **One module per file**: Never define inline `mod name { ... }` blocks inside a `.rs` file; give every module its own file (or `<name>/mod.rs` facade + submodule files).
   - **One HTTP handler per file mirroring HTTP path + verb**: Place each HTTP route handler at `handlers/<http_path>/<verb>.rs` using `_<param>/` folders for dynamic URL parameters (for example, `handlers/api/health/get.rs`, `handlers/api/chat/post.rs`, `handlers/api/weights/get.rs`, `handlers/api/weights/_id/delete.rs`, `handlers/api/weights/_id/{download,cancel,load}/post.rs`), with every `mod.rs` acting as a pure documented (`//!`) module facade.
3. **Keep tests in mirror crates and test through public interfaces**:
   - Place tests in 1:1 mirror test crates under `tests/<crate>/` (`tests/protocol`, `tests/weights`, `tests/inference`, `tests/api`, `tests/backend`, `tests/ui`) rather than inline `#[cfg(test)]` blocks or `crates/<crate>/tests/`.
   - Production crates under `crates/` must contain no test code or `[dev-dependencies]`.
   - Mirror test crates must verify functionality exclusively through each crate's public interface, never by reaching into private internals.
4. **Prefer deep modules with minimal interfaces**:
   - Hide substantial implementation complexity (GGUF loading, Metal GPU inference, HTTP streaming, disk persistence, cross-target transport, input handling) behind small, cohesive public types and functions.
   - Keep internal helpers, route handlers, state structs, and domain invariants private (`mod`, `pub(crate)`, `pub(super)`) unless external callers genuinely require them.
   - Avoid shallow pass-through wrappers, micro-files that scatter one decision across many signatures, or leaking internal runtime types across crate boundaries.
5. **Preserve clean dependency direction**:
   - `protocol` has no runtime or UI dependencies.
   - `weights` depends on `protocol` (never `inference`, `api`, `backend`, or `ui`).
   - `inference` depends on `protocol` (never `weights`, `api`, `backend`, or `ui`).
   - `api` depends on `protocol`, `weights`, and `inference` (never `backend` or `ui`).
   - `backend` depends on `api` (never duplicates domain or API logic).
   - `ui` depends on `protocol` (never `weights`, `inference`, `api`, or `backend`).
6. **Keep domain branching and dispatch inside domain crates (thin adapters)**:
   - Adapter and transport layers (HTTP handlers in `crates/api`, CLI wiring in `crates/backend`, views in `crates/ui`) must only adapt requests, responses, and errors — never match on domain format or backend variants to translate between crates or route execution.
   - Own format/backend dispatch, validation, and transitions inside the domain crate (`crates/inference`, `crates/weights`) so adding a new format or engine does not require editing HTTP handlers or other adapters.
