# Workspace Architecture, Build, and Commands

Source of truth: `Cargo.toml`, `rust-toolchain.toml`, `deny.toml`, `justfile`.

## Workspace Layout
All `lib.rs` and `mod.rs` files are pure facades exporting only types and modules (no crate-root free functions). Implementation logic lives in private submodules, and tests live in 1:1 mirror crates under `tests/<crate>/` testing only public interfaces.

| Production crate | Responsibility | Mirror test crate |
| --- | --- | --- |
| `crates/protocol` | Wire DTOs, `<think>` parser, `garde` validators, `sse` parser (`native` + `wasm32`) | `tests/protocol` (`protocol-tests`) |
| `crates/attachments` | Local file validation, UTF-8/PDF text extraction (`pdf-extract`), prompt injection, and `/attachments` sandbox projection | `tests/attachments` (`attachments-tests`) |
| `crates/storage` | Async SQLite (`diesel` + `diesel-async`) settings, conversations, attachments, soft deletes | `tests/storage` (`storage-tests`) |
| `crates/weights` | Hugging Face catalog (`hf-hub 1.0` + Xet) and local GGUF cache manager | `tests/weights` (`weights-tests`) |
| `crates/inference` | Embedded GGUF (`llama-cpp-2`) inference engine (`LlamaCppEngine`) | `tests/inference` (`inference-tests`) |
| `crates/research` | DuckDuckGo web search and SSRF-guarded page reading | `tests/research` (`research-tests`) |
| `crates/tools` | Reusable `Tool` trait, `ToolContext`, bounded native multi-step `ToolRegistry`, `WebSearchTool`, and `PythonTool` | `tests/tools` (`tools-tests`) |
| `crates/sandbox` | Pure-Rust embedded Python sandbox (`monty 1.7.0`) | `tests/sandbox` (`sandbox-tests`) |
| `crates/api` | Pure Axum HTTP/SSE adapter wiring routes to `attachments`, `storage`, `weights`, `inference`, `tools`, and `sandbox` | `tests/api` (`api-tests`) |
| `crates/backend` | Self-contained `localchat` server binary + embedded static web assets (`WebAssets`) | `tests/backend` (`backend-tests`) |
| `web/` | SvelteKit browser application | `web/tests/` |

See [`../rules/workspace-boundaries.md`](../rules/workspace-boundaries.md) for enforced dependency direction rules.

## Toolchain and Build Notes
- `rust-toolchain.toml` pins Rust 1.100.0 with Clippy and rustfmt.
- `justfile` clears inherited toolchain overrides and selects the worktree's `target/` for builds and app launches. Set `KODSWARM_CARGO_TARGET_DIR` to select a different target for that worktree.
- `scripts/build-cache.py` uses Python 3.11 or later. Before every Cargo invocation (including when `KODSWARM_SKIP_CARGO_TARGET_SEED=1`), it initializes any uninitialized or incomplete Git submodules (including checkouts that stopped after creating `.git` without checking out files) under a worktree-local lock so fresh clones and worktrees build without manual submodule setup. A successful build adds compiled library units from external dependencies to a seed under `${KODSWARM_DATA_DIR:-~/.kodswarm}/cargo-seeds`, keyed by repository and Rust version. A cold target gets a private copy. Local crates and packages with build script output stay local because their files can contain absolute paths. macOS uses file clones when available. The compiler uses `sccache` when installed.
- `just warm-rust-cache` builds the backend and fills the seed. Set `KODSWARM_CARGO_SEED_TARGET_DIR` to select a seed location, `KODSWARM_SKIP_CARGO_TARGET_SEED=1` to skip seed reads and writes, or `KODSWARM_USE_SCCACHE=0` to disable the compiler cache. `python3 tests/build_cache.py` checks reuse, worktree isolation, and automatic submodule initialization.
- `Cargo.toml` sets `[profile.dev.package."*"] opt-level = 2` so pure-Rust hot dependencies (`hf-xet`, `lz4_flex`, `blake3`, `rustls`) run optimized in `just dev` and tests while workspace crates stay fast to rebuild.
- Building `crates/inference` compiles `llama.cpp` `v1.2.0` (`b13368`, commit `7b923e60af99`, patched locally via `third_party/llama-cpp-sys-2` and its `llama.cpp` git submodule over `utilityai/llama-cpp-rs#1202` rev `125e89165384bdb52c1ba37aa026e9cf3410bc4d`) via `cmake` + `clang` (with Apple Metal shaders on macOS). `third_party/llama-cpp-sys-2/build.rs` fails fast with an actionable message if `llama.cpp/include/llama.h` is missing during direct `cargo` builds.
- The static SvelteKit adapter writes `web/build/`. The backend build script reads its files and generates the embedded asset table.

