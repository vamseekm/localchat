# Minimal Code Preference

- **Scope**: General coding (source, tests, manifests, task recipes, and docs)
- **Source**: User-stated durable coding preference (build only requested capabilities; remove things that are no longer needed and audit the codebase for dead code)
- **Preference**:
  - Build only what is requested; do not keep speculative modes or leftover abstractions from superseded designs.
  - Delete obsolete CLI flags, environment variables, config fields, builders, wrappers, async/error layers, unused methods, unused dependencies, unused feature flags, and stale docs immediately during refactors.
  - Periodically audit modified areas to remove dead or redundant code.
