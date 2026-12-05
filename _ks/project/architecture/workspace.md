# Workspace Architecture, Build, and Commands

Source of truth: `Cargo.toml`, `rust-toolchain.toml`, `deny.toml`, `justfile`.

## Workspace Layout
All `lib.rs` and `mod.rs` files are pure facades exporting only types and modules (no crate-root free functions). Implementation logic lives in private submodules, and tests live in 1:1 mirror crates under `tests/<crate>/` testing only public interfaces.

| Production crate | Responsibility | Mirror test crate |
| --- | --- | --- |
| `crates/protocol` | Wire DTOs, `<think>` parser, `garde` validators, `sse` parser (`native` + `wasm32`) | `tests/protocol` (`protocol-tests`) |
| `crates/storage` | Async SQLite (`diesel` + `diesel-async`) settings, conversations, soft deletes | `tests/storage` (`storage-tests`) |
| `crates/weights` | Hugging Face catalog (`hf-hub 1.0` + Xet) and local GGUF cache manager | `tests/weights` (`weights-tests`) |
| `crates/inference` | Embedded GGUF (`llama-cpp-2`) inference engine (`LlamaCppEngine`) | `tests/inference` (`inference-tests`) |
| `crates/api` | Pure Axum HTTP/SSE adapter wiring routes to `storage`, `weights`, and `inference` | `tests/api` (`api-tests`) |
| `crates/backend` | Self-contained server binary + embedded GPUI WASM asset server (`WebAssets`) | `tests/backend` (`backend-tests`) |
| `crates/ui` | Shared GPUI desktop (macOS) and browser (`wasm32`) frontend | `tests/ui` (`ui-tests`) |

See [`../rules/workspace-boundaries.md`](../rules/workspace-boundaries.md) for enforced dependency direction rules.

## Toolchain and Build Notes
- `rust-toolchain.toml` pins Rust `1.100.0` (matching pinned `zed-industries/zed` revision `11e4141daab052916566e2f617f128b15b5b7d1c`) with `clippy`, `rustfmt`, and the `wasm32-unknown-unknown` target.
- `justfile` unsets inherited `RUSTUP_TOOLCHAIN`, `CARGO`, `RUSTC`, and `CARGO_TARGET_DIR` so managed app instances launched from another Cargo process honor `rust-toolchain.toml` and the current worktree's `target/`.
- `Cargo.toml` sets `[profile.dev.package."*"] opt-level = 2` so pure-Rust hot dependencies (`hf-xet`, `lz4_flex`, `blake3`, `rustls`) run optimized in `just dev` and tests while workspace crates stay fast to rebuild.
- Building `crates/inference` compiles `llama.cpp` `v1.1.1` (`b12977`, commit `1579b0254527`, patched locally via `third_party/llama-cpp-sys-2` and its `llama.cpp` git submodule over `utilityai/llama-cpp-rs#1202` rev `125e89165384bdb52c1ba37aa026e9cf3410bc4d`) via `cmake` + `clang` (with Apple Metal shaders on macOS).
- `gpui_platform` disables the default `multithreaded` feature so `gpui_web` compiles on stable Rust without nightly WASM atomics.
- macOS enables `gpui_platform`'s `runtime_shaders` and `font-kit` features so `gpui_apple` compiles Metal shaders at runtime and renders text with CoreText (`AppleTextSystem`) instead of `NoopTextSystem`.
- The web bundle builds with `trunk build` from `crates/ui/` (`crates/ui/index.html`) into `crates/ui/dist/` and embeds into `crates/backend` via `crates/backend/build.rs`.

## Commercial Licensing Policy (`deny.toml`)
- `deny.toml` enforces commercial-safe licenses (permissive licenses including `CDLA-Permissive-2.0` for `webpki-root-certs`, plus unmodified file-level `MPL-2.0` used by transitive crates; blocks all GPL/AGPL/LGPL crates).
- `llama-cpp-2`, `llama-cpp-sys-2`, and `hf-hub` use permissive licenses (`MIT OR Apache-2.0` / `MIT` / `Apache-2.0`).
- Bundled UI fonts (`crates/ui/assets/fonts/IBMPlexSans-*.ttf`) use SIL OFL-1.1 with `crates/ui/assets/fonts/OFL.txt` included.

## Test and Task Commands (`justfile`)
- List recipes: `just` (`just --list`)
- Git commit hooks: `just install-hooks` (sets `core.hooksPath` to `.githooks`; `.githooks/pre-commit` runs `just check-all`)
- Lint and dead-code checks: `just lint` (`cargo fmt --all -- --check`, native + `wasm32` Clippy with `-D warnings -D dead_code -D unused -D unreachable_code`, and `cargo machete`), `just dead-code` (Clippy/dead-code checks + `cargo machete`)
- All check tasks: `just check-all` (`lint` + `dead-code` + `check` + `licenses` + `test`; aliased by `just verify`)
- Mirror tests:
  - `cargo test -p protocol-tests`
  - `cargo test -p storage-tests`
  - `cargo test -p weights-tests`
  - `cargo test -p inference-tests`
  - `cargo test -p api-tests`
  - `cargo test -p backend-tests`
  - `cargo test -p ui-tests`
- WASM compile and bundle: `just check`, `just web-build`, `just web-build-release`
- Standalone self-contained release binary: `just build-release` (`target/release/backend`)
- Managed app instance (`LCHAT_PORT` preview resource): `just dev` (builds release WASM bundle, embeds it into `backend`, serves web UI + API on `LCHAT_HOST` defaulting to `0.0.0.0`)
- Native desktop UI: `just desktop [backend_url]` (auto-starts a local `backend` on `127.0.0.1:<port>` when `/api/health` is unreachable and stops it when the desktop window closes)
- License audit: `just licenses` (`cargo deny check licenses`)
