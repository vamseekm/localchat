# `localchat` Workspace Boundaries Rule

Extends [`_ks/code/rust/rules/modular-architecture.md`](../../code/rust/rules/modular-architecture.md) and [`_ks/code/general/rules/modular-architecture.md`](../../code/general/rules/modular-architecture.md) for `localchat`.

## Crate Ownership
- `crates/protocol`: Shared target-agnostic wire DTOs, `<think>` parser, `garde` IO validators, and `sse` parser (`native` and `wasm32`).
- `crates/attachments`: Local file attachment domain crate (`pdf-extract`) exporting `AttachmentError`, `AttachmentExtractor`, `ExtractedAttachment`, `AttachmentPrompt`, `PromptAttachment`, `PromptMessage`, `SandboxAttachment`, and `SandboxProjection` (zero HTTP, storage, weights, sandbox, or inference coupling).
- `crates/storage`: Async embedded SQLite (`diesel` + `diesel-async`) persistence crate exporting `Storage`, `StorageError`, `NewLocalWeight`, `StoredMcpServer`, `NewAttachment`, `StoredAttachment`, and `UserMessageEdit` (zero HTTP server or UI coupling).
- `crates/weights`: Local GGUF weights crate owning `CatalogWeight`, `CatalogVariant`, `InspectedLocalWeight`, `WeightStore`, `ResolvedWeights`, and `WeightError` (zero HTTP server coupling).
- `crates/inference`: Embedded in-process GGUF inference crate (`llama-cpp-2`) exporting `InferenceEngine`, `WeightsTarget`, `BoxFuture`, `UnloadError`, `ActivityGuard`, `WeightsLifecycle`, `ContextWindow`, `ContextSelection`, `ContextPoolConfig`, `PrefixReusePlan`, `PartialCheckpoint`, `PartialCheckpointStore`, `PrefixCacheTracker`, `ChatSession`, `ChatDelta`, `ChatStep`, and `LlamaCppEngine`.
- `crates/research`: Online research domain crate exporting `ResearchClient`, `SearchResult`, `PageContent`, `ResearchError`, `WebTransport`, `TransportResponse`, and `TransportFuture` (DuckDuckGo web search with official Instant Answer and Wikipedia fallbacks, plus SSRF-guarded page reading; zero HTTP server coupling).
- `crates/tools`: Reusable LLM tools and local stdio MCP runtime domain crate exporting `Tool`, `ToolContext`, `ToolOutput`, `ToolFuture`, `ToolError`, `ToolChatStream`, `ToolRegistry`, `WebSearchTool`, `PythonTool`, `McpLimits`, `McpManager`, `McpServerConfig`, and `McpTool` (zero HTTP server, storage, weights, or inference coupling).
- `crates/sandbox`: Pure-Rust embedded Python sandbox crate (`monty`) exporting `SandboxRunner`, `SandboxFile`, `MontySandbox`, `SandboxLimits`, `SandboxError`, and `BoxFuture` (zero HTTP, storage, weights, or inference coupling).
- `crates/api`: Pure HTTP/SSE adapter crate wiring Axum handlers (`crates/api/src/handlers/api/.../<verb>.rs`) to `attachments`, `storage`, `weights`, `inference`, `tools`, and `sandbox`, exporting `ApiConfig`, `ApiServer`, `StartupTask`, and `ShutdownTask` (no `reqwest`, `dirs`, `anyhow`, or `tokio` dependencies).
- `crates/backend`: Thin self-contained server binary owning CLI flags, embedded static web asset serving (`WebAssets`), TCP listener setup, and graceful shutdown.
- `web/`: SvelteKit application using the HTTP and streaming contracts of the Rust API.

## Dependency Direction
- `protocol`: no runtime or UI dependencies.
- `attachments`: depends on `protocol` (never `storage`, `weights`, `inference`, `research`, `tools`, `sandbox`, `api`, `backend`, or `ui`).
- `storage`: depends on `protocol` (never `attachments`, `weights`, `inference`, `api`, `backend`, or `ui`).
- `weights`: depends on `protocol` (never `storage`, `inference`, `api`, `backend`, or `ui`).
- `inference`: depends on `protocol` (never `storage`, `weights`, `research`, `sandbox`, `api`, `backend`, or `ui`).
- `research`: pure HTTP/HTML search and page-reading crate (never `storage`, `weights`, `inference`, `tools`, `sandbox`, `api`, `backend`, or `ui`).
- `tools`: depends on `protocol`, `research`, and `sandbox` (never `storage`, `weights`, `inference`, `api`, `backend`, or `ui`).
- `sandbox`: depends on `protocol` (never `storage`, `weights`, `inference`, `research`, `tools`, `api`, `backend`, or `ui`).
- `api`: depends on `protocol`, `attachments`, `storage`, `weights`, `inference`, `tools`, and `sandbox` (never `backend` or `ui`).
- `backend`: depends on `api` (never duplicates domain or API logic).
- The browser calls the API on the same origin. Rust crates have no build dependency on a frontend framework.

## Mirror Test Crates
All tests must live in 1:1 mirror crates with no exceptions and zero test code in production crates (see [`mirror-tests.md`](mirror-tests.md)):
- `tests/protocol` (`protocol-tests`)
- `tests/attachments` (`attachments-tests`)
- `tests/storage` (`storage-tests`)
- `tests/weights` (`weights-tests`)
- `tests/inference` (`inference-tests`)
- `tests/research` (`research-tests`)
- `tests/tools` (`tools-tests`)
- `tests/sandbox` (`sandbox-tests`)
- `tests/api` (`api-tests`)
- `tests/backend` (`backend-tests`)
- Browser tests live in `web/tests/`.

## Documentation Alignment
- Keep `README.md` aligned with [`_ks/project/architecture/workspace.md`](../architecture/workspace.md) and [`_ks/project/references/ui-guide.md`](../references/ui-guide.md) whenever crates, CLI flags, environment variables, `just` recipes, or major UI workflows change.
