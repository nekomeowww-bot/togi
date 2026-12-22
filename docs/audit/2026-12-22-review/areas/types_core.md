# togi_types core inference and checking — review v2 (commit 64c0503)

Status: complete. All [reproduced] items were run with
`bin/togi check` (exit 0) and `sumu run`.
Repro programs: `repro/tc_*.tg`.
Paths are relative to `crates/togi_types/src/`.

## Root causes: do they persist?

1. **`Extern` as universal fallback — persists.** `infer/assign.rs:13` still returns `true`
   when either side is `Extern`; there are still 58 `Type::extern_()` return sites in `infer/`
   (arith 4, bind 5, builtins 7, derived 6, expr 6, postfix 5, ...). Shadow-TS catches part of
   it at let/return/argument boundaries, but TS `number` satisfies `Int`, and TS is not asked
   about generic `T`, enum fields, `Result.value`, etc. (N3, N8, old C11/C12/C13).
2. **`Unknown` = "untrusted" and "not inferred" — persists, and is worse than reported.**
   `prune()` (`infer/unify.rs:29-30`) still maps unbound variables to `Unknown`;
   `module_binding` (`infer/lookup.rs:503-513`) still drops a top-level binding whose type
   `contains_unknown` or is `Extern`, and `Expr::Name` (`infer/expr.rs:643-645`) then hands out
   `self.fresh()` on every reference. Because every top-level statement is its own inferred
   item, this now hits plain top-level scripts, not only function bodies (N2).

## New findings

### N1 [critical] [reproduced] A record-typed parameter can be widened to any record type
- Where: `signatures/lower.rs:149-154` gives a top-level parameter record type
  `RowTail::Open`; `infer/assign.rs:224-228` (`record_assignable`) treats a *found* record with
  an `Open` tail as possessing every missing field (`RowTail::Open => {}`).
- Trigger (`tc_record_open_param.tg`):
  ```togi
  fn widen(p: { a: Int }) -> { a: Int, b: String } = p
  let q = widen({ a: 1 })
  let n: Int = q.b.length
  console.log(n)
  ```
  `togi check` exit 0; run: `TypeError: Cannot read properties of undefined (reading 'length')`.
  Same with `let q: { a: Int, b: String } = p` inside the body (scratch a17).
- Fix: an `Open` found tail must fail for a missing expected field (only an *expected* open
  tail may accept extra found fields).

### N2 [critical] [reproduced] Top-level `let` whose inferred type contains an unsolved variable is re-typed freshly at every later top-level statement
- Where: `infer/lookup.rs:503-513` + `infer/expr.rs:643-645` (see root cause 2). Old C6 was
  reported for uses inside function bodies; it applies equally to the following top-level
  statements, i.e. the most ordinary script.
- Triggers:
  - `tc_toplevel_empty_array.tg`
    ```togi
    let mut xs = []
    xs.push(1)
    let t: Array<String> = xs
    let s: String = t[0]
    console.log(s.length)     // prints undefined; s is 1
    ```
  - `tc_toplevel_none.tg`: `let mut cache = None; cache = Some(1); let s: Option<String> = cache`
    → check ok, `v.length` on `1`.
  - `tc_toplevel_map.tg`: `let mut m = Map::new(); m.set('a', 1); let v: Option<String> = m.get('a')` → ok, prints 1.
  - The same programs inside a function body are correctly rejected (scratch a12, a13).
- Related [major] [reproduced] `tc_toplevel_ref_none_crash.tg`: `let r = Ref::new(None)` then
  `r.set(Some(1))` at top level passes check; because the use site sees a fresh variable rather
  than `Ref<_>`, codegen emits a raw `r.set(1)` on `{ value: undefined }` →
  `TypeError: r.set is not a function`. A legal program crashes.

### N3 [critical] [reproduced] Operators and members on a rigid generic parameter `T` are unchecked
- Where: `infer/arith.rs` (operand class "other" → `Extern`, no diagnostic; old C12 path) and
  `infer/builtins.rs` `member_result` fallthrough → `Extern`.
