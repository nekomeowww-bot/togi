# Review v2: togi_syntax (hand-written parts) + togi_hir

Commit 64c0503. Binaries: `bin/{togi,sumu}`.
Scratch: `scratch/syntax_hir/`. Repros: `repro/sh_*`.
(This file is written incrementally; later sections are appended as findings are confirmed.)

## Findings

### F1. No recursion-depth limit in the parser: deep nesting aborts the process (stack overflow, SIGABRT) — claim (a) CONFIRMED
- Severity: major. Evidence: [reproduced].
- Location: recursive descent in `crates/togi_syntax/src/grammar/expression/operators.rs` (`parse_binary` -> `parse_unary` -> `parse_primary`), `primary.rs` (`parse_parenthesized_or_tuple`, `parse_array`), `grammar/types/primary.rs`, `grammar/pattern.rs`. `crates/togi_syntax/src/parser.rs` has no depth counter. A post-parse check exists ("Syntax nesting exceeds maximum depth of 3072") but it runs after the recursive descent, so it only catches inputs that did not already overflow.
- Trigger (generator `repro/sh_gen_deep.py <kind> <n>`), `togi parse` and `togi check`, exit status 134 (SIGABRT, "stack overflow"):
  - `paren` n=10000: `let x = ((((…1…))))` -> rc=134
  - `bracket` n=10000: `let x = [[[[…]]]]` -> rc=134
  - `not` n=100000: `let x = !!!!…true` -> rc=134
  - `type` n=10000: `let x: Array<Array<…Int…>> = []` -> rc=134
  - `tupletype` n=10000: `type T = ((((Int,),),)…` -> rc=134
  - `pattern` n=10000: `match x { Some(Some(…_…)) => 1 }` -> rc=134
- A 10 KB file is enough. The same parser runs in `sumu lsp` and the bundler plugin.

### F2. Quadratic parse time on nested parentheses / patterns / unary chains
- Severity: major (performance cliff on small input; LSP per keystroke). Evidence: [reproduced].
- Location: `crates/togi_syntax/src/token_source.rs` `nth` (re-lexes n tokens per call, no lookahead buffer) combined with scanning lookaheads (`arrow_parameters_ahead` in `grammar/expression/closure.rs`, `scan_delimited` in `grammar/declarations.rs`).
- Trigger: `paren` n=1000 (a 2 KB line) takes 1.47 s in `togi parse`; n=10000 takes 10 s before overflowing. `pattern` n=1000 (`Some(` x1000) takes 1.87 s. `unary` (`-` x n then `1`): n=10000 1.3 s, n=100000 (100 KB) > 60 s (timeout, rc=124).

### F3. Diagnostic renderer panics when the error column is far right on a very long line
- Severity: minor (CLI crash, exit 101, instead of a diagnostic). Evidence: [reproduced].
- Location: miette `handlers/graphical.rs:1159` ("Formatting argument out of range"), reached from the togi CLI diagnostic printing.
- Trigger: `python3 sh_gen_deep.py block 100000 > x.tg; togi parse x.tg` -> `thread 'main' panicked … Formatting argument out of range`, rc=101. Any diagnostic whose column exceeds 65535 on a single line (minified / generated input) is affected.

### F4. Legal code falsely rejected — claim (b) CONFIRMED (all three)
- Severity: major. Evidence: [reproduced].
- (b1) Match guard ending in a bare identifier: `grammar/expression/primary.rs` (`IDENT if p.lookahead(1) == T![=>] => parse_arrow_closure_ident`). Input `repro/sh_b1_guard.tg`:
  `v if v > limit => 'big',` -> `expected '=>' but instead found ','`.
- (b2) `if x == None { fallback } else { 0 }` (`repro/sh_b2_none_header.tg`) -> `togi/habit-struct-literal-header: a struct literal here would clash with the body block`; the suggested fix `(None { … })` changes the meaning. Location: `grammar/expression/postfix.rs` (`at_brace_constructor` consulted before the ban flag), `grammar/expression/call.rs`.
- (b3) `a < b && c > (d)` (`repro/sh_b3_turbofish.tg`) -> `togi/habit-turbofish: expected '::' before the type arguments`. The scan also crosses line breaks (`repro/sh_b4_turbofish_lines.tg`: `let ok = a < b` / `let t = c > (d)` on two lines is rejected). Location: `grammar/expression/operators.rs` `turbofish_ahead` (64-token scan that stops only at EOF or `;`).

