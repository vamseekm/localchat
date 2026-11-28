# lchat

Minimal local LLM chat app with one shared GPUI frontend (native macOS desktop and WebAssembly browser) and a loopback Rust backend (`127.0.0.1`).

## Features
- Model-agnostic: pass any local `.gguf` model path at startup (`--model`).
- Neutral dark theme across native desktop and web.
- One local Rust server (`crates/backend`) supervises `llama-server`, streams tokens via SSE (`/api/chat`), checks readiness (`/api/health`), and serves the gzip-compressed GPUI WebAssembly build at `/`.
- Commercial-safe license check via `deny.toml` (`cargo deny check licenses`).

## Quick Start (`just`)

List all tasks:
```bash
just
```

### 1. Build the GPUI web app and run the local backend
```bash
just web /path/to/your-model.gguf
```
Then open `http://127.0.0.1:8080` in your browser. (Pass a second argument for a custom port, e.g. `just web /path/to/your-model.gguf 9090`.)

### 2. Run the native GPUI desktop app (optional, connects to the same backend)
```bash
just desktop
```

### 3. Build, test, and audit licenses
```bash
just verify          # runs test + check (native & wasm32) + licenses
just dev             # managed app-instance command (uses LCHAT_PORT, optional LCHAT_MODEL)
just web-build       # dev WASM bundle into crates/ui/dist/
just web-build-release
just backend /path/to/your-model.gguf
```
