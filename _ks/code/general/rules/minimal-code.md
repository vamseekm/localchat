# Minimal Code and Dead-Code Removal Rule

Keep the codebase limited to what is currently required. Remove obsolete code immediately whenever a feature, dependency, or workflow replaces an older mechanism.

## Required Checks
- **Remove superseded plumbing completely**: When a newer capability or library replaces an older mechanism (for example, an in-app workflow replacing CLI flags, or built-in library environment variables replacing custom path overrides), delete the obsolete CLI flags, environment variables, config fields, builders, task recipes, error text, and documentation in the same change.
- **No speculative or leftover wrappers**: Do not keep handle structs, traits, enum variants, async or error wrappers, or builder options from superseded designs.
- **No unused production methods**: Do not keep trait methods or public methods called only by tests rather than production code.
- **Trim dependency manifests**: Remove unused dependencies and unnecessary feature flags, and scope target-specific dependencies to the targets that need them.
- **Audit after every refactor**: Before finishing an architectural change or feature removal, scan modified modules, tests, task recipes, manifests, comments, and docs for orphaned files, fields, parameters, helpers, dependencies, and stale mentions, and delete them in the same change.
