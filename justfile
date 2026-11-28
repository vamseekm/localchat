# Clear inherited parent-runner toolchain/target/makeflags overrides so rust-toolchain.toml (1.100.0),
# this repo's target directory, and CMake builds work cleanly under managed app instances.
set shell := ["env", "-u", "RUSTUP_TOOLCHAIN", "-u", "CARGO", "-u", "RUSTC", "-u", "CARGO_TARGET_DIR", "-u", "MAKEFLAGS", "-u", "MFLAGS", "-u", "CARGO_MAKEFLAGS", "sh", "-eu", "-c"]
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

# Build the self-contained release server binary (embeds the GPUI WASM bundle and llama.cpp inference).
build-release: web-build-release
    cargo build -p backend --release

# Build the release GPUI web bundle and start the self-contained server using LCHAT_PORT (default 8080) and LCHAT_HOST (default 0.0.0.0).
dev: web-build-release
    LCHAT_HOST="${LCHAT_HOST:-0.0.0.0}" cargo run -p backend

# Start the self-contained local Rust server on 127.0.0.1:<port>.
backend port="8080":
    cargo run -p backend -- --port "{{port}}"

# Build the GPUI web bundle, embed it into the server binary, and serve on 127.0.0.1:<port>.
web port="8080": web-build
    cargo run -p backend -- --port "{{port}}"

# Start the native GPUI desktop window connected to the local backend.
desktop backend_url="http://127.0.0.1:8080":
    cargo run -p ui -- --backend "{{backend_url}}"
