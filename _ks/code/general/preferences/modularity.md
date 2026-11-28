# Modularity Preference

- **Scope**: General coding (packages, modules, adapters, and tests)
- **Source**: User-stated durable coding preference (separate domain packages, deep modules with minimal explicit interfaces, one module per file, HTTP handlers mirroring path + verb with `_id/`, thin adapters, separate public-interface tests)
- **Preference**:
  - Give each domain object and major subsystem its own package with clear dependency boundaries, avoiding generic names like `models` that clash with ORM conventions.
  - Design packages and internal modules as deep modules with minimal public interfaces.
  - Keep root files as pure facades with explicit named exports of types and modules only (no root free functions, no wildcard barrel exports), and put logic in separate private module files.
  - Enforce one module per file.
  - Place each HTTP handler in its own file mirroring its real HTTP path and verb (`handlers/<http_path>/<verb>.<ext>` using `_<param>/`) alongside what it needs.
  - Keep adapter layers (HTTP handlers, CLI, UI) thin and free of domain format or backend branching.
  - Keep tests separate from production packages and test strictly through each package's public interface.
