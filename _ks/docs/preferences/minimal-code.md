# Minimal Code Preference

- **Scope**: Entire repository (`crates/*`, `tests/*`, `Cargo.toml`, `justfile`, docs)
- **Source**: User requests in `lch-3` ("this is local change, I want to run only the local models, inference backend is baked into the app itself. this is a requirement that I didn't ask for.", "so apihandle not needed ?", "can we add some repo rule about removign things that are not neede and also scan the code base for these kinds of things ?", "remove them make it a generic rule that to remove thigns that are no longer neded.")
- **Preference**:
  - Build only what is requested; do not keep speculative modes or leftover abstractions from superseded designs.
  - Delete anything that is no longer needed immediately during refactors: obsolete CLI flags, env vars, config fields, builders, wrappers, `async`/`Result` layers, unused methods, unused dependencies, unused Cargo feature flags, and stale docs.
  - Periodically audit the codebase to remove dead or redundant code.
