# `localchat` Model-Agnostic Inference Rule

Extends [`_ks/code/general/rules/minimal-code.md`](../../code/general/rules/minimal-code.md) for `localchat`.

## Required Rules

1. **Never hardcode per-model fixes, features, prompt formats, or output parsing**:
   - Do not branch on model names, filenames, architecture strings, or model-specific control tags (`<think>`, `<|message|>`, `<atem:function_calls>`, `<function=...>`, etc.) in `crates/inference` or other workspace crates to work around a single model family.
2. **Use maintained upstream libraries that cover model families and architectures**:
   - Prefer shared, capability-driven libraries (such as `llama.cpp`'s `common_chat` Jinja template engine, PEG/autoparser, and grammar generator) that handle chat templates, reasoning controls, and native tool calling across architectures from embedded model metadata.
   - When an upstream library or vendored dependency already supports a model family or newer release fixes a gap, upgrade or integrate the library instead of writing custom per-model code.
3. **Inform the user when a model family or feature is not covered**:
   - If no maintained library covers a requested model family, template convention, or capability, stop and inform the user clearly before introducing any temporary or model-specific workaround.
