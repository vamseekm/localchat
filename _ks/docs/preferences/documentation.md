# Documentation Preference

- **Scope**: Repository root `README.md` and all functions in `crates/`
- **Source**: User requests in `lch-3` ("also create readme.md and keep it upto date.", "all functions should have documentation in comments about what they do and any error condtions ,etc...", "each lib and mod rs file needs to ahve docuemantion on what's it doing")
- **Preference**:
  - Maintain a clear, up-to-date `README.md` at the repository root reflecting current crates, features, setup commands, and configuration.
  - Update `README.md` in the same task whenever behavior, architecture, or usage changes.
  - Start every `lib.rs` and `mod.rs` with `//!` module doc comments explaining what the crate or module does and exports.
  - Document every function and method with `///` doc comments explaining its purpose, key behavior, and any error conditions or failure modes.
