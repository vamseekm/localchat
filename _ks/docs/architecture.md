# Architecture & Runtime Flow

## Workspace Ownership
All `lib.rs` and `mod.rs` files are pure facades exporting only types and modules (no crate-root free functions); implementation logic lives in private submodules, and tests live in 1:1 mirror crates under `tests/<crate>/` testing only public interfaces.

- `crates/protocol/` (`lib.rs` facade; `chat.rs`, `weights.rs`, `pub mod sse`) — Shared wire types (`Role`, `ChatMessage`, `ChatRequest`, `EngineStatus`, `HealthResponse`, `StreamEvent`, `WeightsFormat`, `WeightDownloadState`, `WeightRecord`, `WeightsResponse`) and SSE parser module (`protocol::sse`). Compiled for both native and `wasm32-unknown-unknown`.
- `crates/weights/` (`lib.rs` facade; `catalog.rs`, `error.rs`, `resolved.rs`, `download_job.rs`, `progress.rs`, `downloader.rs`, `store.rs`) — Domain crate for local GGUF and MLX weights powered by `hf-hub 1.0` (with Xet chunk-deduplicated transfers) exporting `CatalogWeight`, `ResolvedWeights`, `WeightError`, and `WeightStore` (zero HTTP server coupling):
  - Uses the shared Hugging Face Hub cache (`HF_HUB_CACHE` / `$HF_HOME/hub` / `~/.cache/huggingface/hub`) via `WeightStore::default()`, supports both single-file GGUF and multi-file MLX checkpoints, reuses pre-existing cached snapshots without network calls, streams live cumulative Xet/HTTP download progress, removes `.incomplete` files on cancel/startup, and removes snapshot pointers + unreferenced blobs on delete.
- `crates/inference/` (`lib.rs` facade; `interface.rs`, `llama_cpp.rs`, `oxinfer.rs`, `router.rs`, `prompt.rs`, `utf8.rs`) — Deep embedded in-process inference crate exporting `InferenceEngine`, `WeightsTarget`, `BoxFuture`, `EngineRouter`, `LlamaCppEngine`, and `OxinferEngine`:
  - `LlamaCppEngine` (`llama-cpp-2` `0.1.161`, Apple `metal` on macOS, native `qwen35`) runs GGUF weights with full Metal GPU offload, GGUF chat templates (ChatML fallback), and UTF-8-safe streaming with disconnect cancellation.
  - `OxinferEngine` (`oxinfer` `0.0.24`, pure Rust, `gpu` feature with runtime Metal kernels on macOS) runs MLX safetensors checkpoints (`config.json`, `tokenizer.json`, `model.safetensors`), streaming tokens with `Flow::Stop` cancellation and KV prefix reuse across turns.
  - `EngineRouter` dispatches `WeightsFormat::Gguf` to `LlamaCppEngine` and `WeightsFormat::Mlx` to `OxinferEngine`, unloading the inactive backend on every switch to free unified memory.
- `crates/api/` (`lib.rs` facade; `config.rs`, `state.rs`, `http_error.rs`, `server.rs`, `handlers/`) — Pure HTTP/SSE adapter crate exporting `ApiConfig` and `ApiServer` (no `reqwest`, `dirs`, `anyhow`, or `tokio` dependencies):
  - `src/config.rs`, `src/state.rs`, `src/http_error.rs`, `src/server.rs` (private): minimal `ApiConfig` (`with_weights`, `with_engine`), shared `AppState`, `WeightError` HTTP status mapping, and synchronous `ApiServer::build` route wiring.
  - `src/handlers/` (private; HTTP path + verb tree mirroring real routes 1:1):
    - `api/health/get.rs`: `GET /api/health`
    - `api/chat/post.rs`: `POST /api/chat` (in-process `InferenceEngine` streaming, SSE framing, disconnect cancellation)
    - `api/weights/get.rs`: `GET /api/weights`
    - `api/weights/_id/delete.rs`: `DELETE /api/weights/{id}`
    - `api/weights/_id/download/post.rs`: `POST /api/weights/{id}/download`
    - `api/weights/_id/cancel/post.rs`: `POST /api/weights/{id}/cancel`
    - `api/weights/_id/load/post.rs`: `POST /api/weights/{id}/load`
- `crates/backend/` (`lib.rs` facade; `web_assets.rs`, `main.rs`, `build.rs`) — Thin self-contained server binary exporting only `WebAssets`:
  - `build.rs` embeds all compiled GPUI WebAssembly assets from `crates/ui/dist` into `$OUT_DIR/embedded_web.rs` whenever `crates/ui/dist/index.html` exists (emitting an empty table before `just web-build` so clean checkouts compile and test cleanly).
  - `WebAssets::attach` serves compiled-in embedded assets with gzip compression (keeping `/api/chat` SSE uncompressed), SPA fallback, and without `COOP`/`COEP` headers for iframe previews.
