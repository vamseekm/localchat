# IO Validation Preference

- **Scope**: All inbound IO communication payloads across `crates/protocol`, `crates/api`, and domain boundaries (`crates/storage`)
- **Source**: User request in `lch-4` ("ok, use garde for all io communication, make it a repo wide rule")
- **Preference**:
  - Use `garde` (`#[derive(garde::Validate)]`) for all IO communication payload validation instead of manually checking request fields in each handler.
  - Enforce HTTP JSON validation through a shared Axum extractor (`ValidatedJson<T>`) in `crates/api`.
  - Keep the rule documented as a repository-wide standard in `_ks/rules/io-validation.md` and referenced from `AGENTS.md`.
