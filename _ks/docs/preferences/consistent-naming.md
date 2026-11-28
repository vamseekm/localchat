# Consistent Naming Preference

- **Scope**: Entire repository (code, tests, interfaces, UI, comments, and documentation)
- **Source**: User requests in `lch-3` ("haven't we chagned the terminology to weights ?", "repo rule always keep consistent naming everywhere", "including docuemnation", "and comments")
- **Preference**:
  - Keep canonical domain terminology (such as `weights`) consistent across every layer: crates, modules, types, methods, fields, variables, HTTP routes, CLI flags, environment variables, UI copy, tests, doc comments (`//!` / `///`), inline comments (`//`), and Markdown documentation.
  - Retain alternative terms only where dictated by external third-party APIs or external storage specifications (such as `llama_cpp_2::model::LlamaModel` or the Hugging Face Hub `models--<owner>--<name>` cache layout).
  - Run a repo-wide search after any terminology change so no stale names remain in code, comments, or docs.
