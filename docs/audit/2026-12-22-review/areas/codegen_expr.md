# togi review v2 — area: togi_codegen expressions / statements / patterns / loops / value semantics / emission safety

Commit 64c0503. All `[reproduced]` items were run with `bin/togi build` and Node v26 (output dir with `"type":"module"`). Every repro passes `togi check` with no diagnostics. Repros: `repro/ge_*.tg`.

(Report written incrementally; sections are appended as findings are confirmed.)

## Critical

### GE-1. `while let` exits as soon as the matched value is falsy (`Some(0)`, `Some('')`, `Some(false)`) [reproduced]
- Location: `crates/togi_codegen/src/loops.rs:248-270`. The test is built as `(subject = value) && <pattern test>`; the assignment expression itself is truth-tested.
- Because `Option<T>` is flat at runtime (`Some(0)` is `0`), `while let Some(x) = stack.pop()` stops at the first `0`, `''`, `false`, `NaN` or `0n` element. A literal pattern such as `while let 0 = f()` or `while let false = done()` can never match.
- Repro `ge_while_let_falsy.tg`:
  ```togi
  fn drain() -> Int {
    let mut stack = [3, 0, 5]
    let mut count = 0
    while let Some(x) = stack.pop() { count += 1 }
    count
  }
  console.log('expect 3:', drain())
  ```
  Emitted: `while ((_t0 = stack.pop()) && _t0 !== undefined) {…}`. Output: `expect 3: 1` (same for `['a','','b']` and `[true,false,true]`). `if let` is correct (`const _t1 = ys.pop(); if (_t1 !== undefined)`).
- Fix: use a comma expression `(_t0 = value, test)` or `while (true) { _t0 = value; if (!test) break; … }` (which also fixes GE-4 for `while let`).

### GE-2. `if` expressions lowered as a ternary evaluate the untaken branch: `is_pure` says "no hoisting" for constructs whose lowering does hoist [reproduced]
- Location: `expr/try_expr.rs:352-476` (`ternary_parts` / `is_pure`) versus the lowerings that push into the shared sink although `is_pure` returned true:
  - `expr/calls.rs:524-571` `Int::from(<non-trivial arg>)` (`arg_temp`),
  - `expr/calls.rs:195-216` pipe into a `_` capture (`f() |> _ * 2`, via `bind_param_value`) and pipe into `Int::from`,
  - `expr/calls.rs:724-791` `Ref.set` / `Ref.update` (the assignment itself is pushed to the sink and `undefined` returned),
  - `expr/collections.rs:455-517` struct construction with `#[invariant]` (guard `if (!…) throw` pushed to the sink).
  `lower_ternary` (`expr/calls.rs:89-118`) lowers condition and both branches into the same sink, so those statements run unconditionally, before the condition. The same mismatch affects `&&`/`||` right operands (already-known g_c1 class) and `emit_value_to(Return)` (`expr/value.rs:155`), which sends a tail `if` to the ternary path.
- Repro A `ge_ref_set_unconditional.tg` — a plain statement-like tail `if`:
  ```togi
  fn storeIf(r: Ref<Int>, c: Bool) { if c { r.set(99) } }
  fn store(r: Ref<Int>, c: Bool) { if c { r.set(1) } else { r.set(2) } }
  ```
  Emitted: `function storeIf(r, c) { r.value = 99; return c ? undefined : undefined; }`. Output: `storeIf(r2,false)` leaves 99 (expected 0); `store(r,true)` leaves 2 (expected 1); `if c { r.update(n => n + 1) }` increments with `c == false`.
- Repro B `ge_invariant_untaken_branch.tg` — the smart-constructor idiom throws:
  ```togi
  #[invariant(self.n > 0)]
  struct Pos { n: Int }
  fn mk(n: Int) -> Option<Pos> = if n > 0 { Some(Pos { n }) } else { None }
  fn mk2(n: Int) -> Pos = if n > 0 { Pos { n } } else { Pos { n: 1 } }
  ```
  `mk2(-5)` / `mk(-5)` throw `contract violation: invariant in Pos (self.n > 0)`; also `n > 0 && Pos { n }.n == n` throws.
- Repro C `ge_if_untaken_branch_hoist.tg`:
  ```togi
  fn pick(c: Bool) -> Option<Int> = if c { Int::from(side('from', 1)) } else { None }
  fn pipe1(c: Bool) -> Number = if c { side('pipe', 2) |> _ * 2 } else { 0 }
  fn pipe2(c: Bool) -> Option<Int> = if c { side('pipefrom', 3) |> Int::from } else { None }
  ```
  Emitted `const _t1 = side('pipe', 2); return c ? _t1 * 2 : 0;` — all three call `side` with `c == false`.
