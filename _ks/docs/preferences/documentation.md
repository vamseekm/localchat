# Documentation Preference

- **Scope**: Repository root `README.md` and all functions in `crates/`
- **Source**: User requests in `lch-3` ("also create readme.md and keep it upto date.", "all functions should have documentation in comments about what they do and any error condtions ,etc...", "each lib and mod rs file needs to ahve docuemantion on what's it doing") and `lch-4` ("handle function is too large explain what it does ?", "comment what it's doing ?", "make this a repo rule. apply the rule all across the code base ?")
- **Preference**:
  - Maintain a clear, up-to-date `README.md` at the repository root reflecting current crates, features, setup commands, and configuration.
  - Update `README.md` in the same task whenever behavior, architecture, or usage changes.
  - Start every `lib.rs` and `mod.rs` with `//!` module doc comments explaining what the crate or module does and exports.
  - Document every function and method with `///` doc comments explaining its purpose, key behavior, and any error conditions or failure modes.
  - Add concise `//` inline phase comments above each logical phase inside multi-step or larger functions explaining what each step does and why it happens in that order.
