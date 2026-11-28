# Rust Coding Pack

Portable Rust workspace, documentation, modularity, and `garde` IO validation rules and preferences.

## Rules
- [`rules/documentation.md`](rules/documentation.md) — Rust `//!` module docs, `///` function docs with `# Errors` / `# Panics`, and `//` phase comments.
- [`rules/io-validation.md`](rules/io-validation.md) — Declarative IO validation with `garde`, centralized custom validators, Axum `ValidatedJson<T>`, and domain `.validate()` calls.
- [`rules/modular-architecture.md`](rules/modular-architecture.md) — Rust workspace crates, pure `lib.rs` / `mod.rs` facades, mirror test crates under `tests/<crate>/`, and Cargo manifest hygiene.

## Preferences
- [`preferences/README.md`](preferences/README.md) — Recorded Rust coding preferences.
