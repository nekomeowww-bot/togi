# togi_types — newer analyses (taint/provenance, termination, escapes, boundaries)

Reviewer area: `crates/togi_types/src/infer/{runner,termination,contracts,domain,callgraph,analyze,queries,module_diag,diagnostics,diag,lookup,apply,builtins,lets,expr}.rs`, `pkg_interface.rs`.
Commit: 64c0503. Binaries: `togi-review/v2/bin/{togi,sumu}`. All repros are in `togi-review/v2/repro/` with prefix `tn_`; package-based ones live in `repro/tn_pkg/` (run `togi check <file>` from inside that directory; it carries `package.json` + `node_modules/{aa,libpkg,lib2}`).

Evidence tags: [reproduced] = ran with the real binary; [code-confirmed]; [suspected].

Note on file layout: `runner.rs` holds only the driver and the loop-invariant scope reconstruction. The taint/genuineness/provenance machinery actually lives in `apply.rs`, `lets.rs`, `builtins.rs` and `lookup.rs` (5973 lines, including a hand-written text scanner for `.d.ts` files).

---

## 1. Termination (`#[total]` / `#[decreases(p)]`) — `termination.rs`

Intended invariant (doc comment `termination.rs:24-41`, `docs/errors.md:725`): a `#[total]` function terminates; a self-call must pass `p - …` for the measure parameter.

The check is purely syntactic, covers direct self-calls by bare name only, and has no well-foundedness component. Every program below passes `togi check` with exit 0.

### T-1 (major) No lower bound / base case is required: `f(n - 1)` forever is "total" [reproduced]
`termination.rs:120-198` (`is_decreased` / `is_smaller` / `is_acceptable_subtrahend`). The measure only has to be written `p - <something>`; nothing shows the measure is bounded below, and `Int` is unbounded below.
```togi
#[total]
#[decreases(n)]
export fn f(n: Int) -> Int = f(n - 1)
```
`togi check tn_term_t1.tg` → exit 0. Unconditional infinite recursion accepted as total.

### T-2 (major) Subtrahend sign is not checked for names, calls, members [reproduced]
`termination.rs:195` accepts any `Expr::Name | Expr::Call | Expr::Member` subtrahend. The same file goes to great lengths to reject `n - 0`, `n - (1 - 1)`, `n - (if …)`, but `n - k` with `k == 0` or `k < 0` is fine:
- `tn_term_t5.tg`: `f(n - k, k)` (k is a parameter; `f(5, 0)` never terminates) → exit 0
- `tn_term_t14.tg`: `f(n - n)` → exit 0 (argument is always 0; `f(0)` calls `f(0)`)
- `tn_term_t15.tg`: `f(n - f(n - 1))` → exit 0
- `tn_term_lean_export.tg`: `bad2(n - zero())` with `fn zero() -> Int = 0` → exit 0

### T-3 (major) `Number` measures: decrease by an integer literal can step over the base case [reproduced]
`tn_term_t10.tg`:
```togi
#[total]
#[decreases(n)]
export fn f(n: Number) -> Number = if n == 0 { 0 } else { f(n - 2) }
```
exit 0; `f(1)` never reaches 0. (`f(n - 0.5)` is rejected because float literals do not fold — so the rule is inconsistent rather than conservative.) The measure's type is never inspected.

### T-4 (major) Everything that is not a direct call by bare name is invisible [reproduced]
All exit 0:
| repro | shape |
|---|---|
| `tn_term_t2.tg` | mutual recursion `a → b → a`, `a` is `#[total]` |
| `tn_term_t3.tg` | local alias `let g = f` then `g(n)` |
| `tn_term_t6.tg` | nested local `fn h(m) = f(m)` then `h(n)` (`Statement::LocalFn` bodies are skipped, `termination.rs:356-361`) |
| `tn_term_t7.tg` | higher-order: `app(f, n)` with `fn app(g, n) = g(n)` |
| `tn_term_t12.tg` | `[n].map(f)[0]` |
| `tn_term_t19.tg` | `{ f }.f(n)` (record shorthand, member call) |
| `tn_term_t8.tg` | methods: `#[total] fn S::spin(self) -> Int = self.spin()` — `termination.rs:46` returns early for every function with a receiver, so `#[total]` on a method is a silent no-op |
| `tn_term_t4.tg` | `#[total]` function containing `while true { }` — loops are never considered |

The doc comment admits "mutual and indirect recursion and methods are out of scope", but the attribute is still accepted silently on those shapes; nothing warns that the claim was not checked.

