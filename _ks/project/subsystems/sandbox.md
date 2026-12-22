# Sandbox Subsystem (`crates/sandbox`)

Source paths: `crates/sandbox/src/`.
Mirror tests: `tests/sandbox/tests/sandbox.rs`.

## Ownership and Exports
- Pure-Rust embedded Python sandbox crate backed by `monty 1.7.0` with zero external Python install, Docker, HTTP, storage, or inference coupling.
- `src/lib.rs` (facade) exports only `BoxFuture`, `MontySandbox`, `SandboxError`, `SandboxLimits`, and `SandboxRunner`.
- Internal modules: `error.rs`, `interface.rs`, `limits.rs`, `monty.rs`.

## Isolation and Resource Limits
- **Deny-by-default host isolation**: no filesystem mounts, no network sockets, no subprocesses, and no host environment access. `OsPolicy` sets `SleepMode::Zero`.
- **Declarative IO validation**: `MontySandbox::run` validates every `SandboxRunRequest` through `garde` before execution (non-blank UTF-8 code capped at `64 KiB`, optional `timeout_ms` in `100..=15_000` ms).
- **Default limits (`SandboxLimits`)**:
  - Wall-clock timeout: `5_000 ms` default, `15_000 ms` max, enforced inside `monty` (`ResourceLimits`) plus a `250 ms` outer async guard (`tokio::time::timeout`) around `spawn_blocking`.
  - Recursion depth cap: `200`.
  - Combined stdout/stderr capture cap: `32 KiB` (`BoundedOutput` clips cleanly on UTF-8 boundaries and sets `truncated = true`).
- **Status mapping**: returns `SandboxRunStatus::Completed` (with captured `stdout` and formatted non-`None` final expression `result`), `TimedOut` (`TimeoutError`), `LimitExceeded` (`MemoryError` / `RecursionError`), or `Failed` (syntax/runtime/blocked-import exceptions in `stderr`).
