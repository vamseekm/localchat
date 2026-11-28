# Rust IO Validation Rule

Validate all inbound IO communication payloads declaratively with `garde` instead of scattering manual field checks across handlers.

## Required Checks
- **Declare rules on shared IO DTOs**: Derive `garde::Validate` on every inbound request or IO payload struct in the shared protocol crate.
- **Centralize reusable custom validators**: Put shared custom validation helpers (such as non-blank trimmed text or finite numeric bounds) in one dedicated validation module rather than duplicating ad-hoc checks across crates.
- **Validate at the HTTP boundary via `ValidatedJson<T>`**: Use a shared Axum extractor (`ValidatedJson<T>`, or `Option<ValidatedJson<T>>` for optional bodies) in every JSON handler instead of raw `axum::Json<T>` plus manual `if` guards.
- **Reuse `.validate()` in domain entry points**: When a domain crate accepts a protocol DTO directly, call `.validate()` instead of duplicating field range checks. Keep stateful or persistence-backed checks (such as foreign-key existence or catalog membership) in the owning domain crate.
- **Keep `garde` lean and license-safe**: Enable only required `garde` features (`derive`) so protocol crates stay lightweight on both native and `wasm32-unknown-unknown` targets and pass license checks.
