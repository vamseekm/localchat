# `localchat` Project Rules

Repository-specific rules that extend the portable packs under `_ks/code/`:

- [`domain-naming.md`](domain-naming.md) — Canonical `localchat` `weights` terminology and allowed third-party exceptions (extends [`_ks/code/general/rules/consistent-naming.md`](../../code/general/rules/consistent-naming.md)).
- [`mirror-tests.md`](mirror-tests.md) — Strict 1:1 mirror test crates (`tests/<crate>/`), strict separation of test and production code, and mandatory test coverage for new features, fixes, and missing gaps.
- [`model-agnostic-inference.md`](model-agnostic-inference.md) — No hardcoded per-model fixes, prompt formats, or parsers; use maintained cross-architecture libraries and inform the user when coverage is missing.
- [`readme-maintenance.md`](readme-maintenance.md): Always keep `README.md` updated in a popular, consistent, user-focused layout with verified models and features (extends [`_ks/code/general/rules/documentation.md`](../../code/general/rules/documentation.md)).
- [`workspace-boundaries.md`](workspace-boundaries.md) — Exact `localchat` crate ownership, dependency direction, mirror test crates, and HTTP handler tree (extends [`_ks/code/rust/rules/modular-architecture.md`](../../code/rust/rules/modular-architecture.md)).

## Inherited Portable Rules
- General coding rules: [`_ks/code/general/README.md`](../../code/general/README.md) (`consistent-naming`, `documentation`, `minimal-code`, `modular-architecture`, `soft-delete`).
- Rust pack rules: [`_ks/code/rust/README.md`](../../code/rust/README.md) (`documentation`, `io-validation`, `modular-architecture`).