- Triggers: `tc_generic_param_arith.tg`
  ```togi
  fn bad<T>(x: T) -> Int = x + 1
  console.log(bad('s'))        // prints "s1", typed Int
  ```
  `tc_generic_param_member.tg`: `fn bad<T>(x: T) -> Int = x.length` / `bad(1)` → `undefined` typed Int.
  (`fn bad<T>(x: T) -> Int = x` is correctly rejected, so only the Extern fallbacks leak.)

### N4 [critical] [reproduced] Or-pattern alternatives may bind one name at different types; the binding takes one alternative's type
- Where: or-pattern binding in `infer/bind.rs` / `infer/patterns.rs` (no cross-alternative
  type equality check; only the *names* are compared).
- Triggers: `tc_or_pattern_types.tg`
  ```togi
  let r: Result<Int, String> = Ok(1)
  let k: String = match r { Ok(v) | Err(v) => v }
  console.log(k.length)        // undefined: k is 1
  ```
  `tc_or_pattern_types2.tg`: enum `A { v: Int } | B { v: String }` and tuple `(a, _) | (_, a)`.

### N5 [critical] [reproduced] Refutable pattern in `for` is accepted
- Sibling of old C8 (`let Some(x) = None`, still open). `tc_for_refutable.tg`:
  ```togi
  let opts: Array<Option<Int>> = [Some(1), None]
  for Some(x) in opts { let n: Int = x
    console.log(n + 1) }       // prints 2, NaN
  ```

### N6 [critical] [reproduced] `let … else` whose else block falls through is accepted when the block has no tail expression
- `tc_let_else_fallthrough.tg`:
  ```togi
  fn f(o: Option<Int>) -> Int {
    let Some(x) = o else { console.log('none') }
    x
  }
  console.log(f(None))         // none / undefined
  ```
  An else block ending in a value (`else { 0 }`) is rejected ("expected Never, found Int"), so
  the divergence check only looks at the tail expression's type; a block ending in a statement
  or an empty block `else { }` passes (the latter not yet separately run — the `console.log`
  form is).

### N7 [major] [reproduced] Type-test pattern with any unknown PascalCase name is accepted and emitted as `instanceof Name`
- `tc_typetest_int.tg`: `match u { Int(i) => i, _ => -1 }` on `u: Unknown` → check ok →
  `ReferenceError: Int is not defined`. Same for an undeclared `Foo(i)`
  (`tc_typetest_unknown_ctor.tg`), where `i` additionally flows to `String`. On a `Number`
  subject `Int(i)` gives a bogus "unreachable arm" warning and then the same crash.
  Docs list only `String/Number/Bool/Array` as type tests; `Int(i)` is the natural thing to
  write under ADR-0017.

### N8 [major] [reproduced] Arithmetic on `Option`/"other" operands is `Extern`, and TS `number` then satisfies `Int`
- `tc_option_div_int.tg`: `let n: Int = Some(1) / 2` and `let m: Int = Some(3) * 0.5` →
  check ok → `0.5 1.5`. (Struct/tuple operands are caught by shadow-TS; `Option<Int>` literal
  operands are not.) Extends old C12.

