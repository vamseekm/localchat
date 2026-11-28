# Consistent Naming Rule

Keep domain terminology consistent across code, interfaces, UI, comments, and documentation.

## Core Principles
1. **Use one canonical term per domain concept**:
   - Use the established domain term across every layer of the codebase.
   - Do not mix old and new terms across modules, types, routes, CLI flags, environment variables, or UI labels.
2. **Apply consistently across every artifact**:
   - **Code identifiers**: Package names, module names, file paths, types, functions, methods, fields, variables, and test names.
   - **Interfaces and configuration**: HTTP route paths, wire fields, CLI flags, environment variables, and task runner recipes.
   - **UI copy and element IDs**: Page titles, navigation tabs, status badges, error messages, placeholders, and element IDs.
   - **Comments and documentation**: Module doc comments, function doc comments, inline comments, `README.md`, and knowledge docs.
3. **Preserve only external third-party contracts**:
   - Keep an external term only when a third-party library, protocol, or external storage specification requires it.
4. **Sweep completely on every rename**:
   - Search the entire repository (code, tests, comments, configuration, and docs) after every rename so no stale synonyms remain.
