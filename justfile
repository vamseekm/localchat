# Clear inherited parent-runner toolchain/target overrides so rust-toolchain.toml (1.100.0)
# and this repo's target directory always take effect under managed app instances.
set shell := ["env", "-u", "RUSTUP_TOOLCHAIN", "-u", "CARGO", "-u", "RUSTC", "-u", "CARGO_TARGET_DIR", "sh", "-eu", "-c"]
export PATH := env("HOME") + "/.cargo/bin:/opt/homebrew/opt/rustup/bin:/usr/local/opt/rustup/bin:/opt/homebrew/bin:" + env("PATH")

# List available tasks.
default:
    @just --list

# Run all workspace unit and integration tests.
test:
    cargo test --workspace

# Type-check native workspace crates and the browser WASM UI target.
check:
    cargo check --workspace
    cargo check -p ui --target wasm32-unknown-unknown

# Audit Cargo.lock licenses against deny.toml.
licenses:
    cargo deny check licenses

# Run tests, native/WASM checks, and license audit.
verify: test check licenses

# Build the GPUI WebAssembly bundle into crates/ui/dist/.
web-build:
    cd crates/ui && trunk build --no-sri --public-url ./

# Build an optimized release GPUI WebAssembly bundle into crates/ui/dist/.
web-build-release:
    cd crates/ui && trunk build --release --no-sri --public-url ./

# Build the release GPUI web bundle and start the server using LCHAT_PORT (default 8080) and LCHAT_HOST (default 0.0.0.0).
dev: web-build-release
    LCHAT_HOST="${LCHAT_HOST:-0.0.0.0}" cargo run -p backend

# Start the local Rust backend supervising llama-server for a local GGUF model.
backend model port="8080":
    cargo run -p backend -- --model "{{model}}" --port "{{port}}"

# Build the GPUI web bundle and serve both API and web UI on 127.0.0.1:<port>.
web model port="8080": web-build
    cargo run -p backend -- --model "{{model}}" --port "{{port}}"

# Start the native GPUI desktop window connected to the local backend.
desktop backend_url="http://127.0.0.1:8080":
    cargo run -p ui -- --backend "{{backend_url}}"
