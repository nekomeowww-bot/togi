# Refinements and contracts in the language now; verification layered on a formally specified core IR

Verification arrives late, but what it needs from the language must be fixed before the first program is written. `where`, `requires` and `ensures` are reserved keywords from the start. Loop invariants and termination measures, which only the verifier needs, will be attributes (`#[invariant(expr)]` on a loop, `#[decreases(expr)]` on a loop or a recursive function) rather than keywords, so `invariant` and `decreases` stay ordinary names and ordinary code never has to know about them. Refinement types are written `Int where 0 <= self` (ADR-0003); functions may state `requires expr` and `ensures expr` clauses between the signature and the body, where `ensures` can refer to the return value as `result`. Specifications are ordinary togi expressions limited to functions without effects, as in Verus and Dafny; there is no separate specification language. All surface syntax desugars to a small core IR whose semantics is written down formally; the SMT checker, contract-derived tests, model checking, the Lean export and codegen all start from it, the way anneal builds on MIR's mechanised semantics.

The layers, in the order they are built:

- **SMT**: refinements and contracts are discharged with z3. A contract that cannot be proven is compiled to a runtime assertion, listed in the verification receipt, and flagged by a pedantic lint; a package can make unproven contracts compile errors instead in the `togi` field of `package.json`.
- **Contract-derived tests**: `requires`/`ensures` and `derive(Arbitrary)` generate property tests, and SMT counterexamples become regression tests.
- **Model checking**: designs are modelled in togi itself (a state machine is pure functions) and explored by a handler that enumerates states and interleavings, so the model cannot drift from the code as a separate TLA+ model does. It depends on concurrency being a handled effect (ADR-0030).
- **Lean**: effect-free core IR is exported to Lean 4 for full proofs. Every extern call, and every property taken from another package's `@togi` tags (ADR-0028), is an axiom. The output is an anneal-style receipt of what is proven, assumed and only checked at runtime. Proofs may be written by language models because the Lean kernel checks them.

## Considered Options

- **Unproven contracts are always compile errors**: rejected as the default; most users will not write proofs, and refinements would become too costly to use. The receipt and the lint keep the runtime fallback visible, and strict mode is one setting away.
- **A separate specification language** (TLA+, Quint, Lean as the source of truth): rejected; specifications in another language drift from the code.

## Consequences

- sumu checks contracts for specification slop: unsatisfiable `requires`, `ensures` that do not constrain `result`, and mutation testing of public contracts.
