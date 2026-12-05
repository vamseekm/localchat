# lchat

Self-contained local LLM chat application with embedded `llama.cpp` (GGUF) inference with Apple Metal on macOS, a Hugging Face weights downloader, and one shared GPUI frontend (native macOS desktop and embedded WebAssembly web app).

## Features
- **Self-contained binary**: Compiles `llama.cpp` (for GGUF) directly into the Rust binary via `crates/inference` with Metal GPU acceleration on macOS, and embeds the compiled GPUI WebAssembly bundle into the `backend` executable. No external inference server, Python runtime, or runtime asset directory is required.
- **Hugging Face GGUF search and shared cache (`hf-hub 1.0` + Xet)**: Open the **Weights** page to search Hugging Face for any GGUF model by name or URL, sort by downloads, trending, likes, or recent updates, inspect the model card in Split View, and download any available bit precision (`IQ2_XXS` through `BF16`/`F16`, merged across uploaders including multi-part split GGUFs) into the shared Hugging Face cache (`$HF_HUB_CACHE` / `$HF_HOME/hub` / `~/.cache/huggingface/hub`), automatically reusing cached weights across restarts with cancel, delete, and **Use in chat**.
- **Local SQLite storage (`crates/storage`)**: Automatically saves settings (last loaded weights, startup auto-load toggle, thinking mode toggle, system prompt, temperature, top-p) and full conversation history (create, switch, rename, delete, and partial-reply persistence on stop) in one local `lchat.db` file shared across desktop and browser sessions.
- **Shared desktop and browser UI**: One neutral dark charcoal GPUI frontend (`crates/ui`) with a collapsible conversation sidebar, minimal left-rail thinking disclosures with a composer `Think` pill, Weights downloader, and Settings page runs natively on macOS and in the browser via WebAssembly.
- **Modular deep-crate architecture** (crate roots export only types and modules; mirror test crates under `tests/<crate>/` testing only public interfaces):
  - `crates/protocol` — Shared wire DTOs (`Settings`, `Conversation`, `WeightsFormat`, `WeightRecord`, `HealthResponse`, `WeightHealthResponse`, `StreamEvent`) and `sse` line-parsing module (`native` and `wasm32`).
  - `crates/storage` — Async embedded SQLite (`diesel` + `diesel-async` + `diesel_migrations` + bundled SQLite, WAL mode) persistence crate exporting `Storage` and `StorageError` for settings and conversations.
  - `crates/weights` — Weights domain crate powered by `hf-hub 1.0` (with Xet) owning the Hugging Face catalog (`CatalogWeight`), shared HF cache and GGUF downloads (`WeightStore`), loadable path descriptors (`ResolvedWeights`), and domain errors (`WeightError`).
  - `crates/inference` — Embedded in-process GGUF inference exporting `InferenceEngine`, `WeightsTarget`, `BoxFuture`, and `LlamaCppEngine` (`llama-cpp-2`).
  - `crates/api` — Thin HTTP/SSE adapter organized by real HTTP path and verb (`handlers/api/.../<verb>.rs`) for `/api/health`, `/api/chat`, `/api/settings`, `/api/conversations/*`, and `/api/weights/*`, exporting `ApiConfig`, `ApiServer`, and `StartupTask`.
  - `crates/backend` — Thin self-contained server binary mounting `crates/api`, spawning optional startup weights restore, and embedding the compiled GPUI WebAssembly bundle (`WebAssets`, `build.rs`).
  - `crates/ui` — Modular GPUI frontend exporting `LchatApp` plus `client`, `input`, and `state` modules.
  - `tests/{protocol,storage,weights,inference,api,backend,ui}` — Mirror test crates verifying each crate strictly through its public interface.
- **Commercial-safe license audit**: `deny.toml` enforces permissive + unmodified file-level `MPL-2.0` licenses (`just licenses`).

## Quick Start (`just`)

List all available recipes:
```bash
just
```

### 1. Run the self-contained web app and server
```bash
just dev
```
This builds the release GPUI WebAssembly bundle, embeds it into the server binary, and starts listening (default port `8080`, override with `LCHAT_PORT`). Open `http://127.0.0.1:8080`, switch to **Weights**, and click **Download** when you want to fetch weights.

Downloaded weights are stored in the shared Hugging Face Hub cache (`$HF_HUB_CACHE` / `$HF_HOME/hub` / `~/.cache/huggingface/hub`) automatically via `hf-hub`.

### 2. Build one standalone release binary
```bash
just build-release
```
Produces `target/release/backend` containing embedded inference and the embedded GPUI web UI.

### 3. Run the dev server or backend on a custom port
```bash
just web 9090
```
Or run `just backend 9090` to launch the backend binary without rebuilding the WASM bundle.

### 4. Run the native macOS GPUI desktop app (optional)
```bash
just desktop
```
Connects to `http://127.0.0.1:8080` by default (override with `just desktop http://127.0.0.1:9090` or `LCHAT_BACKEND`). If no backend is listening on a local `127.0.0.1` or `localhost` URL, `just desktop` builds and starts the local backend automatically and stops it when the desktop window closes.

### 5. Lint, detect dead code, test, and install Git hooks
```bash
just install-hooks   # sets git core.hooksPath to .githooks (runs `just check-all` on commit)
just lint            # runs cargo fmt --check, Clippy + dead-code checks (native + wasm32), and cargo machete
just dead-code       # runs dead-code, unused-item, and unused-dependency checks
just check-all       # runs lint, dead-code, check, licenses, and test (also aliased as `just verify`)
just web-build       # dev WASM bundle into crates/ui/dist/
just web-build-release
```

## Configuration
- `HF_HUB_CACHE` / `HF_HOME` / `HF_TOKEN` / `HF_ENDPOINT`: Standard Hugging Face Hub environment variables honored directly by `hf-hub` for cache location, authentication, and Hub endpoint.
- `LCHAT_DATA_DIR` / `--data-dir`: Directory for the local SQLite database (`lchat.db`; defaults to the platform local app data folder, such as `~/Library/Application Support/lchat`).
- `LCHAT_HOST` / `--host` and `LCHAT_PORT` / `--port`: Bind address and port (default `127.0.0.1:8080`; `just dev` defaults host to `0.0.0.0`).
