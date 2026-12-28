# localchat

**Private, offline local LLM chat app in a single Rust binary.** Run open-weights GGUF AI models on your own computer with in-process `llama.cpp` inference, Apple Silicon Metal GPU acceleration, built-in Hugging Face downloads and local GGUF linking, on-demand web search with cited sources, and an embedded Python sandbox. No Ollama, Docker, cloud account, API key, or external Python installation required.

Use `localchat` for everyday writing, trip and meal planning, private notes, verified personal finance math, offline study, or testing local GGUF models without sending your conversations to third-party servers.

![localchat desktop interface showing an everyday 4-day Lisbon trip chat with collapsible Thinking reasoning, formatted Markdown tables, message edit and fork controls, sidebar history, and the active local GGUF weights switcher](docs/localchat-chat.png)

## Features

- **Single-binary offline GGUF chat and Vision**: Embedded SvelteKit web interface compiled directly into one Rust executable with in-process `llama.cpp` inference (including `mtmd` multimodal vision projectors), Apple Silicon Metal GPU acceleration on macOS, syntax-highlighted code blocks and LaTeX math rendering (`$...$` and `$$...$$`) in replies, configurable context length (`4K` to `128K`), max output token limits, KV cache quantization (`FP16`, `Q8_0`, `Q4_0`) with Flash Attention, and graceful long-chat sliding-window trimming without altering saved history.
- **Local image and file attachments**: Attach up to 5 local images (`PNG`, `JPEG`, `WebP`, `GIF`) or code, plain text, Markdown, JSON, CSV, and PDF files per message using the composer paperclip button, drag-and-drop, or clipboard paste. Files are validated locally (`10 MB` per image with `8192 px` / `25 MP` caps and `20 MB` combined images per message; `2 MB` for text/data; `10 MB` and `200` pages for PDF), stored in SQLite, previewable as inline tiles, thumbnails, lightbox views, or expandable text panes, and data files are exposed read-only under `/attachments/` in the embedded Python sandbox.
- **Full conversation control, full-text search, and export**: Search across both conversation titles and message contents directly from the sidebar (`Filter chats...`) powered by SQLite FTS5 with highlighted snippets and click-to-jump scrolling, toggle `Think` for collapsible reasoning sections, edit any past user prompt inline (including keeping, removing, or adding attachments) to branch from an earlier point, fork a conversation from any message, regenerate the latest reply in one click, or open **Export** to preview, copy, download, or print any saved conversation as clean **Markdown (`.md`)**, print-ready **PDF (`.pdf`)**, or standalone **HTML (`.html`)** with collapsible thinking, Python run, MCP call, and cited source sections.
- **Model-agnostic chat and unified tool calling**: Renders Jinja chat templates directly from GGUF metadata for native thinking mode and multi-step tool calling (`web_search`, `run_python`, and configured local stdio MCP servers) in one shared loop across open-weights families, with automatic fallback tool prompts for templates without native tool support.
- **Local stdio MCP tool servers**: Connect local command-line Model Context Protocol (MCP) servers under **Settings -> MCP servers** (paste standard `mcpServers` JSON snippets directly into `Command` to auto-fill fields). Servers run directly without a shell inside a cleared environment with masked secrets, isolated working directories, per-server call timeouts with process-group teardown, lazy startup with idle reaping, a unified **Tools** menu in Chat, and collapsed inline call disclosures showing arguments and output. Management endpoints accept direct loopback connections only, and local MCP tools are never exposed to `/v1/chat/completions`.
- **Optional local OpenAI-compatible HTTP API**: Turn on `OpenAI-compatible API` under **Settings -> Local API** (off by default) to connect local editors, scripts, and OpenAI SDKs to `GET /v1/models`, `GET /v1/models/{id}`, and `POST /v1/chat/completions` (streaming SSE, reasoning, caller-supplied function tools, stop sequences, and deterministic seeds). Endpoints accept direct loopback connections only (`127.0.0.1`, `localhost`, `[::1]`) with strict `Host`/`Origin` checks and optional Bearer API key rotation.

### On-demand web search with citations

Toggle `Web search` inside the composer **Tools** menu when a question needs current facts. Local weights invoke `web_search` natively only when needed, searching DuckDuckGo (with official Instant Answer and Wikipedia fallbacks), reading top pages, combining results with Python calculations or local MCP tools when enabled, and listing clickable **Sources** links beneath the reply while keeping regular chats offline and single-pass.

![localchat chat showing Web search enabled with a Kyoto cherry blossom bloom guide and clickable numbered Sources citations below the reply](docs/localchat-web-search.png)

### Embedded Python sandbox for verified math and code

Toggle `Python` inside the composer **Tools** menu for automatic `run_python` execution, or click **Run** on any Python code block in a reply. Code executes inside a pure-Rust `monty` VM with no external Python install and no access to your host files or network (attached data files such as CSV and JSON are exposed read-only under `/attachments/`), so budgets, data summaries, and quick scripts return verified numbers.

![localchat chat showing the embedded Python sandbox expanded with a compound savings calculation, exact printed output, and a plain-English summary](docs/localchat-python-sandbox.png)

### Per-conversation prompts and reusable presets

Switch system prompts per conversation directly from the composer **Prompt** menu. Pick a saved preset, write a one-off custom prompt for the active chat, or manage reusable presets in Settings.

![localchat chat showing the composer Prompt popover open with reusable presets including Clear Editor, Plain Summary, Study Tutor, Travel Planner, and Custom](docs/localchat-prompts.png)

### Built-in Hugging Face and local GGUF weights manager

