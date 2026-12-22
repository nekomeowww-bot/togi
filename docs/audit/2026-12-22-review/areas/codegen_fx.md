# togi review v2 — area: togi_codegen effects / closures / derive / items / modules

Commit 64c0503. All `[reproduced]` items were run with `bin/togi build` + Node v26.15.1.
Repro programs: `repro/gf_*`. Each passes `togi check`/`build` unless noted.
(Report is written incrementally; sections at the end list coverage and refuted items.)

## Critical

### F1. Effect-polymorphic closures leak as generator objects (old C5, static claim (a)) — STILL PRESENT [reproduced]
- Where: `crates/togi_codegen/src/closures.rs:359` (`is_gen = expr_performs_ctl(id) || expr_row_has_var(id)`), also `:99` for local `fn`; `effects/mod.rs:317-349` (`delegate_if_gen` only bridges at togi call sites).
- What: a closure whose row has an open effect variable is emitted as `function*`. When it is handed to a JS/builtin higher-order method (`filter`, `map`) or returned, nothing drives it.
- Trigger (`gf_a_poly_closure_leak.tg`):
  ```togi
  fn filterEff<T, e>(xs: Array<T>, p: fn(T) -> Bool with e) -> Array<T> with e = xs.filter(x => p(x))
  console.log(filterEff([1, 2, 3], x => x > 1))          // [ 1, 2, 3 ]  (expected [2, 3])
  fn mapEff<T, U, e>(xs: Array<T>, f: fn(T) -> U with e) -> Array<U> with e = xs.map(x => f(x))
  console.log(mapEff([1, 2, 3], x => x + 1))             // [ Object [Generator] {}, x3 ]
  fn compose<A, B, C, e>(f: fn(A) -> B with e, g: fn(B) -> C with e) -> fn(A) -> C with e = x => g(f(x))
  console.log(compose(inc, dbl)(1))                      // Object [Generator] {}  (expected 4)
  ```
- Partial fix since v1: a closure that *concretely* performs a `ctl` effect passed to JS is now rejected (`togi/effect-mismatch: a function performing ctl effect Ask cannot be handed to JavaScript`). The effect-variable case is not covered by that check.

### F2. `with e` instantiated with `Async` yields Promises as values (old C6 part 2) — STILL PRESENT [reproduced]
- Where: `effects/mod.rs:191-293` (`poly_result_check`/`poly_call_expr` only recognise generators / async generators, not Promises).
- Trigger (`gf_e4_poly_async_promise_leak.tg`): `fn twice<e>(f: fn(Int) -> Int with e) -> Int with e = f(1) + f(2)`; `twice(load).await` with `fn load(n: Int) -> Int with Async + Js` prints `[object Promise][object Promise]`; a loop-based `mapEff([1, 2], load).await` prints `[ Promise { <pending> }, Promise { <pending> } ]`. Program type-checks as `Int` / `Array<Int>`.

### F3. `derive(Decode)` / `decode::<T>` mis-decodes `Result<T, E>`: `Ok(v)` becomes bare `v`, a valid `Err(e)` makes the whole decode fail — NEW [reproduced]
- Where: `crates/togi_codegen/src/derive/decode.rs:264-266`. The Result arm returns `{ ok: true, value: _d.value }` / `{ ok: false, error: _d.value }` as the *decode outcome*, instead of wrapping the decoded Result as the outcome's `value` (`{ ok: true, value: { ok: true, value: _d.value } }`).
- Trigger (`gf_d7_decode_result_flattened.tg`):
  ```togi
  #[derive(Decode, Encode)]
  struct R { r: Result<Int, String> }
  R::decode(JSON.parse(r'{"r": {"ok": true, "value": 1}}'))   // { ok: true, value: { r: 1 } }   <- r is 1, not Ok(1)
  // match v.r { Ok(n) => ..., Err(e) => ... } then takes the Err arm with e = undefined
  R::decode(JSON.parse(r'{"r": {"ok": false, "error": "boom"}}'))  // { ok: false, error: 'boom' }  <- decode fails
  R::decode(R::encode(R { r: Err('boom') }))                   // { ok: false, error: 'boom' }  (round trip broken)
  decode::<Array<Result<Int, String>>>([Ok(5), Err('e')] as JSON) // { ok: false, error: 'e' }
  ```
