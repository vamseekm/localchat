# Documentation Maintenance Rule

Keep the root `README.md` and in-code documentation accurate with every change.

## Required Checks
- **Module root documentation**: Start every package and module root file with module-level documentation that explains what the module owns, its boundary, and its exports.
- **Function and method documentation**: Document every function and method with its purpose, key behavior or invariants, and error conditions or failure modes.
- **Inline phase comments for multi-step functions**: In non-trivial or multi-step functions (roughly 20+ lines, or any function that combines distinct phases such as validation, persistence, locking, streaming, or UI section assembly), add concise inline comments above each logical phase. Explain what each phase does and why it runs in that order or under that constraint. Do not narrate obvious single-line statements or trivial helpers.
- **Consistent terminology**: Keep doc comments, inline comments, and Markdown documentation aligned with canonical domain names (see [`consistent-naming.md`](consistent-naming.md)).
- **Root `README.md`**: Update the root `README.md` in the same change whenever modules, boundaries, CLI flags, environment variables, runtime dependencies, task commands, or major UI workflows change.