### F5. One malformed top-level construct turns the whole tree into BOGUS and hides all later diagnostics — claim (c) CONFIRMED
- Severity: major (tooling; the build still fails because one error remains). Evidence: [reproduced].
- Location: `crates/togi_syntax/src/language.rs` (`to_bogus`/`is_bogus`), `grammar/items.rs`.
- Trigger `repro/sh_c1_bogus_root.tg`: `export fn foo() -> Int = 1` / `count++` / `fn bad() -> Int = 'not an int'` / `let y: Int = undefinedName`. `togi parse` prints root `TOGI_BOGUS@0..93`; `togi check` reports only `togi/habit-increment` — the type mismatch and the unresolved name (both reported when the `count++` line is removed) are lost. Same with `export const x = 1` (`repro/sh_c3_export_const.tg`): root is `TOGI_BOGUS`, only "expected a declaration after the attribute or `export`" is reported.

## Known (re-confirmed by the coordinator, not re-run)
- `[1,,2]` passes check and emits `[1, null, 2]` (s_c1); `let x: Int = 1E-3` passes (s_c2); `return` inside a handler clause (h_c1).

### F6. Name resolution silently stops at expression depth 512: an unknown name deep in a chain passes `check`, `build` emits JS, and it fails at runtime
- Severity: major (soundness: an unresolved name is accepted). Evidence: [reproduced].
- Location: `crates/togi_hir/src/resolution/calls.rs:30` (`if self.depth > MAX_DEPTH { return; }` with no diagnostic), `resolution/mod.rs:275` (`MAX_DEPTH = 512`).
- Trigger `repro/sh_depth512_unresolved.tg`: `fn f() -> Int { nope + 1 + 1 … (600 times) }` + `console.log(f())`. With 400 terms: `togi/unresolved-name: unknown name 'nope'`, rc=1. With 600 terms: `togi check` rc=0, `togi build` rc=0, `node` -> `ReferenceError: nope is not defined`. Same for `let x = a.b.b.b…` (520 members: 0 diagnostics; 500: 1 diagnostic). Long left-nested chains are plausible in generated code.
- Fix: emit a "nesting too deep" error when the limit is hit (never silently return).

### F7. Depth between ~1000 and 3072 parses but overflows the stack in later stages; above 3072 the truncated tree panics `togi check`
- Severity: major. Evidence: [reproduced].
- (i) `sh_gen_deep.py member 1000` (`let x = a.b.b…`, 2 KB) and `call 1000` (`let x = f()()()…`): `togi parse` rc=0 but `togi check` rc=134 (stack overflow in lowering/resolution/inference).
- (ii) `sh_gen_deep.py call 10000`: `togi check` panics, rc=101: `biome_rowan-0.7.3/src/ast/mod.rs:1080:33: expected a list in slot 2 of TOGI_CALL_ARGUMENTS@13873..13875`. Cause: `biome_parser`'s `LosslessTreeSink` stops building below depth 3072 (`tree_sink.rs:138`, "Syntax nesting exceeds maximum depth of 3072") and leaves nodes with missing list slots; `togi check` goes on to lower that tree and a generated accessor panics. The check pipeline must stop (or lowering must use the fallible accessors) when this diagnostic is present.

### F8. Super-linear type-check time on a plain pipe chain
- Severity: minor/major (valid code; hang-like on generated input). Evidence: [reproduced]. Stage not isolated (parse is instant, so HIR or types).
- Trigger: `fn f(a: Int) -> Int = a` + `let x = 1 |> f |> f …`: n=100 0.78 s, n=200 3.9 s, n=300 8.9 s, n=1000 > 60 s (timeout) in `togi check`; `togi parse` 0.00 s.

### F9. BigInt literal with a leading zero is emitted verbatim and is a JS SyntaxError
- Severity: minor. Evidence: [reproduced].
- Location: lexer `crates/togi_syntax/src/lexer/tokens.rs:33` (`[0-9](_?[0-9])*n` accepts `0123n`); codegen prints the spelling unchanged (`0123` without `n` is normalised to `123`).
- Trigger `repro/sh_bigint_leading_zero.tg`: `let g = 0123n` -> check/build rc=0, emitted `const g = 0123n;`, node: `SyntaxError: Invalid or unexpected token`.

