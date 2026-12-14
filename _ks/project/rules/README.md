# `lchat` Project Rules

Repository-specific rules that extend the portable packs under `_ks/code/`:

- [`domain-naming.md`](domain-naming.md) — Canonical `lchat` `weights` terminology and allowed third-party exceptions (extends [`_ks/code/general/rules/consistent-naming.md`](../../code/general/rules/consistent-naming.md)).
- [`mirror-tests.md`](mirror-tests.md) — Strict 1:1 mirror test crates (`tests/<crate>/`) with zero exceptions and strict separation of test code and production code.
- [`workspace-boundaries.md`](workspace-boundaries.md) — Exact `lchat` crate ownership, dependency direction, mirror test crates, and HTTP handler tree (extends [`_ks/code/rust/rules/modular-architecture.md`](../../code/rust/rules/modular-architecture.md)).

## Inherited Portable Rules
- General coding rules: [`_ks/code/general/README.md`](../../code/general/README.md) (`consistent-naming`, `documentation`, `minimal-code`, `modular-architecture`, `soft-delete`).
- Rust pack rules: [`_ks/code/rust/README.md`](../../code/rust/README.md) (`documentation`, `io-validation`, `modular-architecture`).
