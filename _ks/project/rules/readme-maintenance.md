# `localchat` README Maintenance Rule

Extends [`_ks/code/general/rules/documentation.md`](../../code/general/rules/documentation.md) for `localchat`.

## Required Rules

1. **Always keep `README.md` updated in the same change**:
   - Update `README.md` whenever user-facing features, workflows, CLI flags, environment variables, `just` recipes, or supported and tested model families change.
2. **Follow a popular, consistent open-source README layout**:
   - Keep top-level sections in a clear, predictable order: short overview, **Features**, **Supported & Tested Models**, **Quick Start**, **Development & Tests**, and **Configuration** (with a link to [`_ks/project/README.md`](../README.md) for architecture internals).
   - Keep `README.md` user-focused and easy to scan with short bullets, compact tables, and copy-ready command blocks.
   - Do not dump internal crate inventories, module lists, or exported symbol names into `README.md`; document internals under `_ks/project/`.
3. **List only verified models and capabilities**:
   - Only include models, quantizations, and features verified in source code or tests (such as `crates/weights/src/catalog.rs` and `tests/inference/tests/inference.rs`).
   - Clearly distinguish live-tested models, template-tested models, and general `llama.cpp` GGUF engine support.
4. **Use plain, everyday English**:
   - Keep wording concise and direct, and avoid em dashes.