### F10. `'\uD83D\uDE00'` is accepted and silently becomes two U+FFFD (old syntax #8 / hir M7: STILL PRESENT)
- Severity: minor-major (silent data corruption of a very common JS spelling). Evidence: [reproduced].
- Location: `crates/togi_syntax/src/lexer/scan.rs:232-246` (4-digit `\u` accepts surrogates, the braced form rejects them), decoder in `crates/togi_hir/src/lowering/strings.rs`.
- Trigger `repro/sh_surrogate_escape.tg`: `let a = '\uD83D\uDE00'` -> emitted `const a = '��';`.

### F11. No trojan-source protection: bidi control characters in comments/strings and confusable identifiers are accepted with no diagnostic or lint
- Severity: minor (hardening). Evidence: [reproduced].
- Trigger `repro/sh_bidi_confusable.tg`: U+202E / U+2066 / U+2069 inside a `//` comment and inside a string literal, plus `let а = 1` (Cyrillic) next to `let a = 2`: `togi check` rc=0, `sumu lint` reports only an unrelated unused binding. Location: lexer `tokens.rs` (comment / ident regexes), `scan.rs` (string chunks).

### F12. Handler-clause bodies are still not a function boundary (old hir C1: STILL PRESENT)
- Severity: critical for `return` (known h_c1, not re-run), major for `break`/`continue`. Evidence: [reproduced].
- Location: `crates/togi_hir/src/lowering/control.rs` (`lower_handle_inner`: clause bodies keep the enclosing `loop_depth`/`fn_depth`), `crates/togi_hir/src/resolution/statements.rs` (`handle_expr` does not raise `closure_depth`).
- Trigger `repro/sh_handler_break.tg`: `for x in xs { let n = handle compute() { ask() => break, } … }` -> check/build rc=0; emitted JS has `ask: () => { break; }`; node: `SyntaxError: Illegal break statement` (module fails to load).
- `repro/sh_handler_mut_capture.tg`: a clause does `count += 5` on an outer `let mut` with no `togi/mutable-capture` (a closure doing the same is rejected). Runs and prints 11; inconsistency, minor.

### F13. Raw-string literal patterns lower to a number literal and never match (old hir M2: STILL PRESENT)
- Severity: major (silent wrong result). Evidence: [reproduced].
- Location: `crates/togi_hir/src/lowering/patterns.rs` (literal classification by text prefix `'`/`"`; `r'…'` falls through to `LiteralPattern::Number`).
- Trigger `repro/sh_raw_string_pattern.tg`: `match p { r'C:\tmp' => 1, _ => 2 }` called with `r'C:\tmp'` -> emitted `if (p === NaN)`, prints 2. No diagnostic.

### F14. PascalCase names still bind in `let`/parameter patterns (old hir M8: STILL PRESENT)
- Severity: major. Evidence: [reproduced].
- Location: `crates/togi_hir/src/resolution/patterns.rs` (only test contexts classify constructors).
- Trigger `repro/sh_pascal_binding.tg`: `fn f(None: Option<Int>) -> Option<Int> = None` is accepted (binds a variable called `None`); `let (Some, x) = (1, 2)` binds `Some`, after which `Some(3)` reports "expected a function, found Int".

### F15. No JS-identifier hygiene (old hir M10: STILL PRESENT)
- Severity: major. Evidence: [reproduced].
- Location: `crates/togi_hir/src/resolution/scopes.rs` (any identifier binds), codegen emits names verbatim.
- Trigger `repro/sh_js_reserved_names.tg`: `fn f() -> Option<Int> { let undefined = 0; None }` emits `const undefined = 0; return undefined;` (returns `Some(0)` instead of `None`); `let delete = 1` / `let arguments = 2` emit `const delete = 1;` -> node `SyntaxError: Unexpected token 'delete'`. check/build rc=0.

### F16. Effect operation named like a JS global resolves to the global (old hir M5: STILL PRESENT)
- Severity: major. Evidence: [reproduced] (resolution part).
- Location: `crates/togi_hir/src/resolution/exprs.rs` (`classify_name`: `is_js_global` early return precedes operation classification).
- Trigger `repro/sh_effect_op_js_global.tg`: `effect Dom { fn alert(msg: String) -> () }` + `fn warn() -> () with Dom = alert('x')` -> `function 'warn' performs effects Js that its row does not declare … fix: declare the row 'with Dom + Js'`: the bare `alert` is the JS global, not `Dom::alert`; following the suggested fix yields a call that bypasses the handler.