- Impact: the decoder (the ADR-0004 trust boundary) produces a value that does not inhabit the target type; an attacker-supplied `{"ok": false, "error": <anything matching E>}` is also indistinguishable from a decode error message.

### F4. A `ctl` operation performed inside a handler clause is called without `resume` (old C9) — STILL PRESENT [reproduced]
- Where: `closures.rs:383-427` (`lower_clause_arrow` passes `is_gen = false`), so the op lowers to a plain `$h.Outer.outer()` call.
- Trigger (`gf_e1_ctl_in_clause.tg`): `fn f() -> Int with Outer { handle comp() { ask() => resume(outer()) } }`, handled by `outer() => resume(41)` → `TypeError: resume is not a function`.

### F5. `return` / `?` inside a `ctl`-handled expression return from the generator wrapper, not the function (old C10) — STILL PRESENT [reproduced]
- Where: `effects/ctl_drive.rs` (`ctl_wrapper_function` wraps the handled expression in `function*(){…}`); `return`/`?` lower to a plain `return` in that wrapper.
- Trigger (`gf_e2_return_in_ctl_handled_expr.tg`):
  `let n = handle useAsk(parse(s)?) { ask() => resume(1) }; Ok(n + 1)` → `f('no')` returns `{ ok: true, value: '[object Object]1' }` (expected `Err('bad')`); `handle useAsk(if b { return 99 } else { 1 }) {…}; n + 1000` → `g(true)` = 1099 (expected 99).
- Same family, in clauses (`gf_e6_question_in_ctl_clause.tg`): `handle comp() { ask() => resume(p(s)?) }` then `Ok(n + 1000)` → `{ ok: true, value: '[object Object]1000' }`. (Known h_c1 covers `return` in a clause; `?` is the same hole.)

### Known critical, re-confirmed by the coordinator (not re-run): nested `ctl` handlers lose the clause continuation (g_c4), Decode accepts anything for literal unions (g_c8), `return` in a clause becomes the op result (h_c1).
- Additional variants I ran: the async trampoline has the same g_c4 bug (`gf_e8_async_ctl_nested.tg`: expected 1010, got 101) [reproduced]; `decode::<'a' | 'b'>(42)` → `Ok(42)` and `decode::<Int | String>(true)` → `Ok(true)` (`gf_d5_decode_union_passthrough.tg`) [reproduced] — `decode.rs:277` fallthrough, `togi_types/src/infer/contracts.rs:70-77,106-109` accept `Literal`/`Union`/`Never`.

## Major

### F6. `ctl` trampoline recursion: stack overflow after ~2.5–3k operations (old M3, static claim (b)) — STILL PRESENT, worse than estimated [reproduced]
- Where: `effects/ctl.rs:91-155` (`ctl_resume_arrow` → `$drive`), `effects/ctl_drive.rs` (`$drive` calls the clause, the clause calls `resume`, `resume` calls `$drive`).
- Trigger (`gf_b_ctl_stack_overflow.tg`): `for _ in 0..n { s += ask() }` under `ask() => resume(1)`: n = 2500 works, n = 3000 → `RangeError: Maximum call stack size exceeded` (default Node stack).

### F7. `break` / `continue` in a handler clause compile to a JS SyntaxError (static claim (c)) — STILL PRESENT [reproduced]
- Where: `crates/togi_hir/src/lowering/control.rs:128-132` (clause bodies are lowered without resetting loop depth, so `check_in_loop` at `:353-360` accepts them); the clause is then emitted as an arrow.
- Trigger (`gf_c_handler_continue.tg`): `for i in 0..3 { let n = handle compute() { ask() => { if i == 1 { continue } 5 } } … }` → `togi build` succeeds, Node: `SyntaxError: Illegal continue statement: no surrounding iteration statement` (whole module fails to load).

### F8. Runtime "is this a generator" test is duck-typed on `.next` (old C6 part 1) — STILL PRESENT [reproduced]
- Where: `effects/mod.rs:191-218`.
- Trigger (`gf_e3_poly_next_ducktype.tg`): `struct Cursor { next: fn() -> Int }`; `fn apply<T, U, e>(f: fn(T) -> U with e, x: T) -> U with e = f(x)`; `apply(x => Cursor { next: () => x }, 7)` → `TypeError: yield* (intermediate value) is not iterable`.

