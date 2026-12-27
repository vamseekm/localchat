# `localchat` Mirror Tests and Test/Production Separation Rule

Extends [`_ks/code/rust/rules/modular-architecture.md`](../../code/rust/rules/modular-architecture.md) and [`_ks/code/general/rules/minimal-code.md`](../../code/general/rules/minimal-code.md) for `localchat`.

## Required Rules (No Exceptions)

1. **All Rust tests must live in a 1:1 mirror test crate (`tests/<crate>/`)**:
   - Every production crate under `crates/<name>/` owns exactly one mirror test crate under `tests/<name>/` (`<name>-tests`), listed in workspace `Cargo.toml`.
   - No exceptions: never place unit tests, integration tests, or test harnesses inside `crates/<name>/`.
2. **Never mix test code and production code**:
   - Do not add `#[cfg(test)]` modules, functions, imports, or conditional branches anywhere under `crates/`.
   - Do not add `crates/<name>/tests/` directories inside production crates.
   - Do not add `[dev-dependencies]` to any production `crates/<name>/Cargo.toml`.
   - Do not add test-only methods, mocks, stubs, fixtures, or test-only entry points to production crates.
   - Test every crate strictly through its public interface from its mirror crate under `tests/<name>/`.
   - Keep frontend tests (`web/tests/`, `web/e2e/`) strictly separate from production UI code (`web/src/`).
3. **Cover every changed area, new feature, bug fix, and missing test gap**:
   - Every new feature, behavior change, or bug fix must include focused automated tests in the owning mirror crate (`tests/<crate>/`) or frontend test suite (`web/tests/`, `web/e2e/`).
   - When fixing a defect or touching an area with missing coverage (such as a model family, template/parser path, edge case, or failure mode), add tests for both the failing case and its sibling/cross-matrix variants so the gap stays closed.
   - Pair fast deterministic unit/contract tests (always run by `cargo test --workspace`) with opt-in `#[ignore]` live tests when behavior depends on local GGUF weights or external services.

## Verification
- `grep -rn "#\[cfg(test)\]" crates/` returns zero matches.
- `grep -rn "\[dev-dependencies\]" crates/` returns zero matches.
- `find crates/ -type d -name "tests"` returns zero directories.
- Every crate in `crates/` has a matching mirror crate in `tests/`.
