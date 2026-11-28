# Modular Architecture Rule

Organize the codebase into focused packages and modules with explicit boundaries.

## Core Principles
1. **Separate each domain object and major subsystem**:
   - Give each domain object and major subsystem its own package or module with clear dependency direction.
   - Avoid generic names like `models` when they clash with ORM or data-model conventions.
2. **Use pure facade roots with explicit exports**:
   - Keep package and module entry files strictly as facades that export only types and modules, using explicit named exports rather than wildcard barrel exports.
   - Put all implementation logic in separate private module files.
   - **One module per file**: Give each module its own file (or folder facade plus submodule files) instead of inline nested module blocks.
   - **One HTTP handler per file mirroring path and verb**: Place each HTTP route handler at `handlers/<http_path>/<verb>.<ext>` using `_<param>/` folders for dynamic URL parameters, alongside everything that handler needs.
3. **Test strictly through public interfaces**:
   - Keep tests separate from production source files and verify behavior only through each module's public interface, never by reaching into private internals.
4. **Prefer deep modules with minimal interfaces**:
   - Hide substantial implementation complexity behind small, cohesive public types and operations.
   - Keep internal helpers, route handlers, state structs, and domain invariants private unless external callers genuinely require them.
   - Avoid shallow pass-through wrappers, micro-files that scatter one decision across many signatures, or leaking internal runtime types across boundaries.
5. **Keep domain branching inside domain modules (thin adapters)**:
   - Adapter and transport layers (HTTP handlers, CLI wiring, UI views) must only adapt requests, responses, and errors.
   - Own format or backend dispatch, validation, and transitions inside domain modules so adding a new format or backend does not require editing adapters.