### F17. Duplicate names inside one declaration are not diagnosed: pattern bindings, parameters, closure parameters, struct fields, enum variants, generic parameters
- Severity: major (struct fields: emitted `.d.ts` is invalid TypeScript; others: silent last-wins). Evidence: [reproduced]. NEW.
- Location: `crates/togi_hir/src/resolution/patterns.rs` / `scopes.rs` (binding a name never checks the same pattern/parameter list), `crates/togi_hir/src/lowering/items.rs` (fields/variants/type parameters collected without a duplicate check). Only top-level item names are checked ("duplicate item name").
- Trigger `repro/sh_duplicate_bindings.tg`: `match p { (a, a) => a }`, `fn k(a: Int, a: Int) -> Int = a`, `(x: Int, x: Int) => x`, `match s { S { x, x } => x }` -> check/build rc=0; JS renames the second to `a$1` and returns it (`h((1,2))` = 2, `k(1,2)` = 2).
- Trigger `repro/sh_duplicate_fields.tg`: `export struct S { x: Int, x: String }`, `export enum E { A, A(Int) }`, `export fn gen<T, T>(a: T) -> T` -> rc=0; `.d.ts` contains `export interface S { x: number; x: string; }` (TS2300) and `export type E = "A" | { type: "A"; value: number }`; `S { x: 1 }` type-checks against the first field only.

