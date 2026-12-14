# `lchat` Mirror Tests and Test/Production Separation Rule

Extends [`_ks/code/rust/rules/modular-architecture.md`](../../code/rust/rules/modular-architecture.md) and [`_ks/code/general/rules/minimal-code.md`](../../code/general/rules/minimal-code.md) for `lchat`.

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

## Verification
- `grep -rn "#\[cfg(test)\]" crates/` returns zero matches.
- `grep -rn "\[dev-dependencies\]" crates/` returns zero matches.
- `find crates/ -type d -name "tests"` returns zero directories.
- Every crate in `crates/` has a matching mirror crate in `tests/`.
