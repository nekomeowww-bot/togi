# Verify area review v2 (commit 64c0503) — togi_verify, sumu verify, termination

Status: COMPLETE. Tools: z3 5.5.0, Lean 4.37.1, prebuilt `v2/bin/{sumu,togi}`.
Repros: `repro/vf_*`. Scratch: `v2/scratch/verify/`.

Severity context (unchanged from v1): codegen never reads the receipt, so function contracts keep their runtime checks;
a false `proven` damages the receipt / `--strict` / open-goal guarantees. NEW: this is *not* true for loop invariants (N4) —
they have no runtime check at all, so the verifier's verdict is the only line of defence there.

## New findings

### N1 (critical) [reproduced] `return` inside an `if` branch is lowered as the branch's value — false `ensures` proven
- `crates/togi_verify/src/ir/lower.rs:224-226` (`Lowerer::block`: `Statement::Return(Some(v))` => `current = v`), reached for nested
  blocks through `Expr::Block` at `lower.rs:155` and `If` branches at `lower.rs:144-148`.
- `return v` in a non-tail nested block exits the *function*; the lowering makes it the value of the enclosing block only.
- Program (`vf_n1_early_return.tg`):
  ```
  #[ensures(result == 10)]
  export fn f(c: Bool) -> Int {
    let y = if c { return 1 } else { return 2 }
    10
  }
  console.log(f(true))
  ```
- `sumu verify --strict` => `f ensures [proven]`, 0 diagnostics, exit 0. `sumu run` => `Error: contract violation: ensures in f` (f returns 1).
- Fix: only accept `Statement::Return` in the function's own top-level statement list (tail position), reject it in nested blocks.

