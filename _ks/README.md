# `_ks` Knowledge Map

This directory stores repository rules, durable user preferences, and verified technical knowledge in three portability layers.

## Active Layers
- [`code/README.md`](code/README.md) — Portable coding packs (`general/`, `rust/`) that do not reference repository-specific paths or project names.
- [`project/README.md`](project/README.md) — `localchat`-specific rules, preferences, architecture, subsystems, flows, and references.

`_ks/general/` (for non-code universal rules and preferences) is not created yet because no confirmed non-code entries exist.

## Portability and Precedence
- Portable layers are self-contained:
  - `_ks/general/` links only inside `_ks/general/`.
  - `_ks/code/<pack>/` links only inside that pack.
  - Only `_ks/project/` links upward to portable layers or to repository source paths.
- On conflict, precedence is:
  1. Current user prompt
  2. `_ks/project/`
  3. `_ks/code/<pack>/`
  4. `_ks/general/`
- Keep auto-recorded `preferences/` separate from curated `rules/` in each layer.