Open the **Weights** tab to browse and search Hugging Face for GGUF models, inspect model cards, check additive memory-fit estimates (including paired Vision projectors) against your local RAM or GPU memory, compare quantizations (including multi-shard splits and repo-scoped Vision `mmproj` sidecars via `Include Vision`), and queue resumable downloads that reuse your shared Hugging Face cache. You can also link existing local `.gguf` files, split shards, and optional local Vision `mmproj` files stored outside the cache without copying them or deleting user files on unlink, switch active weights from chat, unload weights on demand, or configure idle auto-unload.

![localchat Weights screen showing detected host memory, local GGUF linking, memory-fit indicators, active weights, live and paused downloads, and an expanded Hugging Face repository with multi-shard quantization choices](docs/localchat-weights.png)

### Local SQLite storage, context controls, local API, and clear defaults

Configure weights auto-load, idle auto-unload timers (`Off`, `5m`, `15m`, `30m`, `1h`), context length (`4K` to `128K`), max output token limits, KV cache quantization (`FP16`, `Q8_0`, `Q4_0`), default `Think`, `Web`, and `Python` toggles, default system prompt, `Temperature`, `Top-p`, reusable prompt presets, local stdio MCP tool servers, and the optional loopback-only OpenAI-compatible Local API (with optional Bearer API key generation and rotation) on one screen. Conversations, drafts, presets, MCP server configurations, and settings live in a single local `localchat.db` SQLite file on your machine.

![localchat Settings screen showing Weights idle auto-unload, Context length and KV cache quantization controls, Generation toggles and sliders, Prompt presets, and the local SQLite database path](docs/localchat-settings.png)

## Supported & Tested Models

| Model | Coverage | Verified capabilities |
| --- | --- | --- |
| `Qwen4 35B A3B` (starter catalog: `Q4_K`, `Q8_0` 3-shard split) | Live + template tested | Thinking on/off, native multi-step `web_search` + `run_python` tool calling |
| `Qwen3.5` (`0.8B` starter catalog: `Q4_K_M`, `Q8_0`; `4B` template) | Live + template tested | Thinking, native multi-step `web_search` + `run_python` tool calling |
| `Muse Glimmer` | Live + template tested | Thinking on/off, native multi-step `web_search` + `run_python` tool calling |
| `Gemma 4` | Template tested | Thinking on/off, native multi-step `web_search` + `run_python` tool calling |
| `Llama 3.1` | Template tested | Chat, native multi-step `web_search` + `run_python` tool calling |

Any GGUF model supported by `llama.cpp` (`v1.2.0`) can be searched, downloaded, linked from disk, and run locally from the **Weights** tab.

**Hardware and quantization tips:** On Apple Silicon Macs, `localchat` offloads inference to the Metal GPU automatically and falls back cleanly to CPU on other platforms. `Q4_K` and `Q4_K_M` quantizations offer a practical balance of quality and memory use, while `Q8_0` provides higher precision when you have extra unified memory or RAM. The **Weights** screen estimates memory fit against your detected RAM or GPU memory, and KV cache quantization (`Q8_0`, `Q4_0`) reduces memory use for longer context windows. Multi-shard GGUF splits are downloaded, linked, and loaded automatically.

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
just screenshots      # regenerate the six README screenshots from seeded fixtures
just verify-browser   # run full checks plus embedded browser and launcher tests
```

For browser tests and screenshots, run `just web-install` and `npx playwright install chromium` from `web/` (add `--with-deps` on Linux). Set `LOCALCHAT_TEST_BROWSER=chrome` to use installed Google Chrome, or `LOCALCHAT_TEST_URL` to test against a running server. `just screenshots` intercepts all `/api/**` routes from deterministic in-memory fixtures and never reads `localchat.db` or the live internet.

## Configuration

- `HF_HUB_CACHE` / `HF_HOME` / `HF_TOKEN` / `HF_ENDPOINT`: Standard Hugging Face Hub cache, auth, and endpoint settings honored by `hf-hub`.
- `LOCALCHAT_DATA_DIR` / `--data-dir`: Directory for `localchat.db` (defaults to the platform app data folder, such as `~/Library/Application Support/localchat`).
- `LOCALCHAT_HOST` / `--host` and `LOCALCHAT_PORT` / `--port`: Server bind address and port (default `127.0.0.1:8080`; `just dev` binds `0.0.0.0`).

For crate boundaries, subsystem notes, and architecture details, see [`_ks/project/README.md`](_ks/project/README.md).

## FAQ

**Does `localchat` require Ollama, Docker, or a cloud account?**
No. `localchat` compiles `llama.cpp` directly into a single Rust binary with an embedded web UI, so you do not need a separate model daemon, container runtime, or cloud login.

**Does `localchat` work completely offline?**
Yes. Once you download or link local GGUF weights, chat inference, thinking mode, prompt presets, and the embedded Python sandbox all run locally with no network access. Network calls happen only when you browse or download weights from Hugging Face or turn on `Web` search.

**Does the Python sandbox need a local Python install or access my files?**
No. Python snippets run inside an embedded pure-Rust `monty` VM with strict time and resource limits, no network access, and no host filesystem access. Only data files you explicitly attach to the active conversation are mounted read-only in memory under `/attachments/`.

**Where are conversations and downloaded weights stored?**
Conversations, drafts, prompt presets, and settings are stored in a single local SQLite database (`localchat.db`) inside your app data folder (configurable with `--data-dir` or `LOCALCHAT_DATA_DIR`). Downloaded GGUF weights reuse your standard Hugging Face cache (`HF_HUB_CACHE` / `HF_HOME`), and linked local `.gguf` files stay in place on disk without copying or deletion on unlink.

## License

`localchat` is licensed under the Apache License, Version 2.0. See [LICENSE](LICENSE) for the full text.
