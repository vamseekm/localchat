# `localchat` Project Knowledge Index

Read only the topic relevant to your task, then verify against source and tests.

## Project Rules and Preferences
- [`rules/README.md`](rules/README.md) — `localchat`-specific rules extending the portable `_ks/code/` packs (canonical `weights` naming, workspace crate boundaries).
- [`preferences/README.md`](preferences/README.md): `localchat`-specific durable user preferences (quiet UI copy rule, neutral dark charcoal theme).

## Architecture
- [`architecture/workspace.md`](architecture/workspace.md) — Cargo workspace crates (`Cargo.toml`), dependency graph, Rust `1.100.0` toolchain (`rust-toolchain.toml`), Metal and SvelteKit build notes, `deny.toml` license policy, and `justfile` / test commands.

## Subsystems
- [`subsystems/protocol-and-api.md`](subsystems/protocol-and-api.md) — `crates/protocol`, `crates/api`, and `crates/backend` (shared DTOs, `garde` validation, HTTP/SSE route tree, error mapping, embedded web asset serving, mirror tests).
- [`subsystems/storage.md`](subsystems/storage.md) — `crates/storage` (Diesel Async SQLite `localchat.db`, WAL/pragmas, migrations, settings defaults, soft deletes, auto-titling, mirror tests).
- [`subsystems/weights-and-inference.md`](subsystems/weights-and-inference.md) — `crates/weights` and `crates/inference` (`hf-hub 1.0` + Xet cache/downloads, `LlamaCppEngine` GGUF via `llama.cpp v1.2.0`, Metal GPU, `<think>` handling, mirror tests).
- [`subsystems/sandbox.md`](subsystems/sandbox.md): `crates/sandbox` (pure-Rust embedded Python sandbox via `monty 1.7.0`, deny-by-default isolation, timeouts, recursion and output caps, mirror tests).
- [`subsystems/ui.md`](subsystems/ui.md) covers SvelteKit routes, shared styling, API access, and feature tests under `web/`.

## Runtime Flows
- [`flows/chat-streaming.md`](flows/chat-streaming.md) — Chat turn lifecycle, `Think` toggle persistence, `<think>` parsing, SSE streaming, cancellation, and partial-reply persistence.
- [`flows/weights-lifecycle.md`](flows/weights-lifecycle.md) — Weight download, HF cache reuse, active polling, cancel/delete, active weight load, and startup auto-restore.

## References
- [`references/ui-guide.md`](references/ui-guide.md): Quiet UI copy guideline, neutral dark charcoal design system (`web/src/app.css`), screen patterns (`web/src/routes/`), thinking disclosure pattern, and keyboard/interaction behavior.
