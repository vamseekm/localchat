# lchat

Self-contained local LLM chat application with embedded `llama.cpp` (GGUF) and `oxinfer` (MLX) inference with Apple Metal on macOS, a Hugging Face weights downloader, and one shared GPUI frontend (native macOS desktop and embedded WebAssembly web app).

## Features
- **Self-contained binary**: Compiles `llama.cpp` (for GGUF) and `oxinfer` (for MLX safetensors) directly into the Rust binary via `crates/inference` with Metal GPU acceleration on macOS, and embeds the compiled GPUI WebAssembly bundle into the `backend` executable. No external inference server, Python runtime, or runtime asset directory is required.
- **Shared Hugging Face cache (`hf-hub 1.0` + Xet)**: Open the **Weights** page to download GGUF or MLX weights on demand — including `Qwen3.5 0.8B (GGUF)` (`Q4_K_M`, 508 MB, `unsloth/Qwen3.5-0.8B-GGUF`) and `Qwen3.5 0.8B (MLX)` (`4-bit`, 615 MB, `mlx-community/Qwen3.5-0.8B-MLX-4bit`) — into the shared Hugging Face cache (`$HF_HUB_CACHE` / `$HF_HOME/hub` / `~/.cache/huggingface/hub`), automatically reusing weights downloaded by other Hugging Face tools, with cancel, delete, and **Use in chat**.
- **Shared desktop and browser UI**: One neutral dark charcoal GPUI frontend (`crates/ui`) runs natively on macOS and in the browser via WebAssembly.
- **Modular deep-crate architecture** (crate roots export only types and modules; mirror test crates under `tests/<crate>/` testing only public interfaces):
  - `crates/protocol` — Shared wire DTOs (`WeightsFormat`, `WeightRecord`, `HealthResponse`, `StreamEvent`) and `sse` line-parsing module (`native` and `wasm32`).
  - `crates/weights` — Weights domain crate powered by `hf-hub 1.0` (with Xet) owning the Hugging Face catalog (`CatalogWeight`), shared HF cache and single/multi-file downloads (`WeightStore`), loadable path descriptors (`ResolvedWeights`), and domain errors (`WeightError`).
  - `crates/inference` — Embedded in-process inference exporting `InferenceEngine`, `WeightsTarget`, `BoxFuture`, `EngineRouter`, `LlamaCppEngine` (`llama-cpp-2` for GGUF), and `OxinferEngine` (`oxinfer` for MLX).
  - `crates/api` — Thin HTTP/SSE adapter organized by real HTTP path and verb (`handlers/api/.../<verb>.rs`) for `/api/health`, `/api/chat`, and `/api/weights/*`, exporting `ApiConfig` and `ApiServer`.
  - `crates/backend` — Thin self-contained server binary mounting `crates/api` and embedding the compiled GPUI WebAssembly bundle (`WebAssets`, `build.rs`).
  - `crates/ui` — Modular GPUI frontend exporting `LchatApp` plus `client`, `input`, and `state` modules.
  - `tests/{protocol,weights,inference,api,backend,ui}` — Mirror test crates verifying each crate strictly through its public interface.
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
Connects to `http://127.0.0.1:8080` by default (override with `just desktop http://127.0.0.1:9090` or `LCHAT_BACKEND`).

### 5. Test, type-check, and audit licenses
```bash
just verify          # runs cargo test --workspace, native + wasm32 checks, and cargo deny check licenses
just web-build       # dev WASM bundle into crates/ui/dist/
just web-build-release
```

## Configuration
- `HF_HUB_CACHE` / `HF_HOME` / `HF_TOKEN` / `HF_ENDPOINT`: Standard Hugging Face Hub environment variables honored directly by `hf-hub` for cache location, authentication, and Hub endpoint.
- `LCHAT_HOST` / `--host` and `LCHAT_PORT` / `--port`: Bind address and port (default `127.0.0.1:8080`; `just dev` defaults host to `0.0.0.0`).
