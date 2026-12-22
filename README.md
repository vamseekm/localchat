# lchat

Local LLM chat with GGUF inference, model downloads, and a SvelteKit browser interface. The Rust executable serves the app and runs inference locally.

## Features
- **Self-contained binary**: The Rust backend embeds the SvelteKit build and runs GGUF inference with `llama.cpp`. Apple Metal accelerates inference on macOS.
- **Hugging Face GGUF search and shared cache (`hf-hub 1.0` + Xet)**: Open the **Weights** page to search Hugging Face for any GGUF model by name or URL, sort by downloads, trending, likes, or recent updates, inspect the model card in Split View, and download any available bit precision (`IQ2_XXS` through `BF16`/`F16`, merged across uploaders including multi-part split GGUFs) into the shared Hugging Face cache (`$HF_HUB_CACHE` / `$HF_HOME/hub` / `~/.cache/huggingface/hub`), automatically reusing cached weights across restarts with cancel, delete, and **Use in chat**.
- **Local SQLite storage (`crates/storage`)**: Automatically saves settings (last loaded weights, startup auto-load toggle, thinking mode toggle, Auto Python toggle, system prompt, temperature, top-p) and full conversation history (create, switch, rename, delete, and partial-reply persistence on stop) in one local `lchat.db` file shared across desktop and browser sessions.
- **Embedded Python sandbox (`crates/sandbox`)**: Runs pure Python scripts inside a self-contained `monty` VM with no external Python install and no host file or network access. Supports manual `Run` buttons on Python code blocks in chat replies and automatic model tool calls (`run_python`) gated by the persisted `Auto` toggle.
- **Browser interface**: Chat, Weights, and Settings share a unified full-height dark workspace rail on desktop and a compact drawer on narrow screens. Chat renders formatted Markdown replies with code-block `Copy` and Python `Run` actions, collapsible `Auto` run disclosures, selectable thinking sections, conversation filtering, inline weights switching, and interrupted-reply persistence.
- **Modular deep-crate architecture** (crate roots export only types and modules; mirror test crates under `tests/<crate>/` testing only public interfaces):
  - `crates/protocol` — Shared wire DTOs (`Settings`, `Conversation`, `WeightsFormat`, `WeightRecord`, `HealthResponse`, `WeightHealthResponse`, `StreamEvent`) and `sse` line-parsing module for streaming replies.
  - `crates/storage` — Async embedded SQLite (`diesel` + `diesel-async` + `diesel_migrations` + bundled SQLite, WAL mode) persistence crate exporting `Storage` and `StorageError` for settings and conversations.
  - `crates/weights` — Weights domain crate powered by `hf-hub 1.0` (with Xet) owning the Hugging Face catalog (`CatalogWeight`), shared HF cache and GGUF downloads (`WeightStore`), loadable path descriptors (`ResolvedWeights`), and domain errors (`WeightError`).
  - `crates/inference` — Embedded in-process GGUF inference exporting `InferenceEngine`, `WeightsTarget`, `BoxFuture`, and `LlamaCppEngine` (`llama-cpp-2`).
  - `crates/research` — Online research domain crate exporting `ResearchClient`, `SearchResult`, `PageContent`, and `ResearchError` for DuckDuckGo web search (with official Instant Answer and Wikipedia fallbacks) and SSRF-guarded page reading.
  - `crates/tools` — Reusable LLM tools domain crate exporting `Tool`, `ToolCall`, `ToolOutput`, `ToolFuture`, `ToolError`, `ToolPrompt`, `ToolRegistry`, and `WebSearchTool`.
  - `crates/sandbox`: Pure-Rust embedded Python sandbox (`monty`) exporting `SandboxRunner`, `MontySandbox`, `SandboxLimits`, `SandboxError`, and `BoxFuture`.
  - `crates/api` — Thin HTTP/SSE adapter organized by real HTTP path and verb (`handlers/api/.../<verb>.rs`) for `/api/health`, `/api/chat`, `/api/settings`, `/api/conversations/*`, `/api/weights/*`, and `/api/sandbox/run`, exporting `ApiConfig`, `ApiServer`, and `StartupTask`.
  - `crates/backend` — Thin self-contained server binary mounting `crates/api`, spawning optional startup weights restore, and embedding the built web app (`WebAssets`, `build.rs`).
  - `web/` contains the SvelteKit routes and browser tests.
  - `tests/{protocol,storage,weights,inference,research,tools,sandbox,api,backend}` — Mirror test crates verifying each crate strictly through its public interface.
