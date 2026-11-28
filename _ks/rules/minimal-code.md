# Minimal Code & Dead-Code Removal Rule

Keep the codebase strictly limited to what is currently required. Remove anything that is no longer needed immediately whenever a feature, dependency, or workflow supersedes an older mechanism.

## Required Checks
- **Remove superseded plumbing completely**: When a newer capability or library replaces an older way of doing things (for example, an in-app workflow replacing CLI flags, or a library's built-in environment variables replacing custom path overrides), delete the obsolete CLI flags, environment variables, config fields, builder methods, `justfile` recipes, error text, and documentation in the same change.
- **No speculative or leftover wrappers**: Do not keep handle structs, traits, enum variants, `async`/`Result` wrappers, or builder options carried over from earlier designs (for example, shutdown handles when Rust `Drop` already releases resources, or external-server modes in a local-only app).
- **No unused production methods**: Do not retain trait methods or public methods that are called only by tests rather than production code.
- **Trim Cargo manifests**: Remove unused crate dependencies and unnecessary feature flags (and scope target-specific dependencies like `wasm32`-only crates under `[target.'cfg(...)'.dependencies]`).
- **Audit after every refactor**: Before finishing any architectural change or feature removal, scan modified crates, tests, recipes, manifests, comments, and docs for orphaned files, fields, parameters, helper functions, dependencies, and stale mentions, and delete them in the same change.
