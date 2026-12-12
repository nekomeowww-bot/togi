# Tests are `#[test]` functions that are hermetic unless they declare `Js`

Tests are written as in Rust: `#[test] fn areaOfUnitCircle() { ... }`, in any module (where they can reach private items) or in files under `test/` that import only the package's entry modules, for the integration tests poteto's list favours. Test functions, and code reachable only from them, are left out of the emitted JavaScript, so no `#[cfg(test)]` is needed. A test function declares its effects like an exported function: without `with Js` it cannot touch the JavaScript world, which the compiler enforces, and the `std` effects get deterministic test handlers by default (`Clock` at a fixed start, `Random` and the scheduler of ADR-0030 seeded, `Console` captured, `Net` refusing requests unless the test installs a handler). A failing test prints its seed and reruns identically with it.

- **Snapshots**: `inspect(value, '...')` compares against an inline string, as in MoonBit and ppx_expect, rendered by `derive(Inspect)`; `togi test --update` rewrites the string through the lossless tree. Large outputs use `inspect(value, file: 'name.snap')` (golden tests).
- **Property tests**: a `#[test]` function with parameters is a property test; inputs come from `Arbitrary`, failures are shrunk, and found counterexamples are kept as regression cases. Contract-derived tests (ADR-0029) use the same machinery, and `togi test --fuzz` runs them under a time budget.
- **Mutation testing**: `togi test --mutate` mutates the core IR, reruns only the tests covering each mutant, and reports survivors as diagnostics at their source location; tests are deterministic, so the result is stable.
- **Runner**: `togi test` runs compiled tests on Node with the harness in `@togi-lang/std`, reruns only tests affected by a change through the incremental database, and can report as JSON for agents. `@example` blocks run as doc tests (ADR-0010).

## Considered Options

- **`test 'name' { ... }` blocks** (Zig, MoonBit): dropped for Rust's form; tests are then ordinary functions, so parameters (property tests) and effect rows (`with Js`) need no syntax of their own.
- **Running through Vitest**: deferred; an adapter can come later for browser-mode tests.
