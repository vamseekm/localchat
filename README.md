# localchat

Private local LLM chat app in a single Rust binary with in-process `llama.cpp` GGUF inference, Hugging Face model downloads, web search, and an embedded Python sandbox. Run open-weights AI models offline on your own machine with no external runtime or cloud account required.

![localchat desktop interface showing local GGUF chat, thinking disclosure, formatted Markdown replies, and the workspace sidebar](docs/localchat-chat.png)

## Features

- **Single-binary local GGUF chat**: Embedded SvelteKit web interface paired with in-process `llama.cpp` inference, Apple Silicon Metal GPU acceleration on macOS, configurable context length (`4K` to `128K`), max output token limits, KV cache quantization (`FP16`, `Q8_0`, `Q4_0`) with Flash Attention, graceful long-chat sliding-window trimming without altering saved history, per-conversation system prompts and reusable prompt presets, inline editing of any past user prompt, conversation forking from any message, and one-click regeneration of the last assistant reply.
- **Hugging Face and local GGUF weights manager**: Search Hugging Face for GGUF models, inspect model cards, check memory-fit estimates against local RAM or GPU memory, choose quantizations (including multi-shard splits), queue resumable downloads that reuse your shared Hugging Face cache, link existing local `.gguf` files and split shards stored outside the cache without copying or deleting user files on unlink, unload active weights on demand, and configure idle auto-unloading in Settings.
- **Thinking mode and native tool calling**: Toggle `Think` with collapsible reasoning sections, model-agnostic Jinja chat templates, and native tool calling.
- **Embedded Python sandbox**: Pure-Rust `monty` VM with no external Python install and no host file or network access, supporting manual `Run` on Python code blocks and automatic `run_python` (`Python`) execution.
- **On-demand web research**: Toggle `Web` for DuckDuckGo search (with official Instant Answer and Wikipedia fallbacks), page reading, and cited sources in chat.
- **Local SQLite history**: Stores conversations, drafts, settings, and active weights in one local `localchat.db` database file on your machine.

## Supported & Tested Models

| Model | Coverage | Verified capabilities |
| --- | --- | --- |
| `Qwen4 35B A3B` (starter catalog: `Q4_K`, `Q8_0` 3-shard split) | Live tested | Thinking on/off, native Python tool calling |
| `Qwen3.5` (`0.8B` starter catalog: `Q4_K_M`, `Q8_0`; `4B` template) | Live tested | Thinking, native Python tool calling |
| `Muse Glimmer` | Live tested | Thinking on/off, native Python tool calling |
| `Gemma 4` | Template tested | Thinking on/off, native Python tool calling |
| `Llama 3.1` | Template tested | Chat, native Python tool calling |

Any GGUF model supported by `llama.cpp` (`v1.2.0`) can be searched, downloaded, and run locally from the **Weights** tab.

## Quick Start

**Prerequisites:** Rust (`rustup`, toolchain pinned by `rust-toolchain.toml`), `just`, Python 3.11+, Node.js with npm, and CMake/Clang (for `llama.cpp`).

```bash
git clone https://github.com/vamseekm/localchat.git
cd localchat
just desktop          # build the app, start the local server, and open your browser
```

Other run and build commands:

```bash
just dev              # build embedded web UI and start server on 0.0.0.0:8080
just build-release    # build standalone binary at target/release/localchat
just web 9090         # build embedded web UI and serve on 127.0.0.1:9090
just backend 9090     # start the local server on port 9090 without rebuilding web UI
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

For browser tests, run `just web-install` and `npx playwright install chromium` from `web/` (add `--with-deps` on Linux). Set `LOCALCHAT_TEST_BROWSER=chrome` to use installed Google Chrome, or `LOCALCHAT_TEST_URL` to test against a running server.

## Configuration

- `HF_HUB_CACHE` / `HF_HOME` / `HF_TOKEN` / `HF_ENDPOINT`: Standard Hugging Face Hub cache, auth, and endpoint settings honored by `hf-hub`.
- `LOCALCHAT_DATA_DIR` / `--data-dir`: Directory for `localchat.db` (defaults to the platform app data folder, such as `~/Library/Application Support/localchat`).
- `LOCALCHAT_HOST` / `--host` and `LOCALCHAT_PORT` / `--port`: Server bind address and port (default `127.0.0.1:8080`; `just dev` binds `0.0.0.0`).

For crate boundaries, subsystem notes, and architecture details, see [`_ks/project/README.md`](_ks/project/README.md).

## License

`localchat` is licensed under the Apache License, Version 2.0. See [LICENSE](LICENSE) for the full text.
