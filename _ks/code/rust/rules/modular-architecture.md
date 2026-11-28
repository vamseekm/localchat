# Rust Modular Architecture Rule

Apply Cargo workspace boundaries, pure facade modules, mirror test crates, and lean manifests across Rust projects.

## Required Checks
1. **Use one workspace crate per domain object or major subsystem**:
   - Keep dependency direction clean and acyclic between shared protocol, domain, adapter, binary, and UI crates.
2. **Keep `lib.rs` and `mod.rs` as pure facades with explicit exports**:
   - Export only types (structs, enums, traits, type aliases) and modules (`pub mod ...;`, explicit `pub use module::Type;`); never export free functions directly from a crate root.
   - Never use wildcard (`pub use module::*;`) or blanket barrel re-exports.
   - Attach crate operations as methods on owning types or place them inside a public module.
   - Keep all implementation logic in separate private module files.
   - **One module per file**: Never define inline `mod name { ... }` blocks inside a `.rs` file; give each module its own file (or `<name>/mod.rs` facade plus submodule files).
   - **One HTTP handler per file**: Place each HTTP route handler at `handlers/<http_path>/<verb>.rs` using `_<param>/` folders for dynamic URL parameters, with every `mod.rs` acting as a pure documented (`//!`) facade.
3. **Keep tests in 1:1 mirror crates**:
   - Place tests in mirror workspace crates under `tests/<crate>/` instead of inline `#[cfg(test)]` blocks or integration test folders inside production crates.
   - Keep production crates free of test code and `[dev-dependencies]`.
   - Test each crate strictly through its public interface; never reach into private internals.
4. **Keep visibility minimal**:
   - Keep internal helpers, route handlers, state structs, and domain invariants private (`mod`, `pub(crate)`, `pub(super)`) unless external callers require them.
5. **Keep Cargo manifests clean**:
   - Remove unused dependencies and unnecessary feature flags immediately.
   - Scope target-specific dependencies (such as `wasm32` or OS-only crates) under `[target.'cfg(...)'.dependencies]`.