- `crates/ui/` (`lib.rs` facade exporting `LchatApp` + `client`, `input`, `state`; `app.rs`, `main.rs`, `theme.rs`, `views/{mod,shell,topbar,chat,weights}.rs`) — Shared GPUI frontend compiled for both native macOS and browser WebAssembly (`wasm32-unknown-unknown`):
  - `src/app.rs` & `src/main.rs`: Uses `gpui_platform::application()` on native and `gpui_platform::single_threaded_web()` with `gpui_platform::web_init()` on `wasm32`. Registers bundled SIL OFL-1.1 IBM Plex Sans fonts (`assets/fonts/`) on `wasm32`.
  - `src/state.rs`: Target-independent chat and weights state (`ActivePage`, `ChatState`, `ConnectionState`, `WeightsState`, byte/speed/progress formatters).
  - `src/client/` (`mod.rs` facade; `sse.rs`, `native.rs`, `wasm.rs`): Cross-target HTTP JSON and SSE streaming client (`reqwest` on a 2-thread Tokio runtime for native; `web-sys` `fetch` + `ReadableStream` + `AbortController` for `wasm32`) sharing `SseChunkParser`.
  - `src/input.rs`: Minimal `EntityInputHandler` prompt input (`PromptInput`) supporting typing, cursor movement, selection, clipboard, and `Enter` submit.
  - `src/views/` (`mod.rs` facade; `shell.rs`, `topbar.rs`, `chat.rs`, `weights.rs`): Deep GPUI view module exporting only `ChatView`, rendering Option A top-bar `Chat | Weights` navigation, chat view, and single-column Hugging Face Weights download page (polling `GET /api/weights` only while a download is active).
- `tests/{protocol,weights,inference,api,backend,ui}/` — Mirror test crates (`protocol-tests`, `weights-tests`, `inference-tests`, `api-tests`, `backend-tests`, `ui-tests`) testing each crate strictly through its public interface.

## Toolchain & Build Notes
- `rust-toolchain.toml` pins Rust `1.100.0` (matching pinned `zed-industries/zed` revision `11e4141daab052916566e2f617f128b15b5b7d1c`) with `wasm32-unknown-unknown`. `justfile` unsets inherited `RUSTUP_TOOLCHAIN`, `CARGO`, `RUSTC`, and `CARGO_TARGET_DIR` so managed app instances launched from another Cargo process still honor `rust-toolchain.toml` and this worktree's `target/`.
- Building `crates/inference` compiles vendored `llama.cpp` via `cmake` + `clang` (with Apple Metal shaders on macOS).
- `gpui_platform` disables default `multithreaded` feature so `gpui_web` builds on stable Rust without nightly WASM atomics.
- macOS enables `gpui_platform`'s `runtime_shaders` feature so `gpui_apple` compiles Metal shaders at runtime.
- Web bundle is built with `trunk build` from `crates/ui/` (`crates/ui/index.html`) into `crates/ui/dist/` and embedded into `crates/backend` during build.

## Licensing Policy
- `deny.toml` enforces commercial-safe licenses (permissive licenses including `CDLA-Permissive-2.0` for `webpki-root-certs` plus unmodified file-level `MPL-2.0` used by transitive crates; blocks all GPL/AGPL/LGPL crates). `llama-cpp-2`, `llama-cpp-sys-2`, `oxinfer`, and `hf-hub` are permissive (`MIT OR Apache-2.0` / `MIT` / `Apache-2.0`).
- Embedded fonts (`crates/ui/assets/fonts/IBMPlexSans-*.ttf`) are SIL OFL-1.1 with `crates/ui/assets/fonts/OFL.txt` included.

## Test & Task Commands (`justfile`)
- List recipes: `just` (`just --list`)
- Full verification (`test` + `check` + `licenses`): `just verify`
- Protocol mirror tests: `cargo test -p protocol-tests`
- Weights mirror tests: `cargo test -p weights-tests`
- Inference mirror tests: `cargo test -p inference-tests`
- API mirror tests: `cargo test -p api-tests`
- Backend mirror tests: `cargo test -p backend-tests`
- UI mirror tests: `cargo test -p ui-tests`
- WASM compile & bundle: `just check` / `just web-build` / `just web-build-release`
- Standalone self-contained release binary: `just build-release` (`target/release/backend`)
- Run managed app instance (`LCHAT_PORT` preview resource): `just dev` (builds release WASM bundle, embeds it into `backend`, and serves web UI + API on `LCHAT_HOST` defaulting to `0.0.0.0`)
- Run native desktop UI: `just desktop [backend_url]`
- License audit: `just licenses` (`cargo deny check licenses`)