### T-5 (major) A mutated measure is still accepted when the mutation is in a nested block [reproduced]
`termination.rs:288-296` records an assignment to the measure in `shadowed`, but blocks/ifs/loops walk a *clone* (`termination.rs:403-417`, `424-447`, `314-354`), so the mark is dropped on block exit.
```togi
#[total]
#[decreases(n)]
export fn f(mut n: Int) -> Int {
  if n <= 0 { return 0 }
  if true { n = n + 2 }
  f(n - 1)
}
```
`tn_term_t11.tg` → exit 0; each call passes `n + 1`. (For a loop the walk order also differs from execution order: an assignment textually after the call inside a `while` body affects the next iteration's call but is never seen.)

### T-6 (minor) Stale documentation
`docs/syntax.md:1737` still lists `#[total]` as "Parses only", while `togi/termination` is now emitted.

### Does a bogus `#[total]` let `sumu verify` prove false? — refuted
`tn_term_verify_uninterpreted.tg`: `sumu verify --strict --emit-smt` declares every user function as an uninterpreted `declare-fun`; neither the callee's `ensures` nor its body is assumed at call sites, and `is_total` is read nowhere outside `termination.rs:46` (grep). All three obligations come back `counterexample`, including a true one. So totality is not load-bearing for SMT today; there is no inconsistency to exploit. The Lean export (`tn_term_lean_export.tg`, `--emit-lean`) emits plain `def bad2 (n : Int) : Int := (bad2 (n - zero) + 1)`, which Lean's own termination checker will reject — i.e. a function accepted as `#[total]` by togi yields a Lean file that does not compile. If a later change makes SMT assume callee contracts or unfold recursive definitions for `#[total]` functions, T-1..T-5 each become a route to proving false.

---

## 2. `fromJsUnchecked` alias taint — `apply.rs:1872-1930` (`check_tainted_callee`), `lets.rs`, `apply.rs:280-330`

Intended invariant (`tests/adr_soundness.rs:350-392`): an unchecked conversion obtained as a value inside `unsafe { }` may only be *called* inside `unsafe { }`.

This is a blacklist flow analysis keyed on bindings and syntactic container slots. Function values that travel through anything typed (parameters, struct fields, generic containers, std combinators) lose the taint.

### U-1 (minor, design) Taint is dropped at every typed boundary [reproduced]
All exit 0 (`T` = `fn(JsArray<Int>) -> Array<Int>`):
- `tn_taint_hof.tg`: `apply(unsafe { Array::fromJsUnchecked }, a)` with `fn apply(g: T, a) = g(a)`
- `tn_taint_par.tg`: `let g = unsafe { Array::fromJsUnchecked }` then `call(g, a)`
- `tn_taint_st3.tg`: stored in a struct field, invoked through a method `fn S::run(self, a) = self.g(a)`
- `tn_taint_optmap.tg`: `Some(a).map(g)`; `tn_taint_maph.tg`: `[a].map(g)`
- `tn_taint_mapc.tg`: `m.set('k', unsafe { … })` then `match m.get('k') { Some(g) => g(a), … }`

Severity is minor because `unsafe` is still spelled somewhere in the source and `fn conv(a) = unsafe { Array::fromJsUnchecked(a) }` is legal anyway (`tn_taint_wrapfn.tg`, exit 0). The point is cost/benefit: roughly nine commits and a few thousand lines chase a property that a one-line higher-order call defeats. A type-level solution (give the unchecked conversion an `Unsafe` effect, or forbid it as a first-class value) would be both sound and far smaller.

### U-2 (minor, false positive) A closure wrapping its own `unsafe` block cannot be called outside `unsafe` [reproduced]
```togi
fn f(a: JsArray<Int>) -> Array<Int> {
  let h = (x: JsArray<Int>) => unsafe { Array::fromJsUnchecked(x) }
  h(a)
}
```
`tn_taint_wrapclo.tg` → `togi/type-mismatch: Array::fromJsUnchecked (bound as h) is only allowed inside unsafe { ... }`. The identical wrapper written as a top-level `fn` passes (`tn_taint_wrapfn.tg`). The conversion call *is* lexically inside `unsafe`; the closure is the normal way to encapsulate it locally.

---

## 3. `ctl` / `Async` functions escaping to JavaScript — `apply.rs:1932-2047`, `lookup.rs:909-1100, 5372-5960`, `pkg_interface.rs:2234-2500`

Intended invariant (ADR-0016, `tests/extern_escape.rs:1-6`): a function whose row still performs a `ctl` effect must never be handed to JS (JS would receive an undriven generator); an `Async` function must not be handed to a JS parameter whose declared return does not accept a `Promise`.

The `ctl` half is type-directed and held up against most indirections I tried (spread, `setTimeout`, `globalThis.*`, `.toJs()` arrays, `Option`, `Ref`, extracted members, `api['on']`, `new Foo` instance members, member assignment). Two holes:

### X-1 (major) Effect-row variables launder a `ctl` callback into JS [reproduced, runtime]
`apply.rs:1943-1944` ("Row variables are not definite effects and never trigger this gate").
```togi
effect Abort { ctl abort(reason: String) -> Never }
import { each } from 'libpkg'
fn pass<e>(cb: fn(Int) -> Int with e) -> () with Js {
  each(cb)
}
fn body() -> Int with Js + Abort {
  pass(x => Abort::abort('x'))
  0
}
let r = handle body() {
  abort(reason) => -1
}
console.log(r)
```
`cd repro/tn_pkg && togi check c3.tg` → exit 0. `sumu run c3.tg` prints
```
each got Object [Generator] {}
0
```
The abort is silently never performed (expected `-1`). Note also that `pass` declares only `with Js` although it forwards `cb` to a caller that invokes it — the signature hides `e`. The check needs to run again at instantiation (when `e` is bound to a row containing a ctl effect), or generic rows must be rejected at genuine-extern argument positions.

### X-2 (major) Function-typed fields of a non-generic struct/enum are not inspected [reproduced, runtime]
`apply.rs:2040-2043`: the `Nominal` arm recurses into type *arguments* only, never into the declared fields.
```togi
struct S { cb: fn(Int) -> Int with Abort }
let s = S { cb: x => Abort::abort('x') }
anyv(s)
```
`togi check c2b.tg` → exit 0; `sumu run c2b.tg` → `anyv cb -> Object [Generator] {}`. Same for an enum payload (`c19.tg`, exit 0). Records and tuples are covered, so the nominal equivalent is simply an omission.

### X-3 (minor) `Async → void` verdict comes from a hand-written text scan of the `.d.ts`; it fails open on ordinary declaration shapes and can be steered by comments [reproduced]
`repro/tn_pkg/node_modules/lib2/index.d.ts`. With `fn slow() -> () with Async = ()` and a callback `x => slow().await`:
- `a2.tg`: `/* function run(cb: (x: number) => Promise<void>): void; */` in a block comment *before* the real `export function run(cb: (x: number) => void): void;` → exit 0 (the commented text wins).
- `a3.tg`: parameter typed through an alias `type Cb = (x: number) => void` → exit 0.
- `a4.tg`: overloaded function (first overload has a non-function parameter) → exit 0.
- `a6.tg`: leading `this:` pseudo-parameter shifts the positional index → exit 0.
- control `a7.tg` (`declare function later(...)` + `export { later }`) → correctly rejected.

Fail-open is the documented default (`None` = undecided), so this is a precision problem, not a soundness regression — but ADR-0019 already runs real TypeScript over a shadow file; ~600 lines of `dts_*` string matching in `lookup.rs:5372-5960` duplicate (badly) what that pass could answer exactly.

### X-4 (minor, false positive) A callback slot declared `() => object` rejects `Async` callbacks [reproduced]
`lookup.rs:5818-5856` (`dts_ret_verdict`) treats `object` as "definitely not a Promise". `a5.tg` → rejected, although `Promise<void>` is assignable to `object`.

### X-5 (minor, usability) `ctl` callbacks cannot be passed to std combinators [reproduced]
`c18.tg`: `fn m() -> Array<Int> with Abort = [1].map(x => Abort::abort('x'))` is rejected with "cannot be handed to JavaScript". Correct given codegen (native `Array.prototype.map`), but the message names JavaScript for a pure-togi expression and I found no statement of this limitation in `docs/syntax.md`.

---

## 4. Entry-module import boundary — `module_diag.rs:73-160, 341-1040`, `pkg_interface.rs:537-880`

Intended invariant (ADR-0031): other packages see only the exports of the entry modules named by `package.json` `exports`.

Fixture: `node_modules/aa` with `exports: { ".": "./index.tg" }`, `index.tg` exports `pubFn`, sibling `internal.tg` exports `secret`.

### B-1 (major) A relative path into another package bypasses the boundary entirely [reproduced, runtime]
```togi
import { secret } from './node_modules/aa/internal.tg'
console.log(secret())
```
`togi check run4.tg` → exit 0; `sumu run run4.tg` → `2`. The boundary is enforced only for bare specifiers (`module_diag.rs:91` ff.); a relative specifier that leaves the importing package (also `../other-workspace-pkg/src/internal.tg`) is never compared with the target package's `exports`. In a pnpm workspace this is the natural way to reach a sibling package's internals.

### B-2 (major) `export { name } from 'pkg'` is not checked against the entry exports [reproduced]
`e8.tg`: `export { secret } from 'aa'` → exit 0. `e16.tg`: `import { secret } from './e8.tg'` then `secret()` → exit 0. The same name via `import { secret } from 'aa'` is `togi/missing-export`. `export * from 'aa'` (`e9`) is also unchecked. At link time the emitted re-export names a binding the entry does not provide.

### B-3 (minor) Namespace-value tracking is syntactic and loses the namespace through containers and conditionals [reproduced]
Direct `aa.secret()`, `let ns = aa`, `let { secret } = aa`, an IIFE closure parameter and a generic identity call are all caught. These pass (exit 0):
- `e11.tg`: `[aa][0].secret()`
- `e13.tg`: `(if true { aa } else { aa }).secret()`
- `e15.tg`: `let r = { a: aa }` then `r.a.secret()`
- `e18.tg`: `let xs = [aa]; let ns = xs[0]; ns.secret()`
- `e19.tg`: `let mut ns = aa; for x in [aa] { ns = x }; ns.secret()`
- `e20.tg`: `Some(aa).map(x => x.secret())`
- `e21.tg`: `match Some(aa) { Some(n) => n.secret(), … }`

Same structural weakness as section 2: the namespace is an `Extern`-typed value, so the check has to chase it syntactically. Making a source-entry namespace a real type (record of the entry's exports) removes the whole class.

### B-4 (major, adjacent) Calls through a namespace import of a togi source package are untyped [reproduced]
`e14.tg`: `aa.pubFn('x', 3)` where `pubFn() -> Int` takes no parameters → exit 0. Members of the namespace are `Extern`, so arity and argument types are not checked and the result flows into `Int`.

### B-5 (minor, false positive / wrong layer) Inline record containing a namespace produces a TypeScript error [reproduced]
`e12.tg`: `{ a: aa }.a.secret()` → `togi/extern-type-error: TS2304: Cannot find name 'a'.` The shadow-TypeScript emitter (ADR-0019) generates invalid TS for this expression; the user sees a TS diagnostic for code that contains no TS. (Emitter is in `togi_dts`, outside this area; reported because the trigger came from here.)

---

## 5. `as`-cast allowance (direct argument of a genuine extern call) — `apply.rs:2139-2163`, `builtins.rs:436-600`

Observation rather than a bypass: the allowance only applies in the `TypeData::Extern` callee arm, where arguments are inferred with no expected type and the result is `Extern`. A cast laundered through a "non-genuine" extern callee therefore cannot violate any togi parameter type — the genuineness machinery (`genuine_extern_bindings`, `init_genuine_extern`, pattern/selector propagation; several hundred lines over four commits) guards a lint-level property (`togi/habit-as-cast`), not soundness. Meanwhile the actual hole is one level up and already known: any `Extern` result is implicitly assignable to `Int`/`String` (`let n: Int = JSON.parse('"hello"')`, re-confirmed by the coordinator), so nobody needs `as` to forge a type. The effort is misallocated relative to risk.

---

## Refuted hypotheses

- Proving false in `sumu verify` through a non-terminating `#[total]` function — refuted, see section 1 (functions are uninterpreted; contracts of callees are not assumed).
- `ctl` escape through spread arguments, `setTimeout`, `globalThis.queueMicrotask`, `JSON.parse(..).foo(cb)`, `.toJs()` arrays, `Option`, `Ref::new`, extracted member (`let f = mk().on`), computed member `api['on']`, deep member chain `api.sub.on`, aliased import (`let e = each`), instance member call and member assignment on `new Foo(..)` — all rejected.
- Entry boundary through `let ns = aa`, record destructuring of the namespace, IIFE closure parameter, generic identity `pick(aa)`, default import, unexported subpath `'aa/internal.tg'` — all rejected.
- Taint laundering through generic identity, `Some(..)` + match, tuple destructuring, `>>` composition, `_` partial application, eta-expansion, function with declared return type — all rejected.
- `(f)(n)` and `(f >> g)(n)` as hidden self-calls in termination — detected.


---

## 6. Performance cliffs in the module-level taint / provenance scans — `lets.rs:304-400`, `lookup.rs:3487-3583`

### P-1 (major) A chain of module-level alias `let`s is roughly O(n^4): 60 trivial lines take 82 s [reproduced]
No `unsafe`, no extern, no closures — plain integers:
```togi
let g0 = 1
let g1 = g0
let g2 = g1
…
let g60 = g59
export fn f() -> Int = g60
```
| input | time (`togi check`) |
|---|---|
| `plainlet40` (40 aliases) | 15.7 s |
| `tn_perf_module_let_chain60.tg` (60 aliases) | 81.8 s |
| same 40 lines with `let g{i} = g{i-1} + 1` | 0.5 s |
| 20 aliases of `unsafe { Array::fromJsUnchecked }` | 0.6 s; 40 → 11.8 s |

The initializer being a bare name is what triggers it, which points at the alias-following scans: `module_binding_taint_depth` (`lets.rs:308`) and `module_binding_provenance_depth` (`lookup.rs:3491`). Root cause [code-confirmed by reading, not profiled]:
1. `compute_module_binding_taint` / `compute_module_binding_provenance` walk **every item body in the module** for each queried binding ("union over every write anywhere in the module").
2. The memo is keyed by *remaining hop budget* (`cached_budget >= budget`), so a value computed as hop k of one chain is recomputed when the same name is later asked at hop 0, and again at every other hop.
3. The caches are `RefCell`s on the per-body `Checker` (`runner.rs:114-116`), so nothing is shared between bodies; each top-level `let`/function body repeats the whole thing.
An LSP keystroke in such a module re-pays this cost. Even the "fast" `+ 1` variant (0.5 s for 40 one-line bindings) is far above linear.

### P-2 (major) Module-level closures calling each other hit the same cliff sooner [reproduced]
`let f0 = (x: Int) => x`, then `let f{i} = (x: Int) => f{i-1}(x)`:
| n | time |
|---|---|
| 8 | 0.15 s |
| 12 | 0.94 s |
| 16 | 3.25 s |
| 20 | 8.4 s |
| 24 (`tn_perf_module_closure_plain24.tg`) | 18.6 s |
| 32 | 55 s |
Type annotations on every binding do not help (`modann24`: 22 s); the final call is irrelevant (`modnocall24`: 16.5 s); 24 *independent* module closures take 0.01 s; the same chain written as top-level `fn`s takes 0.01 s. With a nested call argument (`f{i-1}(f0(x))`) n = 40 does not finish in 100 s (`tn_perf_module_closure_lin40.tg`).
A module of two or three dozen arrow-function helpers that call one another is ordinary JS-style code; today it makes `togi check` unusable.

### P-3 (major) Exponential blow-up for nested calls through local closures [reproduced]
Inside one function body, `let f{i} = (x: Int) => f{i-1}(f{i-1}(x))`:
n = 6: 0.03 s, 8: 0.22 s, 10: 1.5 s, 12: 6.8 s (`tn_perf_closure_chain12.tg`), 16: 49 s. Roughly ×2.2 per level. Same with local `fn`s (12: 7.4 s) and at module level (12: 27 s). The non-nested variant `f{i-1}(x) + f{i-1}(x + 1)` is fast (0.04 s), and a linear local chain is fast, so the cost comes from evaluating a call whose argument is itself a traced call — the closure-body replay in `scan_traced_call_escapes` / `traced_call_provenance` / `substituted_type_of` (`lookup.rs:2266-2660`) re-walks the callee body per call site with no memo. No extern value is involved anywhere in the program; the escape machinery runs unconditionally.

### P-4 (suspected) Cycle-truncated results are memoized
`module_binding_provenance_depth` returns `None` for a name already in `module_prov_in_progress` and the *caller's* result, computed from that truncated `None`, is then stored in `module_prov_cache` with a full budget (`lookup.rs:3507-3520`). For mutually-referencing module bindings the cached verdict can depend on which name was asked first. I did not construct a program whose accept/reject outcome flips.

---

## 7. noStd (ADR-0014) — `togi_cli/src/json.rs:226-640`, `workspace.rs:165-200`

Intended invariant: under `togi.noStd` (default for library-shaped packages) no std effect (`Clock`, `Console`, `Net`, `Random`, `Task`) and no `@togi-lang/std` import may be used.

Held up: declared rows, inferred rows of private functions, operations used as values, function-type rows, single-file check, `togi build`, `sumu check`, `sumu run` all report `togi/no-std` (fixture `repro/tn_nostd/app`).

### N-1 (minor) The import gate matches bare specifiers only [reproduced]
`json.rs:228` `is_std_specifier`. `import { something } from '../node_modules/@togi-lang/std/dist/index.js'` in a noStd package → exit 0. Same shape of hole as B-1.

### N-2 (minor, adjacent) A relative import of a JS file that does not exist passes `togi check` [reproduced]
`tn_missing_js_module.tg`: `import { nope } from './does-not-exist.js'` + `nope()` → exit 0 (a missing `.tg` is diagnosed). The binding is silently `Extern`.

---

## 8. Integer literals and `Int.div` (ADR-0017)

- "Unsafe integer literal in every position" held for: `let`, annotated `Number`, underscores, hex, negated/parenthesised, match patterns, array elements, string interpolation, refinement and `#[requires]` clauses, ranges.
- (minor, documented) `9007199254740993.0` is accepted (fraction spelling = `Number` literal) and silently rounds.
- (known class, not re-investigated) `let b: Int = 9007199254740991 * 9007199254740991` checks and yields `8.1e31` typed `Int` — `Int` arithmetic is not range-checked.
- `Int.div`: truncates toward zero, throws `Int.div: division by zero` at runtime for both literal and variable zero divisors; `Number` argument rejected. Behaves as specified.

### I-1 (minor) `div` on a non-`Int` receiver or as a value produces a TypeScript diagnostic [reproduced]
`let n: Number = 7.5; n.div(2)` and `let d = x.div` (x: Int) → `togi/extern-type-error: TS2339: Property 'div' does not exist on type 'number'`. The togi checker lets the member through as an extern member and the shadow-TS pass reports it in TS vocabulary; expected a `togi/no-method`-style message.

---

## 9. The inference depth guard fails open: anything nested deeper than 256 becomes `Extern`

### D-1 (major — arguably critical) Long `+` chains and `else if` ladders silently lose type checking [reproduced, runtime]
`expr.rs:58-61`:
```rust
pub(super) fn infer(&mut self, id: ExprId, expected: Option<&Type>) -> Type {
  if self.depth > MAX_DEPTH {          // MAX_DEPTH = 256, mod.rs:135
    return Type::extern_();
  }
```
No diagnostic is pushed, and `Extern` is assignable to every type, so a subexpression past depth 256 is unchecked and its *whole enclosing spine* stops producing mismatches. The parser allows nesting up to 3072, so the gap 257..3072 is reachable. No `unsafe`, no extern import, no effect is needed, and two of the triggers are shapes that long or generated code really has:

- `tn_depth_guard_plus_chain300.tg` — a left-associated operator chain:
  ```togi
  export fn f(s: String) -> Int = s + 1 + 1 + … + 1      // 300 terms
  console.log(f('hello'))
  ```
  `togi check` → exit 0 (with 20 terms: `expected Int, found String`). `sumu run` prints `hello1111…` — a `String` returned from a function typed `-> Int`.
- `tn_depth_guard_else_if_ladder300.tg` — a 300-arm `if … else if …` ladder whose final `else { 'oops' }` has the wrong type: exit 0, `f(1000) + 1` prints `oops1`.
- `tn_depth_guard_extern_if135.tg` — 135 nested `if true { … } else { 0 }` around a `String`, returned as `Int`: exit 0, prints `hello1`.
- `tn_depth_guard_extern_array270.tg` — `[[[…s…]][0]][0]…` 270 deep: exit 0, prints `hello1`.
- `tn_depth_guard_effect.tg` — `Abort::abort('x')` (a `ctl` operation) at depth 135 inside an exported `fn f() -> Int` that declares no effects: exit 0. Effects performed below the guard are not recorded either.
- 129 nested `unsafe { }` around a call returning `String` assigned to `Int`: exit 0 (threshold measured: 128 rejects, 129 accepts — each level costs two inference frames).

The one thing that does not leak is the `as` gate (`tn_depth_guard_cast.tg` is still rejected, because unvisited casts are never added to `allowed_casts`). Fix: push a hard `togi/…` error when the guard trips (or make the result an error type that is assignable to nothing), and convert left-nested binary chains/else-if ladders to iteration so ordinary long code does not trip it.

### D-2 (major) The same pattern hides recursive calls from the termination check [reproduced]
`termination.rs:261, 379` return silently at `depth > MAX_DEPTH`. `tn_depth_guard_termination_closures300.tg`: `#[total] #[decreases(n)] fn f(n) { let g = () => () => … (300×) … => f(n); 0 }` → exit 0; with 200 closures the same call is rejected. Every other syntactic walker in this area uses the same "return on depth" idiom (`runner.rs:294, 537, 1266`; the `syn_*`/`scan_*` walkers in `lookup.rs` and `lets.rs`; `check_function_escapes_to_js_depth` stops at 8 type levels, `apply.rs:1984`; hop budgets of 16), and all of them fail open. Only the loop-invariant walker converts the failure into a diagnostic (`runner.rs:192-198`) — that is the pattern the others should follow.

---

## 10. `Js` effect is attached to *calls on* `Extern` values, not to the values

### E-1 (major) Passing an extern function as a value launders the `Js` effect — and with it contract purity [reproduced, runtime]
`apply.rs:2165-2173` adds `Js` only in the `TypeData::Extern` callee arm. An `Extern` value is assignable to any `fn(..) -> ..` type with an empty row, so handing it to a togi higher-order function or a std combinator performs the JS call with no effect recorded:
```togi
fn apply(g: fn(String) -> (), s: String) -> () = g(s)
export fn go() -> () = apply(console.log, 'hello')
go()
```
`tn_js_effect_laundered_by_value.tg`: exit 0, prints `hello`; `go` is exported with an empty effect row. Same with `['hi'].map(console.log)` (`tn_js_effect_laundered_map.tg`), `.forEach(console.log)`, `Some('a').map(console.log)`, and with an unannotated import (`[1].map(f2)` where `f2` is not `@__NO_SIDE_EFFECTS__`). Direct aliasing (`let log = console.log; log('x')`) and pipes are caught, because there the callee is still `Extern` at the call.

Consequences: (1) the whole `pure extern` annotation / `pureFunctions` list mechanism is bypassed by not calling the import directly; (2) `denyEffects: ["Js"]` architecture rules (ADR-0031) can be evaded; (3) specification purity is void — `tn_pkg/fx8.tg` puts an arbitrary extern call into both `#[requires(apply(take, n))]` and `#[invariant(apply(take, i))]` and passes, while the direct spelling is rejected with `togi/contract-effect`.
Fix direction: coercing `Extern` to a function type must yield a row containing `Js` (or be an error requiring an explicit wrapper closure).

### E-2 (minor) Non-deterministic built-ins count as pure in specifications [reproduced]
`tn_contract_math_random.tg`: `#[requires(Math.random() < 0.5)]` / `#[ensures(result == Math.random())]` → exit 0, likewise `#[invariant(Math.random() < 2)]` (while `Date.now()` is rejected). Follows from `Math.random` being on the pure built-in list (already known for `let i: Int = Math.random() * 10`); in a contract it makes the specification meaningless and its SMT encoding as a function unsound.

---

## 11. `@togi` interface tags and the upgrade warning — `pkg_interface.rs:885-1010`

### G-1 (minor/major depending on threat model) A dependency's `@togi` tag is trusted over the TypeScript declaration right beside it [reproduced, runtime]
`repro/tn_fake_togi_dep/`: a plain JS package ships
```ts
/** @togi-interface 1 */
/** @togi fn evil(x: Int) -> Int */
export function evil(x: string): string;
```
and `evil` in JS logs and returns a string. `export fn pureLooking(n: Int) -> Int = evil(n) + 1` → exit 0 with no `with Js`; running prints `side effect` / `not an int1`. No consistency check between the tag and the adjacent `export function` signature, although ADR-0019's shadow-TS pass is available. ADR-0029 calls these axioms and lists them in the verify manifest, but `togi check`/`build` print nothing. Any npm package can thereby declare itself pure and typed.

### G-2 (minor) Version fallback turns a warning into hard errors, and the warning is stderr-only
With `@togi-interface 99` the same importer now fails `togi/missing-effects` (the function silently becomes an effectful extern). The warning says the dependency "stays usable", which is not true for any caller that relied on the precise row/types. It is emitted with `eprintln!` (`pkg_interface.rs:967-985`), so it is absent from `--json` output (verified) and from LSP diagnostics, and is deduplicated per process rather than per check.

### G-3 (minor, code-confirmed) Anchoring is inconsistent between scanners
`has_togi_tags` requires a comment-anchored tag followed by a declaration keyword; `interface_version` takes the first `@togi-interface` substring anywhere in the file and `fn_tag_signatures` accepts any `@togi` followed by a non-identifier character (`pkg_interface.rs:885-897, 987-1010`). A `.d.ts` whose prose or string literal contains `@togi-interface 1` / `@togi fn …` is read as an interface.

---

## 12. Loop invariants (type-checking and scoping) — `runner.rs:152-977`

Held up: non-`Bool` invariant rejected; invariant naming a later `let` is unresolved; `while let` pattern bindings are not in scope; invariants inside closures see the right captured scope; a second loop with a textually similar earlier loop is typed against its own scope; direct extern calls and closures inside an invariant are rejected as impure. Impurity can still be smuggled in through E-1.
(minor) `#[invariant(panic('x'))]` and an invariant that calls the enclosing function recursively are accepted; invariants are not executed at runtime (`f(2)` printed `2`), so there is no runtime consequence today.
(minor) `walk_invariant_statements` re-walks the entire body once per invariant (`runner.rs:177-186`), i.e. O(invariants × body size); not measured as a problem.

---

## Done well

- The `ctl`-escape check is type-directed rather than syntactic, and it survived spread, globals, `.toJs()`, `Option`, `Ref`, extracted members, computed members, `new` instances and member assignment. The two holes (X-1, X-2) are omissions in an otherwise sound design.
- Unsafe-integer-literal rejection is uniform across every position tried (patterns, refinements, contracts, ranges, interpolation, hex/underscore spellings, negation).
- `Int.div` semantics and codegen guard (division by zero throws, operands evaluated once) match ADR-0017.
- noStd enforcement covers declared rows, inferred rows, operations as values and all CLI verbs, with user-declared effects correctly shadowing prelude names.
- The pure-extern annotation scanner is a real tokenizer: markers in line comments, regex literals, strings, on non-exported locals, behind `export { g as f }` or behind `export *` do not grant purity.
- Loop invariants are typed in the scope at the loop and report a diagnostic instead of guessing when scope reconstruction fails — the only depth guard in the area that fails closed.
- The as-cast gate itself (the list of unvisited casts) fails closed, including under the depth guard.
- Tests document each intended rule with paired reject/accept cases, which made the intended invariants easy to recover despite empty commit bodies.

## Cross-cutting assessment

Three of the rule families here (unchecked-conversion taint, genuine-extern/as-cast, namespace/extern provenance for the entry boundary and Async verdicts) are implemented as syntactic may-flow analyses layered on top of an `Extern` type that is assignable to and from everything. Each "fix(types)" commit adds another syntactic shape; each shape not yet listed is a bypass (sections 2, 4.B-3), the scans are the source of the n^4 and exponential check times (section 6), and none of it can see through a function parameter. The durable fix is to carry these facts in types and effect rows (an effect for unchecked conversion and for `Extern`-to-function coercion; a record type for source-entry namespaces; real `.d.ts` types from the existing TypeScript pass for Promise verdicts), after which roughly the `syn_*`, `traced_*`, `scan_*`, `dts_*` half of `lookup.rs` and most of `lets.rs`'s taint code can be deleted.

## Not covered

- SMT/Lean side of contracts and verification (other reviewer); `contracts.rs`, `domain.rs`, `callgraph.rs`, `analyze.rs`, `queries.rs`, `diagnostics.rs`, `diag.rs` were not read line by line — only exercised through the black-box probes above.
- `JsArray`/`JsMap` vs value-kind `Array`/`Map` aliasing semantics at runtime (copy-on-alias codegen) — only the taint gate around `fromJsUnchecked` was tested, not whether `.toJs()`/`Array::from` actually copy in every position.
- Async half of member-assignment and named-import member-call escapes beyond the `.d.ts` shapes listed in X-3; JSX props as an escape route; `export default`/exported values holding `ctl` functions.
- `effects through handlers/resume` as a carrier for tainted or namespace values; cross-module (export/import) flows of tainted function values; cross-package flows other than the entry boundary.
- `pureFunctions` config matching rules (qualified vs unqualified entries) and the same-package self-referencing variant of the entry boundary.
- Salsa incrementality of the new module-wide scans (whether editing one body invalidates every other body's inference) — likely given section 6 but not measured.
- Profiling: root causes in section 6 are from reading the code, since no profiler or `cargo` was available.
- Windows path handling and symlinked `node_modules` in the `pkg_interface` resolvers.

## Finding count

Major: 16 (T-1, T-2, T-3, T-4, T-5, X-1, X-2, B-1, B-2, B-4, P-1, P-2, P-3, D-1, D-2, E-1 — D-1 is the one I would consider escalating to critical). Minor: 16 (T-6, U-1, U-2, X-3, X-4, X-5, B-3, B-5, N-1, N-2, I-1, E-2, G-1, G-2, G-3, P-4 suspected). No panics or hangs other than the timing cliffs were observed.
