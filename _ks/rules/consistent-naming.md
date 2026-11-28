# Consistent Naming Rule

Keep domain terminology consistent everywhere across the repository — including code, comments, and documentation.

## Core Principles
1. **Use one canonical term per domain concept**:
   - Once a domain concept has an established name (for example, `weights` for local GGUF model weights), use that exact terminology across every layer of the codebase.
   - Never mix old and new terms (such as calling a crate `weights` while leaving `ModelStore`, `/api/models`, `--models-dir`, `LCHAT_MODEL`, or a `Models` UI tab behind).
2. **Apply consistently across every artifact**:
   - **Code identifiers**: Crate names, module names, file paths, structs, enums, traits, functions, methods, fields, variables, and test names.
   - **Interfaces & configuration**: HTTP route paths, JSON wire fields, CLI flags, environment variables, and `justfile` recipes.
   - **UI copy & element IDs**: Page titles, navigation tabs, status badges, error messages, placeholders, and element IDs.
   - **Comments & documentation**: Crate/module doc comments (`//!`), function doc comments (`///`), inline comments (`//`), `README.md`, `_ks/rules/*`, and `_ks/docs/*`.
3. **Preserve only external third-party contracts**:
   - Only retain external terminology where required by third-party libraries or external specifications (for example, `llama_cpp_2::model::LlamaModel`, `hf_hub` client `.model(owner, name)`, or the Hugging Face Hub cache folder prefix `models--<owner>--<name>`).
4. **Sweep completely on every rename**:
   - Whenever a domain concept is renamed, grep the entire repository (code, tests, comments, config, and docs) before finishing so zero stale synonyms remain.
