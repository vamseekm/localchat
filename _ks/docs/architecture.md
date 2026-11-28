# Architecture & Runtime Flow

## Workspace Ownership
- `crates/protocol/src/lib.rs` — Shared wire types (`Role`, `ChatMessage`, `ChatRequest`, `HealthResponse`, `StreamEvent`) and SSE parsers (`encode_sse_event`, `decode_sse_data_line`, `parse_openai_sse_line`). Compiled for both native and `wasm32-unknown-unknown`.
- `crates/backend/src/lib.rs`, `crates/backend/src/runner.rs`, `crates/backend/src/main.rs` — Loopback (`127.0.0.1`) Axum HTTP server.
  - Supervises a child `llama-server` process (`LlamaServerGuard`) on a free loopback port with the user-supplied `--model <path>.gguf` (or forwards to `--upstream-url`). Terminates the child on shutdown/drop (`kill_on_drop(true)` + `start_kill()`).
  - `GET /api/health` checks upstream `/health` and returns `HealthResponse` (`ready`, `model_name`, `error`).
  - `POST /api/chat` rejects empty messages (`400 Bad Request`), streams OpenAI-compatible SSE from `<upstream>/v1/chat/completions`, translates each chunk into `StreamEvent` SSE frames, and aborts the upstream request when the client disconnects.
  - Serves the compiled GPUI WebAssembly bundle (`crates/ui/dist` by default) at `/` with gzip compression on static assets (keeping `/api/chat` SSE uncompressed). Omits `COOP`/`COEP` headers because `single_threaded_web()` does not use `SharedArrayBuffer` and omitting `COEP: require-corp` allows embedding inside preview iframes.
- `crates/ui/` — Shared GPUI frontend compiled for both native macOS and browser WebAssembly (`wasm32-unknown-unknown`):
  - `src/main.rs`: Uses `gpui_platform::application()` on native and `gpui_platform::single_threaded_web()` with `gpui_platform::web_init()` on `wasm32`. Registers bundled SIL OFL-1.1 IBM Plex Sans fonts (`assets/fonts/`) on `wasm32`.
  - `src/state.rs`: Target-independent chat state machine (`ChatState`, `ConnectionState`).
  - `src/client.rs`: Cross-target SSE streaming client (`reqwest` on a 2-thread Tokio runtime for native; `web-sys` `fetch` + `ReadableStream` + `AbortController` for `wasm32`) sharing `SseChunkParser`.
  - `src/input.rs`: Minimal `EntityInputHandler` prompt input (`PromptInput`) supporting typing, cursor movement, selection, clipboard, and `Enter` submit.
  - `src/view.rs`: Option A neutral dark chat view (`ChatView`).

## Toolchain & Build Notes
- `rust-toolchain.toml` pins Rust `1.100.0` (matching pinned `zed-industries/zed` revision `11e4141daab052916566e2f617f128b15b5b7d1c`) with `wasm32-unknown-unknown`. `justfile` unsets inherited `RUSTUP_TOOLCHAIN`, `CARGO`, `RUSTC`, and `CARGO_TARGET_DIR` so managed app instances launched from another Cargo process still honor `rust-toolchain.toml` and this worktree's `target/`.
- `gpui_platform` disables default `multithreaded` feature so `gpui_web` builds on stable Rust without nightly WASM atomics.
- macOS enables `gpui_platform`'s `runtime_shaders` feature so `gpui_apple` compiles Metal shaders at runtime without requiring Xcode's offline `metal` CLI toolchain.
- Web bundle is built with `trunk build` from `crates/ui/` (`crates/ui/index.html`) into `crates/ui/dist/`.

## Licensing Policy
- `deny.toml` enforces commercial-safe licenses (permissive licenses plus unmodified file-level `MPL-2.0` used by transitive crates `cbindgen`, `dwrote`, and `option-ext`; blocks all GPL/AGPL/LGPL crates from Zed's monorepo).
- Embedded fonts (`crates/ui/assets/fonts/IBMPlexSans-*.ttf`) are SIL OFL-1.1 with `crates/ui/assets/fonts/OFL.txt` included.

## Test & Task Commands (`justfile`)
- List recipes: `just` (`just --list`)
- Full verification (`test` + `check` + `licenses`): `just verify`
- Protocol unit tests: `cargo test -p protocol`
- Backend HTTP/SSE/cancellation/header integration tests: `cargo test -p backend`
- UI state and SSE chunk parser unit tests: `cargo test -p ui`
- WASM compile & bundle: `just check` / `just web-build` / `just web-build-release`
- Run managed app instance (`LCHAT_PORT` preview resource): `just dev` (builds WASM bundle and serves web UI + API on `LCHAT_HOST` defaulting to `0.0.0.0` for loopback/Tailscale access while keeping `llama-server` on `127.0.0.1`; supervises `llama-server` when `LCHAT_MODEL` is set, or stays live reporting unconfigured model status)
- Run backend + web UI: `just web /path/to/model.gguf [port]` (or `just backend /path/to/model.gguf [port]`)
- Run native desktop UI: `just desktop [backend_url]`
- License audit: `just licenses` (`cargo deny check licenses`)
