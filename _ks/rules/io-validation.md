# IO Validation Rule

Validate all IO communication payloads declaratively with `garde` instead of scattering manual validation checks across handlers.

## Required Checks
- **Declare rules on shared IO DTOs**: Derive `garde::Validate` on every inbound request or IO payload struct in `crates/protocol` (such as `ChatRequest`, `ChatMessage`, `SettingsPatch`, `CreateConversationRequest`, `UpdateConversationRequest`, and `SendConversationMessageRequest`).
- **Centralize reusable custom validators**: Place shared custom validation helpers (such as non-blank trimmed text or finite numeric bounds) in `crates/protocol/src/validate.rs` rather than duplicating ad-hoc checks across crates.
- **Validate at the HTTP boundary via `ValidatedJson<T>`**: Use `ValidatedJson<T>` (or `Option<ValidatedJson<T>>` for optional bodies) in every `crates/api` JSON handler instead of raw `axum::Json<T>` plus manual `if` guards.
- **Reuse the same validation in domain entry points**: When a domain crate (such as `crates/storage`) accepts a `protocol` DTO directly, call `.validate()` rather than duplicating field range checks. Keep stateful or persistence-backed checks (such as foreign-key existence or catalog membership) in the owning domain crate.
- **Keep `garde` lean and license-safe**: Enable only required `garde` features (`derive`) so `crates/protocol` remains lightweight on both native and `wasm32-unknown-unknown` and passes `cargo deny check licenses`.