### F18. Index assignment and `.length = …` on a non-`mut` array are accepted and mutate the caller's array
- Severity: major (breaks the documented `mut`/value-semantics rule: syntax.md "Calling a mutating method such as push … requires a let mut binding"). Evidence: [reproduced]. NEW (related to old "M4 mutability").
- Location: `crates/togi_hir/src/resolution/statements.rs` (assignment target check only looks at a bare-name target; member/index targets are not checked against the root binding's mutability).
- Trigger `repro/sh_index_assign_immutable.tg`: `fn f(xs: Array<Int>) -> Int { xs[0] = 9; xs.length = 0; xs.length }` (statements on separate lines) with `let caller = [1,2,3]; f(caller)` -> rc=0, prints `0 [] [1, 7]`: the caller's immutable array was emptied. `xs.push(1)` in the same position is rejected ("cannot call mutating method `push` on immutable binding `xs`").

### F19. Struct `#[invariant(...)]` is still not resolved/type-checked; a named clause is silently dropped; extra arguments are ignored (old hir M3: STILL PRESENT)
- Severity: major. Evidence: [reproduced].
- Location: `crates/togi_hir/src/lowering/attributes.rs` (invariant kept as text), `lowering/exprs.rs` (`lower_expr_snippet` returns `None` on a parse failure).
- `repro/sh_invariant_typo.tg`: `#[invariant(self.nope > 0)] struct S { x: Int }` -> check/build rc=0; every construction throws `contract violation: invariant in S (self.nope > 0)` at runtime.
- `repro/sh_invariant_named_dropped.tg`: `#[invariant(positive: self.x > 0)]` + `S { x: 0 }` -> rc=0, emitted JS has no check at all, prints `{ x: 0 }`.
- `repro/sh_invariant_extra_arg.tg`: `#[invariant(self.x > 0, self.x < 0)]` -> only the first predicate is emitted.
- Also accepted silently: `#[invariant(console.log('side effect') == ())]` (impure predicate).

### F20. Attribute validation gaps (NEW, minor)
- Evidence: [reproduced] with `togi check` (0 diagnostics each).
- Duplicate `#[tag('a')]` + `#[tag('b')]` on one enum: last wins (`repro/sh_duplicate_tag.tg` emits `{ b: 'A', v: 1 }`); `#[tag('a', 'b')]` extra argument ignored; `#[allow]` with no arguments and `#[allow('no-such-rule')]` accepted; `#[test]` twice accepted; `#[derive(Eq, Eq)]` accepted.
- Diagnosed correctly (done well): unknown attribute, `#[tag]` without argument, `#[tag]` on a struct, `#[derive]` on a fn/effect/alias, unknown derive, `#[requires]` arity, unknown names in contracts, tag clashing with a field name, attributes on local `fn` / fields / parameters (syntax errors). Tag strings are escaped correctly in emitted JS.
- Note: an attribute before `let`/`import` (`#[derive(Eq)] let z = 1`) is a parse error that makes the whole root BOGUS (see F5).

### F21. Re-exporting an imported type/effect through a barrel still emits a JS import that does not exist (old hir M1: STILL PRESENT)
- Severity: major (link-time crash of accepted code). Evidence: [reproduced].
- Location: `crates/togi_hir/src/lowering/reexports.rs` (`local_export_kind` treats an imported name re-exported locally as a value).
- Trigger `repro/sh_barrel_type_reexport/{p,b,c}.tg`: `p.tg` exports `struct Point` and `effect Log`; `b.tg`: `import { Point, Log, one } from './p.tg'` + `export { Point, Log, one }`; `c.tg`: `import { Point, one, uno, Log } from './b.tg'` and uses `Point { x: 1, y: 2 }`. `togi build .` rc=0; `b.js` exports only `one`/`uno`; `c.js` has `import { Point, one, uno } from './b.js'`; node: `SyntaxError: The requested module './b.js' does not provide an export named 'Point'`.
- Done well here: duplicate exports, duplicate import/item names, self-import and two-module import cycles, missing exports through `export *` cycles are all diagnosed without hanging.

### F22. Parser assertion panic on `a::::b` (6-byte input `s::::`) — crashes `togi parse/check`, `sumu fmt`, `sumu lint`
- Severity: major (reachable panic on a typo-sized input; same parser in LSP/bundler). Evidence: [reproduced]. NEW, found by mutation fuzzing.
- Location: `crates/togi_syntax/src/grammar/expression/primary.rs:152` (`parse_path`: `if p.at(T![::]) { parse_turbofish(p) }`) + `postfix.rs:203-206` (`parse_turbofish` bumps `::` and then `parse_type_arguments` bumps `<` unconditionally). `parse_path_segment_list` (`primary.rs:164-175`) breaks out with "expected name" while still standing on a second `::` that is not followed by `<`, so the turbofish branch runs without a `<`.
- Trigger `repro/sh_parser_panic_colons.tg` (`s::::`), also `let x = a::::b`: `thread 'main' panicked at biome_parser-0.7.3/src/lib.rs:280:9: assertion 'left == right' failed: expected L_ANGLE but at IDENT -- text: "b" at 13..14`, rc=101 for `togi parse`, `togi check`, `sumu fmt --check`, `sumu lint`.
- Fix: guard with `p.at(T![::]) && p.lookahead(1) == T![<]` as `parse_dot` already does (`postfix.rs:162`).

### F23. `togi check` hangs (exponential time) on a tiny recursive function without a return type that uses `.try` on its own result
- Severity: major (hang on a 5-line file that is syntactically valid; LSP freeze while typing). Evidence: [reproduced]. NEW, found by mutation fuzzing. Stage: after parsing (`togi parse` is instant) — recursion/return-type inference in togi_types rather than togi_hir; reported here because it was found in this area.
- Trigger `repro/sh_recursive_try_hang.tg`:
  ```togi
  fn fail(flag: Bool) {
    console.log(fail(false))
    let c1 = fail(true).try
    let c2 = fail(true).try
    let c3 = fail(true).try
  }
  ```
  One `.try` line: 0.12 s; two: 7.2 s; three: > 60 s (timeout); the expected outcome is just `function 'fail' is recursive and needs a return type`.

### Fuzzing summary
- 2500 mutants of the fixture corpus through `togi parse`, 5000 through `togi check`, 2500 through `sumu fmt --check` (token insert/delete/duplicate/move; `.tg` and `.tgx`). Crashes found: F22 (panic), F23 (hang). No other panic/abort; `sumu fmt --check` produced no crash in this run.

### F24. Empty list elements are still silently accepted in many `Delimited` lists (extends known s_c1)
- Severity: major (garbage accepted; for patterns it changes meaning). Evidence: [reproduced] (`togi check` rc=0, no diagnostic).
- Location: `crates/togi_syntax/src/grammar/list.rs` (`Delimited` has no `diagnose_missing_element`).
- Accepted with rc=0: `let x: Map<String,,Int> = Map::new()`; `struct S { a: Int,, b: Int }`; `enum E { A,, B }`; `fn id<T,,U>(a: T) -> T = a`; `match p { [a,,b] => a + b, _ => 0 }` — the hole becomes a wildcard element: emitted test is `p.length === 3` with `b = p[2]` (`repro/sh_empty_match_and_holes.tg`).
- Diagnosed, but with a misleading message: `fn f(a: Int,, b: Int)` -> "parameter `_` needs a type annotation"; `(a,,b)` tuple pattern -> "non-exhaustive match". Diagnosed correctly: tuple expressions/types, record literals, function-type parameters.

### F25. `match x { }` with zero arms passes the exhaustiveness check (Int and enum subjects) and throws at runtime
- Severity: major (soundness of exhaustiveness; found while testing recovery — the check itself lives in togi_types). Evidence: [reproduced]. NEW.
- Trigger `repro/sh_empty_match_and_holes.tg`: `fn h(n: Int) -> Int = match n { }` and `fn k(e: E) -> Int = match e { }` -> check/build rc=0; emitted `throw new Error('non-exhaustive match')`; node: `Error: non-exhaustive match`.

### F26. `togi/habit-leading-operator` is skipped exactly when the continuation line is the last statement of the block, so the "continued" expression silently becomes the block value
- Severity: major (silent wrong result for a very common line-break style). Evidence: [reproduced]. NEW.
- Location: `crates/togi_syntax/src/grammar/statements.rs:333-346` (`… && !p.at(T!['}']) && !p.at(EOF)`).
- Trigger `repro/sh_leading_operator_last_stmt.tg`:
  ```togi
  fn g(a: Int, b: Int) -> Int {
    a * 2
    - b
  }
  ```
  check/build rc=0, `sumu lint` silent; emitted `a * 2; return -b;` -> `g(5, 1)` = -1 (same for `if c { 10 } else { 20 }` / `+ 1` -> 1, and `c` / `!c`). When any statement follows the operator line the habit error fires, so the diagnostic exists but misses the tail position. There is also no "unused expression value" diagnostic for the discarded `a * 2`.

### F27. Multi-line strings: CRLF leaks into the value; escapes are decoded before dedent (old hir m1: STILL PRESENT)
- Severity: minor. Evidence: [reproduced].
- Location: `crates/togi_hir/src/lowering/strings.rs`, `lowering/dedent.rs`.
- `repro/sh_multiline_crlf.tg` (CRLF file, `'''` / `  a` / `  b` / `  '''`) -> emitted `'a\r\nb\r'` (LF checkout gives `'a\nb'`): program behaviour depends on the checkout's line endings. `sumu fmt` converts CRLF to LF everywhere except inside `'''` strings, leaving a mixed-EOL file.
- `repro/sh_multiline_escape_dedent.tg`: `'''⏎    first\n    x⏎    '''` -> `'first\nx'` (indentation after an escaped `\n` is stripped); `first\nsecond` gives a spurious `togi/multiline-indent` error.

### F28. Old "legal code rejected" items re-checked
- [reproduced] still rejected: `let xs: Array<Int>= []` ("expected `,` but instead found `>=`", old syntax #11); `fn pos() -> Option<Int where self > 0> { Some(1) }` ("object method shorthand is not togi syntax", old #12); curried closure / closure-valued arm body on the line after `=>` ("expected an expression after `=>`", old #13).
- Old #14 (`load()?` followed by a JSX line in `.tgx`): NOT reproduced with `let user = load()?` + `<p>Name: {user}</p>` on the next line (rc=0) — refuted / fixed for that shape.

### F23 (addendum). Simpler trigger without `.try`
- `repro/sh_recursive_let_hang.tg`: `fn fail(flag: Bool) {` + four lines `let cN = fail(true)` + `}` -> `togi check` > 30 s (two lines: 0.69 s). Growth is exponential in the number of self-calls in a return-type-less recursive function.

### F29. Quadratic parse time on error-heavy or mid-edit files (old syntax #10: STILL PRESENT)
- Severity: minor-major (LSP latency). Evidence: [reproduced] timings with `togi parse`.
- `fn parse<T(x: Int) -> Int = x` followed by N lines `let a = 1` (an unclosed generic list while editing): N=2000 1.3 s, 4000 5.0 s, 8000 (80 KB) 19.4 s. Location: `crates/togi_syntax/src/grammar/declarations.rs` `at_method_receiver` (unbounded scan) over `token_source.rs` `nth` (re-lexes from the current token on every call).
- N lines of `let x = §`: 2000 0.42 s, 4000 1.54 s, 8000 5.8 s. Location [code-confirmed]: `crates/togi_syntax/src/lib.rs` `suppress_cascades` (`line_of` rescans the source from offset 0 per diagnostic; linear scan over all boundaries per diagnostic) and `parser.rs` `merge_diagnostics` (O(lexer x parser diagnostics)).
- Refuted part: valid code with many `Some(…)` calls or long argument lists is linear (16000 lines 0.30 s).

### F30. `_` capture in a callee is shadowed by the call-hole closure (old hir M6: STILL PRESENT)
- Severity: major. Evidence: [reproduced].
- Location: `crates/togi_hir/src/lowering/calls.rs` (call-hole wrapping), `lowering/ops.rs` (placeholder frames).
- Trigger `repro/sh_capture_shadow.tg`: `xs.map(_.m(_))` -> check/build rc=0, emitted `xs.map(($capture) => { …; return ($capture) => $capture.m($capture); })`; no `togi/multiple-captures` diagnostic.

### F31. Smaller items
- JSX entities other than the five XML ones are emitted literally (old hir m2: STILL PRESENT) [reproduced, `repro/sh_jsx_entities.tgx`]: `&nbsp;&copy;&amp;` -> `'&nbsp;&copy;& '`.
- A top-level `fn` with no effect row may rebind a top-level `let mut` (old hir m3: STILL PRESENT) [reproduced, `repro/sh_toplevel_mut_from_fn.tg`]; closures and local `fn`s doing the same are rejected.
- `sumu fmt` on a BOM file inserts a space between the BOM and a leading comment (`<BOM> // head`) [reproduced]; cosmetic.
- `re_lex_regex` (`crates/togi_syntax/src/token_source.rs:198`) stops at `\n` only, not at lone `\r`/U+2028, unlike every other single-line scanner in the lexer [code-confirmed]; affects only the habit diagnostic's range.
- `Parse::tree()` (`crates/togi_syntax/src/lib.rs:76-83`) documents "Never panics" but `unwrap_cast` panics whenever the root is `TOGI_BOGUS` (F5 shows that is one typo away) [code-confirmed; current CLI callers evidently avoid it since `togi check` on F5 inputs does not panic].
- Piping CLI output into a closed pipe (`togi build … 2>&1 | head -3`) ends with exit status 101 (panic on EPIPE) [observed once, not investigated].

## Refuted / not reproducing
- 7500 fuzz mutants: no crash other than F22/F23.
- Deep nesting that does NOT crash: nested blocks/`{` (parsed as records, error only), 100k unclosed `{`, long `a + b + …` binary chains in the parser (iterative; biome's 3072 tree-depth diagnostic fires instead), or-pattern chains, `a?` x10000 (slow but no crash).
- `sumu fmt` over ~400 valid fixtures: always exit 0, output re-parses, idempotent. Comments in odd positions (inside parameter lists, around operators, inside interpolations, trailing in arrays) all survive `sumu fmt`.
- BOM, lone CR, CRLF, U+2028 as line terminators: handled consistently. Invalid UTF-8: clean error, exit 2 ("stream did not contain valid UTF-8"). NUL in strings/comments: accepted and preserved; NUL in code: syntax error.
- Numbers: `1.`, `.5`, `1.e3`, `0x`, `1abc`, `1.5n`, `0b12`, `1_`, `1__0` all rejected; `0123`/`08` are normalised to decimal `123`/`8`; hex/underscore literals beyond the safe range are rejected. (Only `0123n`, F9, and uppercase `E`, known s_c2, slip through.)
- Strings: unknown escapes, `\x4`, bad `\u{…}`, line continuation in single-line strings are rejected; nested interpolation three levels deep, raw `r'…'`/`r#'…'#`, `\{` all correct; `#[tag('…')]` content is escaped correctly in JS.
- Precedence: `-a ** 2` is rejected with a fix; `2 ** 3 ** 2` right-assoc; `1 < a < 3` is a type error; `!a == b` parses as `(!a) == b`; a line starting with `(`/`[` is a new statement; `.`-leading lines continue.
- Scopes: use-before-define in a block and from a closure is rejected; shadowing order with a closure capture is correct (`g() + x + h(10)` = 14); or-pattern alternatives binding different names are rejected; `break`/`continue`/`return` outside loop/function and across closure/local-fn boundaries are rejected; closures and local fns cannot rebind an outer `let mut`; assignment to immutable params/loop vars/pattern bindings is rejected (bare-name targets only, see F18).
- Imports/exports: duplicate exports, duplicate imports, self-import, 2-cycles, missing names through `export *` cycles all diagnosed, no hang.
- Old syntax #14 (`?` + following JSX line read as ternary): not reproduced.

## Status of old findings (syntax.md / hir.md at caf5dbb)
| Old | Status at 64c0503 |
| --- | --- |
| syntax 1 empty list elements | still present (known s_c1; extended in F24) |
| syntax 2 `1E-3` typed Int | still present (known s_c2) |
| syntax 3 match guard / bare ident | still present (F4 b1) |
| syntax 4 `x == None { … }` in headers | still present (F4 b2) |
| syntax 5 turbofish_ahead | still present (F4 b3) |
| syntax 6 bogus root | still present (F5) |
| syntax 7 no recursion limit | still present (F1); partial mitigation only from biome's tree-depth 3072 diagnostic, which itself leads to a panic (F7) |
| syntax 8 / hir M7 surrogate escapes | still present (F10) |
| syntax 9 stray token ends block | still present: `)` on its own line in a block -> "expected `}` to close the block", rest re-parsed as items (scratch `c4.tg`) [reproduced] |
| syntax 10 quadratic lookahead/diagnostics | still present (F2, F29) |
| syntax 11, 12, 13 | still present (F28) |
| syntax 14 ternary_ahead into JSX | not reproduced |
| hir C1 handler clause boundary | still present (F12, known h_c1) |
| hir M1 barrel type re-export | still present (F21) |
| hir M2 raw-string pattern | still present (F13) |
| hir M3 invariants | still present (F19) |
| hir M4 refinements ignored outside params/returns | not re-tested |
| hir M5 op named like JS global | still present (F16) |
| hir M6 `_` capture shadow | still present (F30) |
| hir M8 PascalCase binds | still present (F14) |
| hir M9 untracked fs I/O in salsa query | not re-tested |
| hir M10 JS identifier hygiene | still present (F15) |
| hir m1 multi-line strings | still present (F27) |
| hir m2 JSX entities | still present (F31) |
| hir m3 top-level mut from fn | still present (F31) |
| hir m5 silent depth cut-off | still present and now shown to be a soundness hole (F6, F7) |
| hir m6 local fn generics/receiver dropped | changed: `fn id<T>(…)` / `fn Int::double(self)` inside a block are now parse errors; attributes on a local fn are a parse error ("expected a `while` loop after the attributes") |

## Done well
- The lexer is total and byte-exact (every byte lands in a token; BOM, CR, CRLF, U+2028 handled; no lexer crash in fuzzing).
- Habit diagnostics are specific and carry machine fixes (`;`, `++`, `===`, `?.`, `??`, ternary, `as`, regex literals, double-quoted/backtick strings, `-x ** y`).
- Numeric and escape validation is strict (see refuted list).
- Scope/closure/loop legality checks and import-cycle handling are solid.
- Attribute placement and arity are mostly validated.
- `sumu fmt` is idempotent on the corpus and preserves comments.

## Not covered
- `togi_syntax_codegen` and `generated/`; `sumu lsp` and the bundler plugin were not driven directly (only the shared parser through `togi`/`sumu fmt`/`sumu lint`).
- Byte-for-byte CST losslessness was only checked indirectly (fmt round-trips, tree dumps), not with a dedicated reconstruct-and-compare harness; `sumu migrate` not exercised.
- hir M4 (refinement positions), M9 (salsa fs I/O), `item_tree.rs`/`body.rs` data structures, `resolution/effects.rs` effect-alias fetch classification and `resolution/type_checks.rs` were not reviewed in depth; namespace-member resolution and default exports only smoke-tested.
- JSX parsing got one smoke test plus the 30% `.tgx` share of the fuzz runs.
- F8/F23/F25 surfaced in this area but live in togi_types; root cause not isolated.
