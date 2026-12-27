# lchat

Local LLM chat with GGUF inference, Hugging Face model downloads, and an embedded SvelteKit browser interface. A single Rust binary serves the app and runs inference locally.

## Features

- **Local GGUF chat**: Embedded SvelteKit UI with in-process `llama.cpp` inference, Apple Metal GPU acceleration on macOS, and one-click regeneration of the last assistant reply.
- **Hugging Face weights manager**: Search Hugging Face for GGUF models, inspect model cards, pick bit precisions (including split shards), queue resumable downloads that reuse the shared Hugging Face cache, unload active weights on demand, and configure optional idle auto-unloading in Settings.
- **Thinking mode and tool calling**: Toggle `Think` with collapsible reasoning sections, model-agnostic Jinja chat templates, and native tool calling.
- **Embedded Python sandbox**: Pure-Rust `monty` VM (no external Python install, no host file or network access) with manual `Run` on code blocks and automatic `run_python` (`Python`).
- **Web research**: On-demand DuckDuckGo search (with official Instant Answer and Wikipedia fallbacks) and cited sources in chat.
- **Local SQLite storage**: Stores conversations, drafts, settings, and active weights in one local `lchat.db` file.

## Supported & Tested Models

| Model | Coverage | Verified capabilities |
| --- | --- | --- |
| `Qwen4 35B A3B` (starter catalog: `Q4_K`, `Q8_0` 3-shard split) | Live tested | Thinking on/off, native Python tool calling |
| `Qwen3.5` (`0.8B` starter catalog: `Q4_K_M`, `Q8_0`; `4B` template) | Live tested | Thinking, native Python tool calling |
| `Muse Glimmer` | Live tested | Thinking on/off, native Python tool calling |
| `Gemma 4` | Template tested | Thinking on/off, native Python tool calling |
| `Llama 3.1` | Template tested | Chat, native Python tool calling |

Any GGUF model supported by `llama.cpp` (`v1.2.0`) can be searched and downloaded from Hugging Face in the **Weights** tab.

## Quick Start

**Prerequisites:** Python 3.11+ and Node.js with npm.

```bash
just dev              # build embedded web UI and start server on port 8080
just build-release    # build standalone binary at target/release/backend
just desktop          # open the app in your default browser
just web 9090         # run web + backend on a custom port
just backend 9090     # run backend on a custom port without rebuilding web UI
just warm-rust-cache  # prebuild Rust dependencies for faster worktree builds
```

Run `just` with no arguments to list all recipes.

## Development & Tests

```bash
just install-hooks    # install Git pre-commit hook (runs `just check-all`)
just check-all        # run lint, dead-code, check, licenses, and tests
just lint             # run cargo fmt --check, Clippy, and cargo machete
just dead-code        # check for dead code and unused dependencies
just web-routes       # run Playwright route tests against controlled API responses
just verify-browser   # run full checks plus embedded browser and launcher tests
```

For browser tests, run `just web-install` and `npx playwright install chromium` from `web/` (add `--with-deps` on Linux). Set `LCHAT_TEST_BROWSER=chrome` to use installed Google Chrome, or `LCHAT_TEST_URL` to test against a running server.

## Configuration

- `HF_HUB_CACHE` / `HF_HOME` / `HF_TOKEN` / `HF_ENDPOINT`: Standard Hugging Face Hub cache, auth, and endpoint settings honored by `hf-hub`.
- `LCHAT_DATA_DIR` / `--data-dir`: Directory for `lchat.db` (defaults to the platform app data folder, such as `~/Library/Application Support/lchat`).
- `LCHAT_HOST` / `--host` and `LCHAT_PORT` / `--port`: Server bind address and port (default `127.0.0.1:8080`; `just dev` binds `0.0.0.0`).

For crate boundaries, subsystem notes, and architecture details, see [`_ks/project/README.md`](_ks/project/README.md).

## License

`lchat` is licensed under the Apache License, Version 2.0. See [LICENSE](LICENSE) for the full text.