- Fix: make `is_pure` the single source of truth (derive it by lowering into a scratch sink and checking it is empty, as `try_lower_int_div` already does), or give every conditional operand its own sink.

### GE-3. Evaluation order: statements hoisted by a later operand run before earlier operands (still present; old C1 class) [reproduced]
- Location: every n-ary lowering shares one sink without spilling earlier operands: `expr/calls.rs:58-87` (call args), `:240-274` (binary), `expr/collections.rs` (array/record/template), `stmt.rs:467-495` (assignment target lowered before the value's hoisted statements, compound assignment included).
- Repro `ge_eval_order.tg` / `ge_eval_order_literals.tg` (outputs):
  - `xs[i] = match Some(7) { Some(v) => { i += 1; v } … }` writes `xs[1]` (expected `xs[0]`): `[0, 7, 0]`.
  - `xs[i] += if i == 0 { i = 2; 10 } else { 20 }` gives `[1, 2, 13]` (expected `[11, 2, 3]`).
  - `n += match n { 1 => { n = 100; 5 } … }` gives 105 (expected 6).
  - `let b = a + match 1 { _ => { a = 50; 1 } }` gives 51 (expected 2).
  - `side('a',1) + match o {… side('b',v) …}` prints `b` before `a`; `{ a: side('r1',1), b: match … side('r2',2) }` prints `r2` before `r1`; array literal likewise.
- Already confirmed by the coordinator: `&&`/`||` do not short-circuit when the right operand hoists (g_c1).

### GE-4. `while` condition that hoists is evaluated once, before the loop (old C2, still present) [reproduced]
- Location: `loops.rs:236-246` (condition lowered into the outer sink); same for the `while let` value at `:251`.
- Repro `ge_while_cond_for_shadow.tg`: `while xs[i] != target && i < 10 { i += 1 }` emits `_t0 = xs[i]; while (_t0 !== target && i < 10) {…}`; `find([5,6,7], 7)` returns 10 (expected 2). Without the `i < 10` bound it is an infinite loop.

## Major

### GE-5. Value semantics: direct (non-nested) aliases survive wherever the initializer is not a bare name/member/index/plain call [reproduced]
- Location: `stmt.rs:654-710` (`collection_clone_kind` only recognises `Name | Member | Index`, a call whose callee is a `Name`/`Path`, and `unwrapOr`).
- The documented guarantee (syntax.md "Bindings"; ADR-0006 "after `let b = a`, mutating `a` never changes `b`") is top-level shallow copy on aliasing bindings. These bindings still share one JS object with `a` (repro `ge_alias_value_position.tg`, each prints `2` where value semantics requires `1`):
  - `let b = if c { a } else { [] }` (and records: `let s = if c { r } else { r }; r.v = 5` → `s.v == 5`)
  - `let b = match 1 { 1 => a, _ => [] }`
  - `let b = a |> ident` (pipe; the equivalent `ident(a)` is copied)
  - `let b = (() => a)()` (call whose callee is not a name)
  - `let mut got = bag.get()` where `fn Bag::get(self) -> Array<Int> = self.items` — `got.push(2)` mutates `bag.items` (method calls are assumed "fresh")
  - `let mut v = m.get('k').unwrap(); v.push(2)` mutates the array stored in the `Map`.
  Correct (copied): `(a)`, `Some(a)`, struct field `Bag { items: a }`, tuple destructuring, `f()` through a named closure.

### GE-6. Value semantics: index assignment through an immutable collection binding writes through to the owner [reproduced]
- Location: `items.rs:441-500` (`param_entry_copies`: `if kind != Record && !mutable { continue }` — a collection parameter/pattern leaf is copied only when `mut`, on the stated assumption that "the checker already rejects mutating calls on immutable bindings"); `loops.rs:26-66` (`lower_for_plain_into` never copies the loop variable); checker gap: `xs[i] = v` on a non-`mut` binding is accepted.
- Repro `ge_alias_index_assign.tg` (all pass `togi check`; expected 1 each):
  - `fn zero(xs: Array<Int>) { xs[0] = 0 }` → caller's array becomes `[0, 2]`
  - `match o { Some(ys) => { ys[0] = 50 } … }` → `o` changed
  - `for row in grid { row[0] = 9 }` → `grid` changed
  - `for q in ps { q.x = 5 }` → `ps[0].x == 5` (a struct *parameter* or *match binding* with a field write is copied, the plain `for` variable is not)
  - `let f = (zs: Array<Int>) => { zs[0] = 70 }; f(a)` → `a[0] == 70`
- Fix: either reject index/field assignment on non-`mut` roots in the checker, or treat an index write like a mutating-method use when deciding entry/bind copies.

### GE-7. Every record/struct parameter is shallow-copied on entry, even when the body only reads it [reproduced: emitted shape]
- Location: `items.rs:441-500` (records copy regardless of `mut` and regardless of use).
- `fn getX(p: P) -> Int = p.x` emits `function getX(p) { p = p != null ? { ...p } : p; return p.x; }`; `fn Bag::get(self)` likewise copies `self`. This is an O(fields) allocation on every call of every function/method taking a struct or record (hot loops, recursive tree walks), contradicting ADR-0006 ("mutates in place when it can show the value is unaliased … copies otherwise") and the zero-overhead claims. It also silently changes interop semantics: a JS class instance or frozen/proxied object passed to an exported `fn f(r: { a: Int })` is replaced by a plain own-enumerable-property clone (prototype, getters, non-enumerable properties and identity are lost; `Object.isFrozen(o)` inside the function is false for a frozen argument). Collections, by contrast, are never copied unless `mut` (GE-6), so the two rules are inconsistent in both directions.
- Fix: copy only when the body (transitively) writes through the parameter.

### GE-8. Record literal key `__proto__` sets the prototype instead of creating a field [reproduced]
- Location: `emitter.rs:525-542` (`make_object`), record lowering in `expr/collections.rs` — keys are emitted as static identifier / string-literal keys, both of which have `__proto__` special semantics in JS object literals.
- Repro `ge_proto_key.tg`: `let r = { __proto__: { hacked: true }, a: 1 }` emits `const r = { __proto__: { hacked: true }, a: 1 }`; `Object.keys(r)` is `['a']` and `r` inherits `hacked`. With a non-object value (`{ __proto__: 5, a: 1 }`, type-checks as `{ __proto__: Int, a: Int }`) the field is silently dropped and `r.__proto__` (typed `Int`) reads `Object.prototype`. Same key via struct fields / `{...spread}` copies also loses it.
- Fix: emit `['__proto__']: v` (computed key) for this name, or reject it as a field name.

### GE-9. JS reserved words are still emitted verbatim as identifiers (old M6, still present) [reproduced]
- Location: `emitter.rs:386-393` (`is_valid_ident` has no reserved-word list), `emitter.rs:475-511`, `scope.rs:36-52`.
- `fn f(package: Int) -> Int = package + 1`, `let package = f(1)`, `export fn g() -> Int = package` passes `togi check` and builds; Node: `SyntaxError: Unexpected strict mode reserved word`. Same for 23 words tried: `arguments eval package static yield interface delete var super private do switch const implements void function this instanceof case catch finally debugger extends`. (When such a name is passed to an extern call the TypeScript shadow check happens to reject some of them with `TS1214`; without an extern use nothing does.) Repro `ge_reserved_word.tg`.
- `let undefined = 0` breaking `None` is already confirmed (g_m6); `let Symbol/Object/Number/Math = …` compile too and shadow the globals generated code relies on (`Number.isSafeInteger`, `Math.trunc`, `Symbol.for`).

### GE-10. `/* @__NO_SIDE_EFFECTS__ */` is emitted on exported functions that do have observable effects [reproduced: emission; bundler behaviour by annotation contract, not run]
- Location: `lib.rs:434-441` (`pure_export` = exported, not a method, effect row empty), `items.rs:1133-1138` (`function.pure = true`). (items.rs belongs to another reviewer's area; reported here because the cause is expression-level effects that the row does not track.)
- An empty effect row does not mean "calls may be deleted when the result is unused", which is what the annotation tells Rollup/Rolldown/esbuild/terser. Each of these is annotated (scratch `p1.tg`):
  ```togi
  export fn bump(r: Ref<Int>) -> () { r.set(r.get() + 1) }      // mutates its argument
  export fn setIdx(xs: Array<Int>) -> () { xs[0] = 1 }         // writes through (GE-6)
  export fn boom(n: Int) -> Int = if n > 0 { n } else { panic('neg') }   // throws
  export fn viaCb(f: fn() -> ()) -> () { f() }                 // runs a (possibly JS) callback
  ```
  A JS/TS consumer statement `bump(counter);` or an assertion-style `boom(x);` is dropped by a tree-shaking bundler. Functions with `#[requires]`/refinement checks that throw are in the same position.
- Fix: only annotate when the body is also free of `Ref` writes, member/index assignment, `panic`/contract throws and calls of function-typed parameters — or drop the annotation.

## Minor

### GE-11. `for x in x` (loop variable shadowing its own iterable) emits `for (const xs of xs)` → TDZ ReferenceError [reproduced]
- Location: `loops.rs:41-46` (`bind_here` for the loop variable inside the new block; the iterable was lowered against the outer name). Same family as the known g_c3 (`const v = v`).
- Repro in `ge_while_cond_for_shadow.tg`: `fn shadow(xs: Array<Array<Int>>) -> Int { for xs in xs { … } }` → `ReferenceError: Cannot access 'xs' before initialization`.

### GE-12. Range `for` evaluates the end bound before the start bound [reproduced: emitted shape]
- Location: `loops.rs:96-113`: the end is spilled to a `const` in the sink, the start stays in the `for` initializer. `for i in lo('start')..lo('end')` emits `const _t3 = lo('end'); for (let _t2 = lo('start'); …)`.

### GE-13. Top-level shadowing: a function resolves to the *last* top-level `let x`, so calling it between the two bindings throws [reproduced]
- Location: `scope.rs:197-223` (`final_module_scope`). Repro `ge_toplevel_shadow_tdz.tg`:
  ```togi
  let x = 1
  fn f() -> Int = x
  console.log(f())      // ReferenceError: Cannot access 'x$1' before initialization
  let x = x + 1
  ```
  Either the function should see the binding visible at its declaration, or the checker should reject the use-before-init.

### GE-14. `Int.div` can produce `-0` [reproduced]
- Location: `expr/calls.rs:1093-1106` (`Math.trunc(a / b)`). `(0 - 1).div(2)` and `0.div(-5)` return `-0` (`console.log` prints `-0`, `Object.is(z, 0)` is false). `==` (SameValueZero-style) hides it, but it leaks through `Object.is`, `1 / z`, and inspect/console output. Fix: `Math.trunc(a / b) + 0`. Otherwise the new guard is right: zero check inside the expression, operands evaluated once and in order, `b != 0 && a.div(b) > 1` and `if b == 0 { 0 } else { a.div(b) }` do not throw, `7 |> 21.div` is `21.div(7)`. Each use costs an arrow IIFE (size/perf nit).

### GE-15. Shadowing JS globals used by generated code changes built-in semantics [reproduced]
- `let Math = { trunc: (x: Number) => 42 }` makes `7.div(2)` return 42; `let Number = { isSafeInteger: … => true }` makes `Int::from(1.5)` return `Some(1.5)` typed `Int` (scratch `i2.tg`). Same root cause as g_m6 (`let undefined`). Generated code should reference `globalThis.X` or the binder should rename/reject these names.

### GE-16. An unreferenced local `fn` named like a temporary collides with it [reproduced]
- Location: `scope.rs:135-191` (`collect_user_names` collects names from `Expr::Name`, params and patterns, but not `Statement::LocalFn` names). Repro `ge_localfn_temp_collision.tg`: `fn outer(o) { fn _t0() -> Int = 1; let r = 1 + match o {…}; r }` emits `function _t0(){…} let _t0;` → `SyntaxError: Identifier '_t0' has already been declared`. Contrived, but the "temps avoid every user name" invariant has a hole.

### GE-17. Source-map `names` holds source snippets, not identifiers [reproduced]
- e.g. `names[0] == "fn setX(p: P) -> Int {\n  p.x = 99\n  p.x\n}"`. Identifier nodes are given the span of the whole construct, and oxc records the source text of that span as the "original name". Debuggers that use `names` for scope-variable renaming get garbage; maps are larger than needed. `sources` is the bare relative file name and no `sourceRoot`/absolute path appears (good for ADR-0033).

### GE-18. JSX config is still read from disk inside codegen, walking above the package root (old m2, still present) [code-confirmed]
- Location: `tsconfig.rs:40-62` (walks `ancestors()` up to the filesystem root, stopping only at `node_modules`), called twice from `lib.rs:273-274`. A `tsconfig.json` in any parent directory of the checkout changes emitted imports / `preserve` mode → output depends on the host (ADR-0033); the read is not a tracked input.

### Smaller notes
- `let copy = Array::from(live)` emits `[...[...live]]` (conversion copy plus bind copy) [reproduced].
- Match fallthrough form emits dead `_t0 = true;` after each `return` [reproduced, cosmetic].
- `stmt.rs:543` / `expr/mod.rs:292,405`: `Unsupported`/unresolved paths lower to `;`/`null`; safe only as long as the diagnostics gate holds.

## Status of old findings (areas/codegen.md) in this area
| Old | Status at 64c0503 |
|---|---|
| C1 `&&`/`||` + evaluation order | still present (coordinator g_c1; order variants reproduced as GE-3; new untaken-branch variant GE-2) |
| C2 `while` condition hoisted once | still present, reproduced (GE-4) |
| C3 `const v = v` on subject shadowing | still present (coordinator g_c3); new `for xs in xs` variant (GE-11). Plain `let y = match y {…}` in a nested block is now correct (`y$1`) |
| C7 template literal raw text | fixed (coordinator); additionally verified: backslash, backtick, `\{`, `</script>` (emitted `<\/script>`), U+2028/2029 (emitted as `\u2028`), raw strings all round-trip |
| M1 value-semantics leaks | changed: records/structs/collections now copy on name/member/index/plain-call bindings, struct fields at construction, `mut` params, pattern bindings with field writes. Remaining leaks: GE-5, GE-6. `for x in xs { xs.push(x) }` still iterates the live array (reproduced in `ge_invariant_scope_live_for.tg`: 7 iterations instead of 2) |
| M2 invariants lowered without resolution, in construction-site scope | still present, reproduced: `#[invariant(self.status != Status::Closed)]` compiles to a comparison with `null` (never fires) and `#[invariant(self.n <= limit)]` reads the constructing function's parameter `limit` instead of the module `limit` (`ge_invariant_scope_live_for.tg` constructs `{status:'Closed', n:50}`) |
| M6 reserved words / globals | still present (GE-9, GE-15, coordinator g_m6) |
| m2 tsconfig read in codegen | still present (GE-18) |
| nit: no `Int.div` codegen | fixed (GE-14 for the `-0` edge) |

## Refuted / checked and fine
- String/template/record-key/JSX-attribute/JSX-text escaping: no way found to change emitted structure (`'`, `\n`, `` ` ``, `${`, `</script>`, line separators; preserve-mode JSX falls back to `{'…'}` containers for risky text). Doc/line comments are not copied into `.js`.
- Numeric literals: `-0`, `1e21`, `1e400`, `5e-324`, hex, `_` separators, `100n` all correct.
- Match lowering: guards that need hoisted statements, or-patterns with bindings + guard, guards capturing bindings in closures / shorthand records, `Some(0)` literal patterns, NaN and range patterns, rest patterns — all correct. `else if` conditions that hoist are correctly nested inside the `else`. `if let Some(x) = ys.pop()` with `0` is correct (unlike `while let`).
- `Int.div` inside `&&` / ternary: guard stays inside the expression, no spurious throw. `Int ==` emits plain `===`; `Number ==` the NaN-aware form.
- `decode::<T>`, method calls, `.map(closure)`, intrinsic `unwrapOr` inside a ternary-eligible `if`: no hoisting leak (intrinsics correctly force the statement form).
- Generated helper names (`_togi_decode`, `_tN`, `x$N`, `_jsx`) avoid user-written names (`let _togi_decode = 7` → helper `_togi_decode$1`), except GE-16.
- `toJs` / `Array::from` copy; `fromJsUnchecked` aliases; `JsArray` bindings are not copied and compare by identity.
- Determinism: only `BTreeMap`/`BTreeSet` in the crate; no `HashMap`, no `current_dir`; the only host dependence found is GE-18.

## Done well
- Match/pattern lowering (two emission strategies chosen by whether a guard hoists) is robust.
- Renaming on same-block shadowing, loop-body `const` per iteration (closures capture correctly), temp naming against the module's whole name set.
- Escaping is delegated to oxc AST nodes rather than string concatenation in this area; `</script>` is escaped.
- `Int.div` lowering consciously avoids the shared-sink hazard by lowering operands into private sinks — the same technique would fix GE-2.

## Out-of-area observations (not investigated further)
- `console.log(q == { a: 1 })` (record structural equality as an extern-call argument) is rejected with `togi/extern-type-error TS2839` — the TypeScript shadow check sees a JS reference comparison; a valid togi program fails to compile.
- A match guard ending in `… == v` directly before `=>` parses `v => body` as a closure (`v if ys[0] == v => 'first'` → "expected `=>`"); writing `v == ys[0]` works.

## Not covered
- effects/, closures.rs, derive/*, items.rs beyond param entry copies and the purity annotation, module import/export emission, tco.rs, contracts.rs.
- `.await`/async and `ctl` generator interaction with the sink model; nested-`None` symbol encoding; `handle` in value position.
- No bundler was run for GE-10; no fuzzing; LSP/watch staleness of GE-18 not exercised.
