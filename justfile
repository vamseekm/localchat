# Clear inherited parent-runner toolchain/target/makeflags overrides so rust-toolchain.toml (1.100.0),
# this repo's target directory, and CMake builds work cleanly under managed app instances.
set shell := ["env", "-u", "RUSTUP_TOOLCHAIN", "-u", "CARGO", "-u", "RUSTC", "-u", "MAKEFLAGS", "-u", "MFLAGS", "-u", "CARGO_MAKEFLAGS", "sh", "-eu", "-c"]
export PATH := env("HOME") + "/.cargo/bin:/opt/homebrew/opt/rustup/bin:/usr/local/opt/rustup/bin:/opt/homebrew/bin:" + env("PATH")
export CARGO_TARGET_DIR := absolute_path(env("KODSWARM_CARGO_TARGET_DIR", justfile_directory() / "target"))

# List available tasks.
default:
    @just --list

# Build the backend and add its compiled dependencies to the shared seed.
warm-rust-cache:
    python3 scripts/build-cache.py cargo build -p backend

# Run all workspace unit and integration tests.
test: web-test
    python3 scripts/build-cache.py cargo test --workspace
    python3 tests/build_cache.py

# Check Rust formatting without modifying files.
fmt-check:
    cargo fmt --all -- --check

# Detect dead code, unused items, and unused dependencies.
dead-code:
    python3 scripts/build-cache.py cargo clippy --workspace --all-targets -- -D warnings -D dead_code -D unused -D unreachable_code
    cargo machete

# Check formatting, Clippy lints, dead code, and unused dependencies.
lint: fmt-check dead-code

# Activate the repository's tracked Git hooks in .githooks/.
install-hooks:
    chmod +x .githooks/pre-commit
    git config core.hooksPath .githooks

# Type-check the Rust workspace and SvelteKit app.
check: web-check
    python3 scripts/build-cache.py cargo check --workspace

# Audit Cargo.lock licenses against deny.toml.
licenses:
    cargo deny check licenses

# Run all check tasks (formatting, lint, dead-code, type-check, license audit, and tests).
check-all: lint check licenses test

# Alias for check-all.
verify: check-all

# Run the full checks and the browser route tests.
verify-browser: check-all web-routes web-routes-embedded

# Run the route tests with a disposable database and the embedded server.
web-routes-embedded:
    LCHAT_TEST_ISOLATED_BACKEND=1 python3 tests/backend/tests/desktop.py

# Run the route tests with Playwright.
web-routes: web-install
    cd web && npm run test:routes

# Install the exact dependencies in the web lockfile.
web-install:
    cd web && npm ci --no-audit --no-fund

web-check: web-install
    cd web && npm run check

web-test: web-install
    cd web && npm test

# Build the browser app for embedding in the Rust executable.
web-build: web-install
    cd web && npm run build
    test -s web/build/index.html

alias web-build-release := web-build

build-release: web-build
    python3 scripts/build-cache.py cargo build -p backend --release

dev: web-build
    python3 scripts/build-cache.py cargo build -p backend
    LCHAT_HOST="${LCHAT_HOST:-0.0.0.0}" "$CARGO_TARGET_DIR/debug/backend"

# Start the self-contained local Rust server on 127.0.0.1:<port>.
[positional-arguments]
backend port=env("LCHAT_PORT", "8080"):
    python3 scripts/build-cache.py cargo build -p backend
    "$CARGO_TARGET_DIR/debug/backend" --port "$1"

# Build the web bundle, embed it into the server binary, and serve on 127.0.0.1:<port>.
[positional-arguments]
web port=env("LCHAT_PORT", "8080"): web-build
    just backend "$1"

# Open the web app and supervise a local server when needed.
[positional-arguments]
desktop backend_url="":
    #!/usr/bin/env sh
    set -eu
    unset RUSTUP_TOOLCHAIN CARGO RUSTC MAKEFLAGS MFLAGS CARGO_MAKEFLAGS
    url="${1:-http://127.0.0.1:${LCHAT_PORT:-8080}}"
    base="${url%/}"
    backend_pid=""

    cleanup() {
        if [ -n "$backend_pid" ] && kill -0 "$backend_pid" 2>/dev/null; then
            kill -INT "$backend_pid" 2>/dev/null || true
            i=0
            while [ "$i" -lt 20 ] && kill -0 "$backend_pid" 2>/dev/null; do
                sleep 0.1
                i=$((i + 1))
            done
            kill -9 "$backend_pid" 2>/dev/null || true
            wait "$backend_pid" 2>/dev/null || true
        fi
    }
    trap cleanup EXIT
    trap 'exit 130' INT
    trap 'exit 143' TERM

    if ! curl -fsS --max-time 1 "$base/api/health" >/dev/null 2>&1; then
        case "$base" in
            http://127.0.0.1:*|http://localhost:*)
                port="${base##*:}"
                if [ ! -f third_party/llama-cpp-sys-2/llama.cpp/include/llama.h ]; then
                    git submodule update --init --depth 1 third_party/llama-cpp-sys-2/llama.cpp
                fi
                just web-build
                python3 scripts/build-cache.py cargo build -p backend
                "$CARGO_TARGET_DIR/debug/backend" --host 127.0.0.1 --port "$port" &
                backend_pid=$!
                i=0
                while ! curl -fsS --max-time 1 "$base/api/health" >/dev/null 2>&1; do
                    if ! kill -0 "$backend_pid" 2>/dev/null; then
                        echo "local backend exited before becoming ready" >&2
                        exit 1
                    fi
                    if [ "$i" -ge 150 ]; then
                        echo "timed out waiting for local backend at $base" >&2
                        exit 1
                    fi
                    sleep 0.1
                    i=$((i + 1))
                done
                ;;
            *) echo "Cannot reach the server at $base" >&2; exit 1 ;;
        esac
    fi

    if ! curl -fsS --max-time 5 "$base/" -o /dev/null; then
        echo "Cannot open the web app at $base. Start the server with just web." >&2
        exit 1
    fi
    case "$(uname -s)" in
        Darwin) open "$url" ;;
        *) xdg-open "$url" ;;
    esac
    if [ -n "$backend_pid" ]; then
        wait "$backend_pid"
    fi