### F9. Dot-call / method value of an effect-polymorphic method returns a Generator (old M4) — STILL PRESENT [reproduced]
- Where: `effects/mod.rs:183-185,341-345` (`callee_is_poly_named` is not set for dot calls / method values).
- Trigger (`gf_e7_poly_method_generator_leak.tg`): `fn Box::apply<e>(self, f: fn(Int) -> Int with e) -> Int with e = f(self.v)`; `b.apply(x => x + 1)` prints `Object [Generator] {}`; `Box::apply(b, x => x + 1)` prints 2; `let g = b.apply; g(x => x + 5)` prints `Object [Generator] {}`.
- Side observation (types area): a `ctl` closure cannot be passed to such a method at all (`expected fn(Int) -> Int with e, found a function performing Ask`), i.e. method-level effect variables are not instantiated.

### F10. Handlers are keyed by effect *name*; two same-named effects from different modules collide through an effect variable — NEW [reproduced]
- Where: `effects/mod.rs:407-419` (request `{ effect: '<name>' }`), `effects/handle.rs:96-103` (evidence object keyed by name), `effects/ctl.rs:38-47` (`$handled` name array). The type checker only rejects the collision when both effects appear in one *visible* row (`togi_types/src/infer/handle.rs:125`, `runner.rs:1180`).
- Trigger (`gf_same_name_effects/src`): `a.tg` exports `effect Ask { ctl ask() -> Int }`, `b.tg` exports `effect Ask { ctl ask() -> String }`. `main.tg`: `export fn run<e>(f: fn() -> String with e) -> String with e = handle body(f) { ask() => resume(1) }` (handles a's `Ask`); `top.tg`: `handle run(compB) { ask() => resume('hello') }`. Type-checks; at runtime b's `ask()` is answered by a's handler with `1` → `TypeError: (intermediate value).toUpperCase is not a function`. A String-typed operation received an Int: type-unsound.

### F11. Structural `==` is wrong for nested `Option` around a type with an all-`None` shape, and throws for nested `Option<Array>` — NEW [reproduced]
- Where: `derive/eq_expr.rs:80-135` and `derive/eq_helper.rs:109-118`: the inner comparison of `Option<Option<T>>` reuses the same operands without decoding the nested-`None` marker symbol (ADR-0015), so the marker flows into `T`'s comparison.
- Triggers:
  - `gf_q1_eq_nested_option_set_union.tg`: `#[derive(Eq)] struct P { x: Option<Int> }`; `Some(None) == Some(Some(P { x: None }))` (type `Option<Option<P>>`) → `true` (`P$eq(symbol, {x: undefined})` compares `symbol.x === undefined`).
  - `gf_q2_eq_nested_none_typeerror.tg`: `let c: Option<Option<Array<Int>>> = Some(None)`; `c == d` (both `Some(None)`) → `TypeError: c.every is not a function`.

### F12. `Set` / `Map` structural equality is not symmetric (old M7) — STILL PRESENT [reproduced]
- Where: `derive/eq_expr.rs:324-369` (and `:371-432`), `derive/eq_helper.rs:175-203`: size check + one-directional containment.
- Trigger (`gf_q1…`): `s1 = new Set([P{x:Some(1)}, P{x:Some(1)}])`, `s2 = new Set([P{x:Some(1)}, P{x:Some(2)}])` → `s1 == s2` is `true`, `s2 == s1` is `false`.

### F13. Derived decoder for a recursive type overflows the stack on a ~44 KB JSON document — NEW [reproduced]
- Where: `derive/derived.rs:345-433` + `derive/decode.rs:113-129` (plain recursion, no depth bound, and the failure is a thrown `RangeError`, not `Err`).
- Trigger (`gf_d6_decode_types.tg` + `gf_d8_recursive_decode_overflow.mjs`): `#[derive(Decode)] struct Tree { kids: Array<Tree> }`; `Tree$decode(JSON.parse('{"kids":['.repeat(4000) + …))` → `RangeError` (depth 2000 is fine; `JSON.parse` itself accepts depth 8000). A `Result`-returning boundary function throws on attacker-controlled input.

## Minor

### F14. Derived method names collide with user methods (old m5) — STILL PRESENT [reproduced]
- Where: `derive/derived.rs:354` etc. (`{name}$decode`), no diagnostic.
- Trigger (`gf_q3_derived_name_collision.tg`): `#[derive(Eq, Decode)] struct P { x: Int }` + `fn P::decode(raw: Unknown) -> Int = 1` builds, Node: `SyntaxError: Identifier 'P$decode' has already been declared`.

### F15. Derived decoders read each input property several times and keep array holes — NEW [reproduced, JS harness]
- Where: `derive/decode.rs:64-65` (`check` re-reads `expr` for test and value), `:109,126` (`.map` over a sparse array keeps holes; `_ds.every` skips them).
- Trigger (`gf_d6_hostile_inputs.mjs`): an object whose `id` getter returns `1` twice then `'evil'` decodes to `{ id: 'evil' }` for `id: Int`; `tags: [1, , 3]` decodes to an `Array<Int>` containing `undefined`; `Set<Int>` from `[1, , 2]` contains `undefined`. Not reachable from `JSON.parse` output; reachable from any JS caller handing an `Unknown`.
- Also: inherited (prototype) properties are accepted as fields (harmless: the result is a fresh object).

### F16. Refinement aliases are not checked on decode [reproduced]
- `type NonNeg = Int where 0 <= self`; `#[derive(Decode)] struct A { n: NonNeg, … }` accepts `n: -5`; `decode::<NonNeg>(-7)` → `Ok(-7)` (`gf_d1_decode_refinement_unchecked.tg`). `docs/syntax.md:1738` says a refined type "behaves as its base type elsewhere", so this is by (documented) design, but it means the decode boundary cannot be used to establish a refinement. `#[invariant]` on structs *is* checked on decode (`derived.rs:377-430`).

### F17. `==` on a union type falls back to reference equality [reproduced]
- `let u1: Int | Array<Int> = [1]; let u2: Int | Array<Int> = [1]; u1 == u2` → `false`, while `[1] == [1]` → `true` (`derive/eq_expr.rs:76`).

### F18. In-band `forward` / `__togi_async_gen` signalling (old m3) — STILL PRESENT [code-confirmed]
- The emitted helper still tests `e && e.forward` on any caught value and `throw { forward: req }` (see emitted `_togi_ctl_handle` in any ctl build; `effects/ctl_drive.rs` `ctl_catch_clause`). A user exception object with a truthy `forward` property thrown through a `ctl` handle is reported as `unhandled effect undefined::undefined` or re-yielded as a request.
- Calling `resume` after the clause returned reports "resume called more than once" (misleading text) — one-shot enforcement itself works (see Refuted).


### F19. Entry copies for handler-clause / closure / combinator parameters are shallow: nested mutation still reaches the caller (old M1, focus item 4) — STILL PRESENT for nested values [reproduced] (Major)
- Where: `items.rs:441-499` (`param_entry_copies` → `entry_copy_statement`, one-level `{...p}` / `[...xs]`), handler clauses via `closures.rs:255-263`.
- Trigger (`gf_v1_shallow_entry_copy.tg`): `struct In { x: Int }`, `struct P { inner: In, xs: Array<Int>, n: Int }`.
  - `fn`-effect clause `log(p) => { p.n = 99; p.inner.x = 99 }` → caller sees `p.n == 1` (copied) but `p.inner.x == 99`.
  - `ctl` clause `take(p) => { p.inner.x = 99; resume(p.n) }` → caller's `p.inner.x == 99`.
  - closure `(q: P) => { q.n = 5; q.inner.x = 5; q }` → `p0.inner.x == 5`.
  - `ps.map(e => { e.n = 7; e.inner.x = 7; e })` → `ps[0].inner.x == 7`.
  - `let a = ps[0]; a.inner.x = 42` → `ps[0].inner.x == 42`.
- The top-level field (`n`) is protected in every case, so the recent copy-on-entry commits work one level deep only. No identity-breaking copy was observed.

### F20. A struct field named `__proto__` is emitted as a bare object-literal key and sets the prototype (Minor) — NEW [reproduced]
- Where: `derive/mod.rs:201-207` (`js_key`), `derive/derived.rs:415,420` (decode), struct-literal lowering (same bare key).
- Trigger (`gf_s1_proto_field.tg`): `#[derive(Decode, Inspect, …)] struct K { __proto__: Array<Int>, constructor: Int }`; `K::decode(JSON.parse('{"__proto__": [2], "constructor": 3}'))` → `{ ok: true, value: Array { constructor: 3 } }` (no own `__proto__` field, prototype replaced by attacker data); `K::inspect` then throws `TypeError: value.__proto__.map is not a function`. Needs the program author to name a field `__proto__`; the compiler should reject or emit `['__proto__']`.
- `#[tag('ki\'nd\\')]` and other user strings in derives are escaped correctly through `js_sq` (see Refuted).

### F21. Derived `Inspect` is lossy/ambiguous (old M8 partly) — STILL PRESENT [reproduced] (Minor)
- Where: `derive/inspect.rs` (Map/Set branch uses `JSON.stringify`), `derived.rs:512-557`.
- Trigger (`gf_h1_inspect_hash.tg`): any `Map`/`Set` field renders `{}` regardless of contents; strings are unquoted (`s: 'a, s: b'` renders `H {n: 0, s: a, s: b, …}`); `Some(None)` renders the internal marker `Symbol(togi.none:1)`.

### F22. Effectful functions reached through a namespace import lose evidence and generator delegation (Critical) — NEW [reproduced]
- Where: call lowering decides on the callee expression's recorded type (`effects/mod.rs:65-94` `callee_needs_evidence` / `callee_is_gen`), which carries no row for `ns.member`; the poly marking only knows `import * as ns` bindings (`lib.rs:322-337`, `namespace_member_is_poly` `lib.rs:715-742`), not a namespace that arrives by name from `export * as ns`.
- Trigger (`gf_namespace_effects/src`: `lib.tg`, `barrel.tg` with `export * as libNs from './lib.tg'`, `main.tg`). All of these pass `togi build`:
  | Source | Emitted | Result |
  | --- | --- | --- |
  | `handle lib.getAsk() { ask() => resume(10) }` (`getAsk` is `with Ask`, ctl) | `_t1 = lib.getAsk();` (no `yield*`, no `$h`) | prints `Object [Generator] {}` instead of 11 |
  | `handle libNs.getAsk() {…}` | same | `Object [Generator] {}` |
  | `handle lib.say('hi') { log(m) => … }` (`say` is `with Log`, fn effect) | `lib.say('hi')` (no evidence argument) | `TypeError: Cannot read properties of undefined (reading 'Log')` |
  | `libNs.mapEff([1, 2], inc)` (poly, via re-exported namespace) | not driven | `Object [Generator] {}` |
  | `let g = lib.mapEff; g([1], inc)` | not driven | `Object [Generator] {}` |
  Working controls in the same file: `lib.mapEff([1, 2], inc)` (direct namespace import, driven), named import through the barrel, `export { mapEff as mapAlias }`, default export of a poly function.
- Side observation (types area, `gf_namespace_effects/main_ts7006.tg`): passing a closure literal to a namespace-qualified togi function (`lib.mapEff([1, 2], (x: Int) => x + 1)`) is rejected with `togi/extern-type-error TS7006: Parameter 'x' implicitly has an 'any' type` — the call is checked as an extern TypeScript call.

## Status of old findings (codegen.md / hir.md) in this area

| Old | Status at 64c0503 | Evidence |
| --- | --- | --- |
| C4 nested ctl loses continuation (g_c4) | still present (coordinator); async variant also | [reproduced] F-known, `gf_e8` |
| C5 / claim (a) poly closures leak generators | still present for effect-variable closures; concrete-`ctl` closure to JS now rejected | [reproduced] F1 |
| C6 duck-typed `.next`; `Async` instantiation | both still present | [reproduced] F8, F2 |
| C8 Decode literal union (g_c8) | still present; `Union` too | [reproduced] `gf_d5` |
| C9 ctl op inside a clause | still present | [reproduced] F4 |
| C10 `return`/`?` in ctl-handled expr | still present; `break`/`continue` in the handled expression not tested (no block form of `handle`) | [reproduced] F5 |
| h_c1 `return` in clause | still present (coordinator); `?` variant reproduced | `gf_e6` |
| claim (c) `break`/`continue` in a clause | still present | [reproduced] F7 |
| M3 / claim (b) trampoline recursion | still present, threshold ~2.5–3k ops | [reproduced] F6 |
| M4 poly method dot-call | still present | [reproduced] F9 |
| M5 exported poly functions are `function*` vs `.d.ts` | not re-checked (dts reviewer) | — |
| M7 Set/Map eq asymmetric | still present | [reproduced] F12 |
| M8 inspect of Map/Set | still present in derived `Inspect` | [reproduced] F21 |
| M2 invariants lowered without resolution | changed: `lower_invariant_test` now uses the module scope (`decode.rs:346-497`), still with empty type/resolution tables; not re-tested | [code-confirmed, partial] |
| m3 in-band `forward` | still present | [code-confirmed] F18 |
| m5 derived-name collision | still present | [reproduced] F14 |
| Decode of generic params / non-derived nominals / non-String Map keys / functions / `Unknown` | FIXED: rejected at check time (`togi_types/src/infer/contracts.rs:52-135`), also for `decode::<T>` | [reproduced: diagnostics] |

## Refuted / verified correct (ran, behaved correctly)
- One-shot `resume`: `resume(1) + resume(2)` throws "resume called more than once"; a `resume` stored in an array and called after the handle finished throws the same error (`gf_e5_resume_oneshot_ok.tg`).
- Zero-shot (abort) clause inside a `for` loop, a clause that panics after `resume`, `return(x)` clause with resume and with abort (abort skips it), nested handlers for the *same* effect (inner shadows, outer gets the rest: 102), an async clause that awaits before `resume` (23): all correct.
- `ctl` ops in a `while` condition, `match` arms, behind `&&`, in `if`-expression branches, in a local closure stored in an array, in a string interpolation: correct count and values (`gf_e9_ctl_positions_ok.tg`).
- Two same-named effects in one *visible* row are rejected at check time (only the effect-variable path F10 escapes).
- Cross-module derived helpers: three `Point` types (two imported, one local) with `Eq/Encode/Decode/Inspect/Hash/Default` alias correctly (`Point$eq_2`, `Point$eq_3`); `==` on a private `#[derive(Eq)]` type leaked through a function return links via the always-exported `$eq`.
- `derive(Hash)` is consistent with `==` for `-0`/`0`, `NaN`, and insertion-order-different `Map`/`Set`.
- `#[tag('ki\'nd\\')]` (quote and backslash in the tag) is escaped correctly in encode/decode/eq/inspect.
- Decode: `Int` rejects non-integers; enum decode rejects `'constructor'`, `new String('Empty')`, `{type: 'Empty'}`; `Map<String, Int>` from `{"__proto__": 1}` yields a Map entry without pollution; nested `Option<Option<Int>>` rejects forged `Symbol.for('togi.none:5')`; struct `#[invariant]` guards are emitted in `Type$decode`.

## Done well
- The codec validation table now rejects every type the decoder cannot check structurally except literal/union/never (one remaining arm).
- Deterministic helper naming (`HelperImports`, reserved local names) and always-exported `$eq`/`$hash` make cross-module structural equality link reliably.
- Recursive `Type$eq` helpers replaced unbounded inline expansion; generic types pass comparator arrows.
- The new `effect-mismatch` diagnostic closes the concrete-`ctl`-closure-to-JS hole with a clear message.
- One-shot `resume` enforcement holds in every escape path tried.

## Not covered
- `sideEffects` computation and the same-package entry-module import boundary (they live in `togi_cli` / `togi_types`; no codegen-side experiment).
- `derive(Arbitrary)` (no such derive found in `derive/`), `.d.ts` shape of exported generator functions (old M5), JSX evidence unpacking, TCO interaction with effects, import cycles with top-level side effects, `default_hash.rs` and `inspect.rs` were exercised by experiment but not read line by line; `effects/ctl_drive.rs` was reviewed through its emitted helpers rather than line by line.
- Struct `#[invariant]` lowering correctness (old M2) was not re-tested.

## Summary counts
Critical 6 (F1, F2, F3, F4, F5, F22) plus 3 known-critical re-confirmed by the coordinator; Major 9 (F6–F13, F19); Minor 7 (F14–F18, F20, F21).
