# Documentation Preference

- **Scope**: General coding (root `README.md` and all source modules/functions)
- **Source**: User-stated durable coding preference (keep `README.md` current; document every module root and every function with behavior and error conditions; add inline phase comments to multi-step functions)
- **Preference**:
  - Maintain a clear, current `README.md` at the repository root and update it in the same task whenever behavior, architecture, or usage changes.
  - Start every package and module root file with module-level documentation explaining its responsibility and exports.
  - Document every function and method with its purpose, key behavior, and error conditions or failure modes.
  - Add concise inline phase comments above each logical phase inside multi-step functions to explain what each step does and why it runs in that order.