## Commercial Licensing Policy (`deny.toml`)
- `deny.toml` enforces commercial-safe licenses (permissive licenses including `CDLA-Permissive-2.0` for `webpki-root-certs`, `Python-2.0.1`, `BlueOak-1.0.0`, and `Unicode-DFS-2016` for `monty`, plus unmodified file-level `MPL-2.0` used by transitive crates; blocks all GPL/AGPL/LGPL crates).
- `llama-cpp-2`, `llama-cpp-sys-2`, and `hf-hub` use permissive licenses (`MIT OR Apache-2.0` / `MIT` / `Apache-2.0`).
- Bundled UI fonts (`web/static/fonts/IBMPlexSans-*.ttf`) use SIL OFL-1.1 with `web/static/fonts/OFL.txt` included.

## Test and Task Commands (`justfile`)
- List recipes: `just` (`just --list`)
- Git commit hooks: `just install-hooks` (sets `core.hooksPath` to `.githooks`; `.githooks/pre-commit` runs `just check-all`)
- Lint and dead-code checks: `just lint` (`cargo fmt --all -- --check`, workspace Clippy with `-D warnings -D dead_code -D unused -D unreachable_code`, and `cargo machete`), `just dead-code` (Clippy/dead-code checks + `cargo machete`)
- All check tasks: `just check-all` (`lint` + `dead-code` + `check` + `licenses` + `test`; aliased by `just verify`)
- Browser-enabled checks: `just verify-browser` runs the full checks, `just web-routes`, and `just web-routes-embedded`. See [Development & Tests](../../../README.md#development--tests).
- Seeded README screenshots: `just screenshots` runs `web/scripts/capture-screenshots.mjs` with in-memory `/api/**` fixtures (`web/scripts/screenshot-fixtures.mjs`, tested by `web/tests/screenshots/fixtures.test.js`) to regenerate the six `docs/localchat-*.png` files without touching `localchat.db` or external networks.
- Mirror tests:
  - `cargo test -p protocol-tests`
  - `cargo test -p attachments-tests`
  - `cargo test -p storage-tests`
  - `cargo test -p weights-tests`
  - `cargo test -p inference-tests`
  - `cargo test -p research-tests`
  - `cargo test -p tools-tests`
  - `cargo test -p sandbox-tests`
  - `cargo test -p api-tests`
  - `cargo test -p backend-tests`
  - `just web-test`
- Browser checks and static build: `just check`, `just web-build`, `just web-build-release`
- Standalone self-contained release binary: `just build-release` (`target/release/localchat`)
- Managed app instance (`LOCALCHAT_PORT` preview resource): `just dev` (builds SvelteKit app, embeds it into `localchat`, serves web UI + API on `LOCALCHAT_HOST` defaulting to `0.0.0.0`)
- Browser launcher: `just desktop [backend_url]` opens the default browser and supervises any local backend it starts. On exit it sends SIGINT to that process and allows up to two seconds for shutdown.
- License audit: `just licenses` (`cargo deny check licenses`)
