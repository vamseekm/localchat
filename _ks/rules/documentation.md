# Documentation Maintenance Rule

Keep `README.md` and in-code function doc comments accurate and up to date with every change.

## Required Checks
- **Crate and module root doc comments**: Start every `lib.rs` and `mod.rs` under `crates/` with inner Rust doc comments (`//!`) explaining what the crate or module owns, its boundary, and its exports.
- **Function doc comments**: Document every function and method across `crates/` with Rust doc comments (`///`) explaining what it does, important behavior or invariants, and any error conditions, failure modes, or panics (using `# Errors` / `# Panics` sections where applicable).
- **Inline phase comments for multi-step functions**: Inside non-trivial or multi-step functions (roughly 20+ lines or any function combining distinct phases such as validation, persistence, concurrency/locking, streaming, or UI section assembly), place concise `//` comments above each logical phase explaining what that phase does and why it happens in that order or constraint. Keep comments decision- and phase-focused; do not narrate obvious single-line assignments or short trivial helpers.
- **Consistent terminology**: Keep all doc comments, inline comments, and Markdown documentation aligned with the repository's canonical domain naming (see `_ks/rules/consistent-naming.md`).
- **Root README**: Update `README.md` in the same change whenever crates, module boundaries, CLI flags, environment variables, runtime dependencies, `just` recipes, or major UI workflows change.
- Keep `README.md` concise, practical, and aligned with `_ks/docs/architecture.md` and `_ks/docs/ui-guide.md`.
