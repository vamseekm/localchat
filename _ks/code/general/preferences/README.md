# General Coding Preferences

Durable, user-stated coding preferences that apply across languages:

- [`consistent-naming.md`](consistent-naming.md) — Keep canonical domain terminology consistent across code, interfaces, UI, tests, comments, and docs.
- [`documentation.md`](documentation.md) — Keep root `README.md`, module/function docs, and multi-step inline phase comments current.
- [`minimal-code.md`](minimal-code.md) — Build only what is requested and delete unused code, plumbing, and dependencies immediately.
- [`modularity.md`](modularity.md) — Use deep modules with minimal explicit interfaces, one module per file, path-mirrored HTTP handlers, thin adapters, and public-interface tests.
- [`soft-delete.md`](soft-delete.md) — Perform all database deletions as soft deletes with `deleted_at` rather than hard `DELETE`.