- **Commercial-safe license audit**: `deny.toml` enforces permissive + unmodified file-level `MPL-2.0` licenses (`just licenses`).

## Quick Start (`just`)

List all available recipes:
```bash
just
```

Builds require Python 3.11 or later, Node.js and npm. This build was tested with Node.js 25.3.0 and npm 11.7.0. The web build installs locked packages. Run `just warm-rust-cache` to build the backend and prepare compiled dependencies for new worktrees. Successful checks, tests, and app builds also add dependencies to the cache. Each worktree builds its own binaries in its `target/` directory. The recipes use `sccache` when installed.

### 1. Run the self-contained web app and server
```bash
just dev
```
This builds the production SvelteKit app, embeds it into the server binary, and starts listening (default port `8080`, override with `LCHAT_PORT`). Open `http://127.0.0.1:8080`, switch to **Weights**, and click **Download** when you want to fetch weights.

Downloaded weights are stored in the shared Hugging Face Hub cache (`$HF_HUB_CACHE` / `$HF_HOME/hub` / `~/.cache/huggingface/hub`) automatically via `hf-hub`.

### 2. Build one standalone release binary
```bash
just build-release
```
Produces `target/release/backend` containing embedded inference and the embedded browser interface.

### 3. Run the dev server or backend on a custom port
```bash
just web 9090
```
Or run `just backend 9090` to launch the backend binary without rebuilding the web app.

### 4. Open the app in your default browser
```bash
just desktop
```
Opens the default browser at `http://127.0.0.1:8080`. Pass a server URL to reuse an existing instance. If the launcher starts a local server, stop the launcher to stop that server.

### 5. Lint, detect dead code, test, and install Git hooks
```bash
just install-hooks   # sets git core.hooksPath to .githooks (runs `just check-all` on commit)
just lint            # runs cargo fmt --check, Clippy + dead-code checks (workspace), and cargo machete
just dead-code       # runs dead-code, unused-item, and unused-dependency checks
just check-all       # runs lint, dead-code, check, licenses, and test (also aliased as `just verify`)
just web-build       # web app into web/build/
just web-build-release
```

### Browser route tests

Run `just web-install`, then run `npx playwright install chromium` from `web/`.
On Linux, use `npx playwright install --with-deps chromium` to install the system libraries too.
To use an installed Google Chrome instead, set `LCHAT_TEST_BROWSER=chrome`.

Run `just web-routes` for the route tests or `just verify-browser` for the full checks with a browser.
The route tests start a local web server and use controlled API responses.
To test the assets from a running embedded server, set `LCHAT_TEST_URL` to its URL.
Run `just web-routes-embedded` for the route tests against a temporary local server and SQLite database.
It also checks that the desktop launcher opens and stops its server. `just verify-browser` includes this run.
The regular `just check-all` command does not require a browser.

## Configuration
- `HF_HUB_CACHE` / `HF_HOME` / `HF_TOKEN` / `HF_ENDPOINT`: Standard Hugging Face Hub environment variables honored directly by `hf-hub` for cache location, authentication, and Hub endpoint.
- `LCHAT_DATA_DIR` / `--data-dir`: Directory for the local SQLite database (`lchat.db`; defaults to the platform local app data folder, such as `~/Library/Application Support/lchat`).
- `LCHAT_HOST` / `--host` and `LCHAT_PORT` / `--port`: Bind address and port (default `127.0.0.1:8080`; `just dev` defaults host to `0.0.0.0`).
