# IO Validation Preference

- **Scope**: Rust inbound IO communication payloads (protocol DTOs, HTTP adapters, and domain entry points)
- **Source**: User-stated durable Rust preference ("use garde for all io communication, make it a repo wide rule")
- **Preference**:
  - Use `garde` (`#[derive(garde::Validate)]`) for all IO communication payload validation instead of manual field checks in handlers.
  - Enforce HTTP JSON validation through a shared Axum extractor (`ValidatedJson<T>`).
  - Keep `garde` enabled with minimal features (`derive`) for native and `wasm32-unknown-unknown` compatibility.