### N9 [major] [reproduced] Effects of closures passed to `String.replace`, `Map.forEach`, `Set.forEach`, and Extern callees are dropped
- Old C15 family, still open, plus core-type instances. `tc_effect_lost_string_replace.tg`,
  `tc_effect_lost_map_foreach.tg`, `tc_effect_lost_promise_then.tg`: exported functions
  declared without `Log` pass check; at runtime `$h.Log` is undefined (in the forEach case the
  closure's `$h` parameter receives the Map itself). 38 other built-in higher-order members
  (map/filter/reduce/sort/find/some/every/flatMap/Option+Result combinators, pipes, `>>`,
  guards, spreads, index, template holes, method values) were probed and propagate correctly.

### N10 [minor] [reproduced] A pattern naming a variant of a different enum is accepted
- `tc_foreign_variant_pattern.tg`: `match (a: A) { B::Z => 1, B::X { v } => v.length, _ => 0 }`
  passes with no diagnostic (arms are dead; `v` is typed from `B`).

### N11 [minor] [reproduced] False rejection with a nonsensical message: `Unknown` argument to an unannotated closure parameter
- `tc_unknown_to_closure_false_reject.tg`: `let g = (x) => 1; g(u)` with `u: Unknown` →
  "expected Unknown, found Unknown". `assign.rs:22` rejects a found `Unknown` before the
  variable-binding arm at `:32`.

### N12 [minor/major] [reproduced] A module-level `fn` may rebind a module-level `let mut` and stays pure
- `tc_module_mut_from_fn.tg`: `let mut n = 1; fn set() -> () { n = 2 }` passes; `set` has an
  empty row. Closures are forbidden to do this (ADR-0006); named functions are not, so a
  "pure" function can be stateful.

## Old findings re-verified on this commit (beyond the coordinator's list)

| Old id | Status | Evidence |
|---|---|---|
| C2 hoisted local fn called before definition | still present | [reproduced] `tc_old_c2.tg` → `$h` undefined TypeError |
| C4 handler clause param annotation unchecked | still present | [reproduced] `tc_old_c4.tg` prints `x1` |
| C4 `return(x: String)` clause | still present | [reproduced] `tc_old_c4b.tg` prints `undefined` |
| C6 module let with Unknown/Extern fresh per use | still present (see N2) | [reproduced] `tc_old_c6.tg` prints `a1 []` |
| C11 enum field / `Result.value` / member on variable | still present | [reproduced] `tc_old_c11*.tg` |
| C11 member on Int/Bool/tuple | now caught by shadow-TS (`togi/extern-type-error`) | [reproduced] scratch o_c11d |
| C12 arithmetic on "other" | partly: struct/tuple caught by shadow-TS; `Some(3) * 2`, `x - [1]` in a closure still pass | [reproduced] `tc_old_c12.tg` |
| C13 `m[k]` on Map, OOB array/string index | still present | [reproduced] `tc_old_c13.tg` prints `undefined undefined undefined` |
| C14 patterns on Unknown | still present | [reproduced] `tc_old_c14.tg` prints `NaN q1`; `tc_typetest_array_fresh.tg` |
| C15 closure to Extern loses row | still present | [reproduced] `tc_old_c15.tg` |
| M1 local fn declared row ignores row vars | still present | [reproduced] `tc_old_m1.tg` |
| M2 `return` inside handler clause | still present | [reproduced] `tc_old_m2.tg` prints `x1` |
| M3 Int can be NaN, `z == z` false | still present | [reproduced] `tc_old_m3.tg` prints `NaN NaN false` |
| M4 field/index assignment via immutable binding | still present | [reproduced] `tc_old_m4.tg` |
| M5 `sort` result aliases receiver | still present | [reproduced] `tc_old_m5.tg` prints 3 |
| M6 builtin members accept missing args | still present | [reproduced] `tc_old_m6.tg` |
| M10 literal union not assignable to `String` (false rejection) | still present | [reproduced] `tc_old_m10.tg` |
| C16 nominal covariance (`Sink<Int>` as `Sink<Number>`) | still present | [reproduced] `tc_nominal_covariance_sink.tg` prints 0.5 |

(more below as the audit continues)

### N2 addendum [reproduced]
`tc_toplevel_new_map.tg`: the cheatsheet's own `new Map([['a', 1]])` is inferred
`Map<Unknown, Unknown>` (`togi check --types`), so at top level every later use is fresh:
`let k: Int = m.get('zz')` passes (k is `undefined`) and `m.delete('a')` on the immutable
binding passes (the mutating-method gate at `infer/builtins.rs:44-60` never sees a `Map`).
`new Map([('a', 1)])` infers `Map<String, Int>` and is gated correctly.

### N6 addendum [reproduced]
`tc_let_else_empty.tg`: `let Some(x) = o else { }` then `x + 1` → check ok, prints `NaN`.

### N13 [major] [reproduced] `for mut x in xss` mutates elements of an immutable collection
- `tc_for_mut_alias.tg`: `let xss = [[1]]` / `for mut x in xss { x.push(2) }` → check ok,
  `xss` is `[[1, 2]]`. A `mut` pattern binding in `for` is not copied (a `mut` parameter is),
  so ADR-0006 value semantics is broken through an immutable `let`.

### N14 [major] [reproduced] A mutating built-in taken as a member value is unbound and ungated
- `tc_method_value_unbound.tg`: `let p = xs.push` / `p(2)` passes check (also on an immutable
  `ys`), then `TypeError: Cannot convert undefined or null to object` — the member value is
  emitted as a bare `xs.push` with no receiver. User-type method values bind the receiver
  (syntax.md); built-in members do not, and the `mut` gate in `apply_mutating_collection_call`
  only looks at call syntax.

### N15 [major] [reproduced] Spread is unchecked in array literals and in record literals after a field
- `tc_array_spread_unchecked.tg`: `let xs: Array<Int> = [...['a'], 1]` and
  `let ys: Array<Int> = [...'abc']` pass; runtime `['a', 1]`, `['a','b','c']`.
- `tc_record_spread_after_field.tg`: `let u = { a: 1, ...{ a: 'x' } }` / `let n: Int = u.a` → `x`.
  (A spread *before* the field is typed correctly — scratch h17.)
- `tc_record_spread_missing.tg`: `let u: { a: Int, b: Int } = { ...{ a: 1 } }` passes (old C9, still open).
  Record spread: `infer/record.rs`; array literal: `infer_array` in `infer/expr.rs`.

### N16 [minor] [reproduced] `==` on containers of a struct without `#[derive(Eq)]` is accepted and is not structural
- `tc_eq_without_derive_in_container.tg`: `P { x: 1 } == P { x: 1 }` is rejected (good), but
  `[P{..}] == [P{..}]`, `Some(P{..}) == Some(P{..})`, `{ p: P{..} } == { p: P{..} }` pass and
  evaluate to `false`. The derive check does not recurse into type arguments/fields.
  Also `[f] == [g]` on arrays of functions passes.

### N17 [minor] [reproduced] Ordering operators accept Bool, records, tuples, Option
- `tc_ordering_non_numeric.tg`: `true < false`, `{ a: 1 } < { a: 2 }` (false — compares
  "[object Object]"), `Some(1) < Some(2)`, `(1, 2) <= (1, 3)`, `[1] < [2]` all pass.

### Old C14 addendum [reproduced]
`tc_unknown_record_ok_pattern.tg`: `match u { { a, b } => a + b, _ => 0 }` on `Unknown`
returns `'xy'` as `Int`; `match u { Ok(v) => v, _ => 0 }` returns `'s'` as `Int`.

### Probed and found sound (operators / literals)
Int vs Number for `/`, `%` with a float, `**` (always Number), unary minus, `!`, `&&`,
mixed String/Int `+`, BigInt mixing, `==` across types, `==` on generic `T` (rejected per
ADR-0025), unsafe integer literals in let / pattern / index / hex, `1.0` and `1e3` as Int
(rejected), `Option`/`Result` wrapping, `?` against the return type (5 variants), nominal
vs record (ADR-0021), newtype vs base type, arity checks, function-arity subtyping,
record literal duplicate/override typing, if/match/array joins of Int and Number (join is Number).

### N18 [critical] [reproduced] A closure's parameter annotations and arity are not checked against the expected function type
- Where: `infer/closures.rs:68-82`. With an expected function type, an annotated parameter
  takes its own annotation (`body_type(...)`) and nothing compares it with
  `expected_params[index]`; a parameter beyond the expected arity gets `self.fresh()`. The
  closure is then treated as already checked against the expected type. (A closure bound to a
  name first and passed later *is* checked: scratch j02.) Same shape as old C4 for handler
  clauses.
- Triggers:
  - `tc_closure_param_annotation.tg`:
    `let f: fn(Int) -> Int = (s: String) => s.length` / `console.log(f(1))` → check ok, `undefined`.
  - `tc_closure_param_annotation_builtin.tg`: `xs.map((s: String) => s.length)` on `Array<Int>`
    inside a closure, and `o.map((s: String) => s.length)` on `Option<Int>` → ok, `[undefined] undefined`.
  - `tc_closure_param_annotation_generic.tg`:
    `fn apply<A, B>(f: fn(A) -> B, a: A) -> B = f(a)` /
    `let n: Int = apply((s: String) => s.length, 5)` → ok, `undefined` typed Int.
  - `tc_closure_param_annotation_compose.tg`: `compose((n: Int) => 'x', (n: Int) => n + 1)` → `x1`.
  - `tc_closure_param_annotation_arg.tg`: `ap((xs: Array<Int>) => xs.length)` where
    `ap(f: fn(Int) -> Int)` → ok, `undefined`.
  - `tc_closure_extra_params.tg`: `let f: fn(Int) -> Int = (a, b) => a + b.length` → check ok,
    runtime TypeError (`b` is undefined).
  - Some direct-argument forms are rejected only by shadow-TS (`TS2339` on the body), i.e. by
    luck of what the body does, not by togi's own check (scratch j01, j04, k03).
- Fix: after lowering an annotated closure parameter, require
  `assignable(annotation, expected_param)` (contravariant), and reject closures with more
  parameters than the expected type.

### N19 [major] [reproduced] Generic nominal types may be written without (or with the wrong number of) type arguments
- Where: `signatures/lower.rs` `lower_reference` (no arity check); `nominal_as_record` /
  `instantiate_fields` then leaves fields unconstrained.
- `tc_missing_type_args_struct.tg`: `let a: Box = Box { v: 1 }` / `let n: String = a.v` inside a
  function → check ok, `n.length` is `undefined`. `tc_missing_type_args_enum.tg` same through a
  `match`. In *signature* positions shadow-TS happens to reject (`TS2314`), in `let`
  annotations nothing does. `Array`, `Option`, `Map<String>`, `Result<Int>` without arguments
  silently become `…<Unknown>` (safe but undiagnosed).
- `tc_type_args_on_primitive.tg` [minor]: `fn f(x: Int<String>)`, `String<Int, Int>` accepted.

### N20 [major] [reproduced] False rejection: a generic module function can be used at only one instantiation per function body
- Where: `infer/lookup.rs:457-465` — `lookup()` stores the *instantiated* type returned by
  `module_binding()` → `module_fn_type()` → `instantiate_signature()` in `self.module_lets`,
  so the second reference in the same body reuses the first call's inference variables.
- `tc_generic_fn_instantiated_once.tg`:
  ```togi
  fn id<T>(x: T) -> T = x
  fn main() -> () with Js {
    let a = id(1)
    let b = id('s')      // error: expected Int, found String (parameter `x` of `id`)
    console.log(a, b)
  }
  ```
  Also `(id(1), id('s'))` in one expression (`tc_generic_fn_instantiated_once2.tg`),
  `dup(dup(1))`, `wrap(wrap(1))`, `1 |> id` then `'s' |> id`. Works: at top level (each
  statement is its own body), with turbofish, and for generic methods / associated functions
  (scratch n09). Every non-trivial program that uses a generic helper twice in a function
  hits this.

### N21 [minor] [reproduced] Handler clause arity is not checked
- `tc_handler_clause_arity.tg`: for `fn log(m: String) -> ()`, the clauses `log(m, extra) => ()`
  and `log() => ()` both pass (`infer/handle.rs`, clause parameter binding).

### N22 [minor] [reproduced] Super-linear check time on nested calls / pipes
- `id(id(…(1)…))` nested 100 deep: 2.0 s; 200: 8.0 s; 400: 26.5 s (`tc_perf_nested_calls_400.tg`;
  same for a non-generic callee). `1 |> inc |> inc …` ×100: 1.0 s; ×400: 13.1 s
  (`tc_perf_pipe_400.tg`). Method chains (`.map(...)` ×400: 0.11 s), 2000 sequential lets,
  400-arm matches and 400-way `if` chains are linear. Which stage is quadratic/cubic was not
  isolated (measured on `togi check` as a whole).

### Robustness: no panic or hang found
Tuples of 12/16/20 `Bool` with diagonal patterns, 10-tuples of a 4-variant enum, a 14-wide
`true | false` or-pattern product, 80 distinct array-length arms, self-referential struct /
enum, cyclic aliases (`togi/cyclic-type-alias`), `x => x(x)`, 2000-deep closures/arrays/types
(clean "nesting exceeds maximum depth of 3072" error) all returned in < 0.3 s without a
crash. (`togi check … | head` exits 101 when the pipe closes early — a CLI stdout-write panic,
outside this area.)

### N23 [critical] [reproduced] Top-level shadowing: a later reference resolves to the *first* top-level `let` of that name
- Where: `infer/lookup.rs:476-513` (`module_binding`) walks `self.tree.items` from the start
  and returns the first item that binds `name` (annotation first, then inferred type); it
  never picks the nearest preceding binding. Codegen binds the latest one.
- `tc_toplevel_shadow_first_wins.tg`:
  ```togi
  let x: Int = 1
  let x = 'a'
  let y: Int = x
  fn f() -> Int = x
  console.log(y, f())      // check ok; prints "a a"
  ```
  `tc_toplevel_shadow_first_wins2.tg`: `let x = 'a'` / `let x = x.length` / `fn f() -> String = x` → prints `1`.
  Inside a function body shadowing is typed correctly (scratch p13). syntax.md explicitly
  allows shadowing ("A later `let` with the same name shadows the earlier one").

### N24 [major] [reproduced] Destructuring patterns that do not fit the subject bind `Extern`
- Where: `infer/bind.rs:249-252` (`tuple_elem_types`: index past the tuple → `Extern`),
  `bind.rs:264-273` (`record_field_type`: missing field → `Extern`; nominal miss → `Extern`),
  `bind.rs:262` (`_ => vec![Extern; n]`).
- `tc_tuple_pattern_arity.tg`: `let (c, d, e) = t` with `t: (Int, Int)`, return `e` as `String`
  → check ok, `undefined`.
- `tc_record_pattern_missing_field.tg`: `match r { { a, b } => b, _ => 's' }` on `{ a: Int }`
  returning `String` → only an "unreachable arm" warning, runtime `undefined`.
- `tc_record_pattern_missing_field_struct.tg`: `let { x, y } = p` on `struct P { x: Int }`.
  Also `let (a, b) = xs` / `let { length, nope } = xs` on `Array<Int>` (scratch q17).
- `tc_ill_typed_literal_patterns.tg` [minor]: `match (n: Int) { 'a' => …, true => … }`,
  `Some('a')` and `Ok(v)` against `Option<Int>`, `P { x: 'a' }` against `x: Int`, `1.5` against
  `Int`, a range against `String`, a 3-tuple pattern against a pair — all accepted with at
  most an unreachable-arm warning; no type error for the pattern.

### Code locations for the pattern findings above
- N4 (or-patterns): `infer/bind.rs:67-70` binds every alternative against the subject; the
  last alternative's binding type wins and alternatives are never unified.
- N5 / old C8: refutability is only checked for parameter patterns
  (`infer/lets.rs:74-76`, `infer/analyze.rs:27`); `process_for` and plain `let` never call it.
- N6: `infer/lets.rs:47-49` — `let _ = self.infer(else_id, Some(&Type::never()))`; the result
  is discarded, so only an else block whose *tail expression* mismatches `Never` is reported.
- N7: `infer/bind.rs:225-241` — `Int`/`BigInt` are typed as type tests (codegen has no test
  for `Int` and emits `instanceof Int`), and any other name falls to `_ => Type::extern_()`.
- Old C14: same block, `Array(xs)` → `Array<fresh>`, `Map`/`Set` likewise.

### C11 addendum [reproduced]
`tc_method_on_inferred_param_crash.tg`: `let f = (x) => x.show()` then `f(B { n: 's' })` with
`fn B::show(self)` passes check and crashes (`x.show is not a function`): a dot call on an
inference variable is typed `Extern` and emitted as a JS member call, although methods compile
to `B$show(x)`.

## Refuted hypotheses (probed, behaved correctly)
- Record field mutation through a wider parameter type (`fn f(r: { a: Number }) { r.a = 0.5 }`
  called with `{ a: 1 }`): caller's record unchanged (scratch a03).
- Nested-array covariance + `b[0].push(0.5)`: rejected ("non-binding receiver").
- `let mut cache = None` / `let mut xs = []` / `Ref::new(None)` *inside a function*: correctly monomorphic.
- Local closure let-polymorphism (`let id = x => x` used at two types in a function): rejected.
- Join of `Int` and `Number` in `if` / `match` / array literal: result is `Number`.
- `handle` leaking a closure's latent effect (`handle (() => log('x')) {…}` then call): effect kept.
- Effect loss through pipes, `>>`, method values, `Type::method` values, struct fields of
  function type, arrays of closures, effect-variable HOFs, template holes, guards, index,
  spread, loop headers, 38 built-in higher-order members: all propagate.
- `return`/`?` typing, `ctl` clause / `resume` typing, handler missing/unknown clause.
- Generic rigid parameters: `fn f<T>(x: T) -> Int = x`, `let y: T = 1`, `t[1]` on `(A, B)`: rejected.
- Cyclic aliases, self-referential nominals, exhaustiveness blow-ups: no hang/panic.
- Closure rebinding a captured `let mut` (also from a local `fn`): rejected.
- Mutating methods on immutable `Array`/`Set`/typed `Map` bindings, on parameters, on
  `r.xs` receivers: rejected.

## Done well
- Effect-row propagation through the built-in member table, pipes, composition and method
  values is thorough; of ~55 effect probes only the non-table callbacks (N9) leaked.
- Exhaustiveness/usefulness is fast and precise (tuple/enum products, array lengths,
  guards never count, nested Option, record patterns, witness printing).
- Int/Number operator typing and the unsafe-integer-literal rule hold in every position tried.
- Nominal vs structural separation (ADR-0021), newtype opacity, `?` rules, `==` rules for
  direct operands, Option/Result nesting are enforced with good messages.
- Occurs check and cyclic-alias detection prevent non-termination; no reachable
  `unwrap`/`expect`/`unreachable!` panic was found in `infer/`, `ty/`, `signatures/`.

## Not covered
- `pkg_interface.rs` (only grepped for panics: the `unwrap()`s at 1204-1214 are guarded by
  `args.len()` checks), `signatures/**` beyond `lower.rs` record/union/reference lowering,
  `ty/display.rs`, `ty/tests.rs`.
- Line-by-line reading of `lookup.rs` (6k lines), `apply.rs`, `module_diag.rs`; most findings
  here are black-box reproductions with the code location traced afterwards.
- Cross-module behaviour (imports of generic functions, exported lets — old M9), `.tgx`/JSX
  prop checking, default field values (none found in the grammar), where-refinements,
  contracts, taint/provenance, termination, JsArray/JsMap, `as`/unsafe (other reviewer).
- Old M7/M8/M11 (pkg_interface FS access/parser, JsArray lowering) not re-verified.
- Which pipeline stage causes the N22 slowdown.

## Summary counts
Critical 8 new (N1, N2, N3, N4, N5, N6, N18, N23; old criticals still open are listed in the table above),
major 9 (N7, N8, N9, N13, N14, N15, N19, N20, N24), minor 7 (N10, N11, N12, N16, N17, N21, N22).
Old findings: every one re-tested (C2, C4, C6, C11, C13, C14, C15, C16, M1–M6, M10) is still
present; only member access on Int/Bool/tuple and arithmetic on struct/tuple operands are now
caught, and only via shadow-TS.