### N2 (critical) [reproduced] Loop-invariant obligations assume `requires`/param refinements about a parameter that a local has shadowed
- `crates/togi_verify/src/smt/emit.rs:744-760` (locals whose name equals a param reuse the param's constant) + `emit.rs:771`
  (`assert_hypotheses` asserts every `requires`) ; lowering is name-based (`ir/function.rs:497-648`).
- Program (`vf_n2_inv_param_shadow.tg`):
  ```
  #[requires(n >= 10)]
  export fn f(n: Int) -> Int {
    let mut n = 0
    let mut ok = 1
    #[invariant(ok == 1)]
    while n < 5 {
      ok = if n >= 10 { 1 } else { 0 }
      n = n + 1
    }
    ok
  }
  ```
- `sumu verify --strict` => `f requires [proven]`, `f invariant (ok == 1) [proven]`, exit 0. Preservation is vacuous: `n >= 10` (param fact)
  contradicts guard `n < 5` (local). Runtime (`vf_n2_inv_param_shadow_run.tg`, same body, prints `f(10)`): `0`, i.e. `ok == 0` after the first iteration.
- Same mechanism applies to parameter refinements (`n: Pos`). Fix: resolve names to bindings (alpha-rename locals) or poison when a prefix/body binding shares a parameter name.

### N3 (critical) [reproduced] Locals in loop-invariant obligations are declared `Int` (or `Bool`) regardless of their type; `Number` locals proven with integer reasoning
- `crates/togi_verify/src/smt/emit.rs:632-689, 757-769` (`collect_var_sorts`: sort is guessed from use, only `Bool`/`Int`).
- Program (`vf_n3_inv_number_local.tg`):
  ```
  export fn f(h: Number) -> Number {
    let mut x = h
    #[invariant(x <= 0 || x >= 1)]
    while x < 0 {
      x = x + 1
    }
    x
  }
  ```
- `sumu verify --strict` => `f invariant (x <= 0 || x >= 1) [proven]`, exit 0. Runtime (`vf_n3_inv_number_local_run.tg`): `f(-0.5)` gives `0.5`,
  invariant evaluates `false`. (Distinct from known v_c4/v_c5b: here even a plain `Number` local is an SMT `Int`.)
- Fix: take local sorts from the type checker; refuse obligations with locals whose type is not Int/Bool.

### N4 (major) [reproduced] Loop invariants are never checked at runtime, yet unproven ones are reported `runtime-guarded`
- `crates/togi_hir/src/lowering/statements.rs:289-296` ("codegen ignores them"); no reference to `loop_invariants` anywhere in `crates/togi_codegen`;
  `crates/togi_verify/src/discharge.rs:307-311` sets status `runtime-guarded` for every non-proven loop invariant.
- `togi build` of `vf_n4_inv_no_runtime_check.tg` emits `while (i < n) { i = i + 1; s = s + i; }` with no check. An unsupported / solver-unknown /
  no-z3 invariant prints `[runtime-guarded]` and the summary counts it under "runtime-guarded contract(s)". ADR-0029 says an unproven contract
  "is compiled to a runtime assertion"; for loop invariants it is compiled to nothing. Consequence: N2/N3 (and C3-style overflow) false invariants are silent at runtime.
- Fix: emit the check at loop head, or report status `unchecked`.

### N5 (major) [reproduced: accepted by `togi check` with 0 diagnostics, exit 0] `#[total]`/`#[decreases]` accept non-terminating functions
- `crates/togi_types/src/infer/termination.rs:42-115, 144-198`: purely syntactic; measure only has to be written `p - <positive literal | any name | call | member>`;
  no lower bound, no type check on the measure, no mutual recursion, no loops, no indirect calls.
- Program `vf_n5_total_nonterminating.tg` — all accepted:
  - `#[total] #[decreases(n)] fn down(n: Int) -> Int = down(n - 1)` (no base case; measure not well-founded on Int)
  - `stay(n - k, k)` with `k == 0` or negative (name subtrahend accepted, termination.rs:195)
  - `#[decreases(x)] fn frac(x: Number)` : `frac(0.5)` never reaches 0
  - `#[total] fn ping(n) = pong(n)` / `pong(n) = ping(n)` (mutual recursion, no `decreases` required)
  - `#[total] fn viaAlias(n) { let g = viaAlias; g(n) }`
  - `#[total] fn spin(n) { ... while true { i = i + 1 } ... }`
- `sumu verify --strict` on the same file: 0 obligations, exit 0; `total`/`decreases` never appear in the receipt (old m4 still present).
- Does not currently create an unsound axiom: callee bodies/ensures are never assumed (callees are uninterpreted), so no `false` is derivable.



N5 runtime witness: `#[total] #[decreases(n)] fn down(n: Int) -> Int = down(n - 1); console.log(down(3))` under `sumu run` produced no output and was killed by `timeout 60`.

### N6 (critical on the Lean path; needs `TOGI_LEAN_BIN` set and z3 unknown/unavailable) [reproduced] Lean fallback resolves togi callees to Lean prelude functions of the same name
- `crates/togi_verify/src/discharge.rs:383-390` passes only the function itself as helper (`std::slice::from_ref(function)`); `lean/mod.rs:158-165` emits the callee
  name verbatim. A call to another togi function is therefore an unbound identifier *unless* Lean's prelude has that name — then Lean's definition is silently used.
- Program (`vf_n6_lean_prelude_callee.tg`):
  ```
  fn max(a: Int, b: Int) -> Int = a
  #[ensures(result >= b)]
  export fn top(a: Int, b: Int) -> Int = max(a, b)
  console.log(top(1, 5))
  ```
- `TOGI_LEAN_BIN=~/.elan/bin/lean` with no z3 on PATH: `sumu verify --strict --json` => `"status":"proven","solver_status":"lean-proven"`, exit 0
  (theorem `(a b : Int) : max a b ≥ b` closed by omega with Lean's `max`). `sumu run` => `contract violation: ensures in top` (top(1,5) = 1).
- Same class as the known l_m3_nat_alias (type names verbatim) — now for function names (`max`, `min`, `id`, ...). Fix: emit every callee as an explicit `axiom`/`opaque` constant or a namespaced def.

### N7 (minor, trust base) [reproduced] Solver identity is not checked or recorded
- `crates/togi_verify/src/smt/solver.rs:80-88, 135-140, 204-218`. Any executable named `z3` first on PATH (or `TOGI_Z3_BIN`) that prints `unsat` proves everything:
  a 3-line shell script `cat >/dev/null; echo unsat` as `z3` makes `#[ensures(result > x + 5)] fn f(x: Int) -> Int = x` => `proven`/`unsat`, `--strict` exit 0.
  The receipt records neither solver path nor version. Suggest `z3 --version` sanity check and recording binary path+version in the receipt.
- Handled well: missing z3 => `unavailable` => `runtime-guarded`, `--strict` exit 1; empty output (`/bin/true`) => `unknown`.
  But the human-readable receipt does not print `solver_status`, so "solver unavailable" is indistinguishable from "could not prove" without `--json`.

## Status of old findings (re-verified on 64c0503)
- C1–C7, l_c7, l_m3_nat_alias, l_m5_recursive: still present (re-confirmed by coordinator; code paths unchanged: `emit.rs:153-156, 575-578` for C1;
  `verify.rs:266-273`/`ir/function.rs:90-93` C2; `ir/types.rs:20-26` C3–C5; `emit.rs:360-392` C6; `emit.rs:126-145`, `lean/mod.rs:264-284` C7).
  Only change for C1: `pure_callees.remove("result")` (`verify.rs:276`), which does not address it.
- M1 (requires "proven" == satisfiable; call sites unchecked): STILL PRESENT [reproduced] — `pos requires [proven]` (solver_status `sat`) with `caller() = pos(-1)` in the same file; `discharge.rs:62-65`.
- M2 (sat => definitive counterexample; callee ensures not assumed): STILL PRESENT (`discharge.rs:76-80`; l_m5_recursive).
- M3 capture: no longer reachable from source (blocks rejected inside `#[ensures]`); Nat alias and binder shadowing still present.
- M4 (exponential sort inference): code unchanged (`emit.rs:303-320`), not re-measured. [code-confirmed]
- m1 (nullary call emitted as `(f)`): STILL PRESENT [reproduced] — `fn zero() -> Int = 0; #[ensures(result == 0)] fn g() -> Int = zero()` => `runtime-guarded`, solver_status `unknown`.
- m2 (open goal of 2nd unnamed ensures shows the 1st clause): STILL PRESENT [reproduced] — for `#[ensures(result > 0)] #[ensures(result > 100)] fn two(x) = 1`
  the counterexampled 2nd clause gets open goal `two_ensures_0 : (1 > 0)` (`discharge.rs:401-411`).
- m3 (exit codes): STILL PRESENT [reproduced] — non-strict `sumu verify` with an `ensures [counterexample]` exits 0 (`sumu_cli/src/verify.rs:70-74`); a loop-invariant
  counterexample however pushes an error diagnostic and fails. Inconsistent.
- m4 (`total`/`decreases` not in receipt; param refinements not listed): STILL PRESENT (see N5).
- m7 (predictable temp paths): FIXED — `tempfile::Builder`/`tempfile::tempdir` (`lean/checker.rs:38-42`, `sumu_cli/src/verify.rs:95`).
- A user function named like a z3 builtin (`abs`) makes every obligation calling it `unknown` (z3 rejects the `declare-fun`); safe direction, new minor completeness note.

## New findings (continued)

### N2b (critical) [reproduced] Same root cause as N2 without shadowing: a `mut` parameter changed in the loop keeps its entry-time `requires`
- Program (`vf_n2b_inv_mut_param.tg`):
  ```
  #[requires(n >= 10)]
  export fn f(mut n: Int) -> Int {
    let mut ok = 1
    #[invariant(ok == 1)]
    while n > 0 {
      n = n - 1
      ok = if n >= 9 { 1 } else { 0 }
    }
    ok
  }
  ```
- `sumu verify --strict` => `f requires [proven]`, `f invariant (ok == 1) [proven]`, exit 0. Runtime (`..._run.tg`): `f(10)` prints `0`.
- `emit.rs:771` asserts `requires` (a fact about the entry value) as holding in the arbitrary iteration state. Fix: havoc assigned params
  (fresh constant per loop state) or drop `requires`/refinements for any name assigned in the function.

### N8 (critical) [reproduced] Loop invariants are discharged for effectful functions, with effectful callees modelled as deterministic pure functions
- `ir/function.rs:94-99` skips the *body* of an effectful function but `function.rs:164` still lowers its loop invariants; calls in loop-body
  right-hand sides go through `pure_callees` (`verify.rs:260-278`: private fn without declared `with` is "pure" — the old C2).
- Program (`vf_n8_inv_effectful_callee.tg`):
  ```
  effect Counter { fn next() -> Int }
  fn tick(seed: Int) -> Int { next() + seed }
  export fn f(n: Int) -> Int with Counter {
    let mut a = 0
    let mut b = 0
    #[invariant(a == b)]
    while a < n {
      a = a + tick(0)
      b = b + tick(0)
    }
    a
  }
  ```
- `sumu verify --strict` => `f invariant (a == b) [proven]`, exit 0 (receipt even lists `axiom f: f (effectful function)`).
  Runtime (`..._run.tg`, counting handler, returns `a - b`): prints `-2`.

### N9 (major) [reproduced] `--check-lean` is disconnected from obligations; `--strict --check-lean` cannot pass; user proofs are overwritten; any compiling `.lean` counts as proven
- `sumu_cli/src/verify.rs:27-37, 58-63, 88-155, 189-221`; `lean/checker.rs:194-205`.
- Actual exit rule (from code, confirmed by runs): exit 1 if any Lean file failed or lean is unavailable (regardless of `--strict`); exit 1 if `--strict`
  and any file has `sorry`; otherwise the normal receipt rule. (Old report recorded exit 0 on Lean failure; now exit 1: l_m5_recursive with
  `--emit-lean --check-lean` => `0 proven, 0 with sorry, 1 failed`, exit 1.)
- `vf_n9_check_lean.tg` (`#[ensures(result > x)] fn inc(x: Int) -> Int = x + 1`): z3 proves it, but `--strict --emit-lean d --check-lean` exits 1
  because the generated theorem is always `by sorry`. Replacing `sorry` with `omega` in `d/ok.lean` and re-running rewrites the file back to `sorry`
  (emit happens before check) — still exit 1. So strict+check-lean fails for every package having at least one lowered `ensures`.
- Dropping `extra.lean` containing `axiom cheat : False` + `theorem anything : (1:Int) = 2 := cheat.elim` into the dir => summary "1 proven". No `#print axioms`,
  no mapping theorem -> obligation; Lean results never change obligation status.
- Recursive functions still emit a plain `def` (Lean termination failure => whole file fails), callees are not emitted as axioms.

### N10 (minor) [reproduced] Vacuous proofs from an unsatisfiable parameter refinement pass `--strict`
- `type Never = Int where self > 0 && self < 0; #[ensures(result == x + 1)] fn f(x: Never) -> Int = x` => `ensures [proven]`, only a
  `spec-slop: unsatisfiable requires` warning (range 0..0, no function name), `--strict` exit 0. With a contradictory `#[requires]` the `requires`
  obligation stays unproven so strict fails; with refinements there is no obligation to fail (`verify.rs:327-346`, `receipt.rs:110-116`; spec_slop never affects exit).

### N11 (minor / design) [reproduced] Initiation is only checked under the loop guard; `#[invariant(false)]` is `proven`
- `let mut i = 10; #[invariant(false)] while i < 5 { i = i + 1 }` => `invariant (false) [proven]`, exit 0 (`discharge.rs:209-214`, documented in `ir/types.rs:283-287`).
  The invariant is not established at loop entry/exit when the loop runs zero times, so it must never be assumed after the loop (today nothing does: bodies
  containing loops are not lowered, so no `ensures` of a looping function is ever proven).

### N12 (minor) Other receipt / completeness notes
- `--strict --only <prefix-matching-nothing>` => 0 obligations, exit 0 [reproduced]. A CI line with a stale `--only` silently verifies nothing.
- `--emit-smt` writes only ensures scripts (`smt/obligation.rs:22-56`); loop-invariant scripts cannot be exported for audit [code-confirmed].
- A local named `result` in a loop invariant is never declared (`emit.rs:744-749`) => z3 error => `unknown` [reproduced]; locals that occur only
  inside call arguments or `let` values are also not declared (`emit.rs:680-687`) [code-confirmed]. Safe direction.
- Name-merge (C7) inside invariants: `i` and `i_` both get `declare-const i` => duplicate-declaration error => `unknown` [reproduced]. Safe only by accident.
- Human-readable receipt omits `solver_status`/`unsupported_reason`; a text-mode user cannot tell unsupported from unavailable from unknown.
- Latent: `search_prefix_block` truncates bindings of a nested block that did not contain the loop without poisoning (`ir/function.rs:394-399`);
  unreachable today because togi has no bare block statement, but an `i = -5` in such a block would be dropped.

## Refuted / not reproducing
- Bare `{ i = -5 }` block before a loop to slip past the prefix poison rule: not syntax (parsed as record) — see latent note above.
- `let y = if c { return 1 } else { 2 }; y + 10`: rejected by the type checker (the mixed form); only the both-branches-return form (N1) passes.
- Cross-loop sibling-assumption confusion (`discharge.rs:253-262` matches assumptions by expression equality): at most one loop per function can be
  supported (any preceding/enclosing loop poisons), so not reachable.
- SMT/Lean source injection: VExpr carries no strings; identifiers are sanitised; string literals make the clause unsupported. No injection found.
- Non-terminating `#[total]` function yielding `false`: callee bodies/ensures are never assumed, so no unsound axiom arises.
- Contracts on local `fn`: syntax error, so cannot be silently skipped.
- z3 builtin-name clash (`abs`): z3 prints `(error ...)` first => `unknown`; never `proven`.
- Solver output parsing: only output *starting* with `unsat` is accepted; timeout discards stdout; each obligation is a fresh process (no leakage).

## Done well
- Conservative verdict parsing, hard kill + `-T:` timeout, pipes drained on threads, one process per obligation.
- `/` and `%` refused rather than mis-encoded; `**`, bigint and non-integer literals unsupported.
- Loop-invariant poison rules are careful for what they cover: simultaneous substitution, capture detection, body/prefix shadow checks,
  joint sibling validation with pruning to a fixed point, preceding loops/`if`/`match`/calls poison initiation; `break`/`continue`/nested
  control flow in bodies make preservation unsupported; `while let` unsupported.
- Unsupported / unknown / unavailable obligations all fail `--strict`; missing z3 is never treated as success.
- Temp files now via `tempfile` (old m7 fixed). `@togi` axiom origin is attributed to the actually resolved `.d.ts` (not re-tested end to end).

## Not covered
- `@togi` `.d.ts` axioms end to end (needs a node_modules fixture); only read `verify.rs:49-169`. Note from code: axioms are recorded only when a call makes
  lowering fail, they never affect `--strict`, and `togi_fn_tag_names` is a text scan.
- `togi_kernel` proof reproducibility (old M6), M4 timing, struct `#[invariant]` after mutation (always `runtime-guarded`, never proven),
  newtype refinements from Decode/`fromJsUnchecked`/`as`, ADR-0025 equality details, Map/Set/array/Option/match (all outside the lowered fragment => unsupported),
  mutation testing (`sumu_cli/src/mutate.rs`), LSP hover of invariants.
- Lean: did not test type names such as `False`/`Empty` (same root cause as l_m3_nat_alias), nor Lean 30 s timeout behaviour.

## Summary counts
Critical: 5 new (N1, N2/N2b, N3, N8, N6-on-Lean-path). Major: 3 (N4, N5, N9). Minor: 4 (N7, N10, N11, N12). Old: C1–C7, M1, M2, M3 (2 of 3), M4, M5, m1–m4 still present; m7 fixed.
