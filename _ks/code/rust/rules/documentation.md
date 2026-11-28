# Rust Documentation Rule

Document Rust crates, modules, functions, and multi-step logic consistently.

## Required Checks
- **Crate and module root docs (`//!`)**: Start every `lib.rs` and `mod.rs` in production crates with inner Rust doc comments (`//!`) explaining what the crate or module owns, its boundary, and its exports.
- **Function and method docs (`///`)**: Document every function and method with `///` doc comments explaining its purpose, key behavior or invariants, and error conditions, failure modes, or panics (use `# Errors` and `# Panics` sections where applicable).
- **Inline phase comments (`//`)**: Inside non-trivial or multi-step functions (roughly 20+ lines, or functions combining distinct phases such as validation, persistence, locking, streaming, or UI assembly), add concise `//` comments above each logical phase explaining what it does and why it runs in that order. Do not narrate obvious single-line statements or short trivial helpers.
