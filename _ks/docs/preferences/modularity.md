# Modularity Preference

- **Scope**: Entire repository (`crates/*`)
- **Source**: User requests in `lch-3` ("extract api into seperate crate", "use modules and module boundaries and crates to modularize the code base, add this as the repo rule.", "use deep modules with minimal interface.", "I want to keep tests seperate and they should only use the module interface to test the functionality. and lib or mod should only export interface and types. keep the logic in seperate files as needed. make this repo rule.", "better keep the tests in mirror crates.", "crates should only export types, modules.", "also should do explicit export not barrel exports.", "enforce one module per file.", "each http handler should be in a seperate file along with all that it needs, file names should reflect what it does.", "invert the naming convention like model_get.rs, health_get.rs, etc...", "Switch to resource folders", "each domain object should get it's own create", "instead of calling them models come up with some other name as the name might calh with other conventions", "Use weights (Scope A)", "can we format handler file paths like real http path along with the verb ?", "Approve Option 1 (api/ + _id/)")
- **Preference**:
  - Give each domain object and major subsystem its own workspace crate with clear dependency boundaries (`protocol`, `weights`, `inference`, `api`, `backend`, `ui`), avoiding generic `models` crate/module names that collide with ORM/data-model conventions.
  - Design crates and internal modules as deep modules with minimal public interfaces.
  - Keep `lib.rs` and `mod.rs` strictly as facade files with explicit named exports of types and modules only (no crate-root free functions, no wildcard `*` or blanket barrel exports); keep implementation logic in separate module files.
  - Enforce one module per file (no inline `mod name { ... }` blocks).
  - Place each HTTP handler in its own file mirroring its real HTTP path and verb (`handlers/api/.../_id/.../<verb>.rs`) alongside everything it needs.
  - Keep adapter layers (HTTP handlers, CLI, UI) thin and free of domain format/backend branching; own all dispatch and translation inside the domain crates.
  - Keep tests in 1:1 mirror crates under `tests/<crate>/` and test functionality strictly through each crate's public interface.
