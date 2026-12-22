# togi_dts review v2: the JS/TS boundary in both directions

Commit 64c0503. Scope: `crates/togi_dts/src/**`, plus the consumer side of ADR-0028 in `crates/togi_types/src/pkg_interface.rs` where it forms the trust boundary.

Paths are relative to `crates/togi_dts/src/` unless they start with `crates/`.

## How findings were confirmed

- Binaries: `bin/togi` (check, build), node v26.15.1, tsc 6.0.3.
- Scratch projects: `v2/scratch/dts/p1` (inbound), `p2` (outbound), `p3` (cross-package).
- The fake JS dependency used by most inbound repros is `v2/repro/dt_fakepkg/` (install it as `node_modules/fake`). Its `.d.ts` declares `str(): string`, `num(): number`, `maybe(): string | undefined`, `nul(): string | null`, `takeStrs(xs: string[]): void`, `takeGetter(s: { get(): number }): number`, `cb(f: (x: string) => void): void`.
- Command for each inbound repro: `togi check src/<name>.tg`, then `togi build src/<name>.tg --out-dir out` and `node out/<name>.js`.
- Evidence tags: [reproduced] = ran with the real binary; [code-confirmed] = read in the current source only; [suspected] = not confirmed.

Findings were appended as they were confirmed, so M-N, M-O and M-P (all major) sit after the first block of minor findings. Counts: 3 critical, 16 major, 6 minor entries plus a table of old minors re-read in code.

---

## Critical

### C1 (old C1, still present). TS `any` and untyped packages flow into concrete togi types
- **Where:** `extern_check/check.rs:90` (`declare const {name}: any;` for packages without types), `extern_check/emit.rs:251-272` (`emit_boundary`), `extern_check/map.rs:78` (TS2307/TS7016 dropped).
- **Status:** known, re-confirmed today by the coordinator (`d_c1`, `d_c2`). Not re-run.
- **Evidence:** [reproduced] (known).

### C2 (old C2, still present). Most togi-typed positions are never boundary-checked
- **Where:** boundaries are created only by `let_boundary` (`extern_check/boundaries.rs:34`), `return_boundary` (`:61`) and `param_boundaries` (`:70`, which returns early for resolved callees at `:78` and only looks at positional arguments of bare-name togi functions). Assignments are only checked when the *target* is extern (`extern_check/collect.rs:49`, `extern_check/walk.rs:200`).
- **What goes wrong:** a JS `string` reaches an `Int` in every position below with `togi check` exit 0.
- **Trigger:** `v2/repro/dt_unchecked.tg`:
  ```togi
  import { str } from 'fake'
  struct P { n: Int }
  fn takeInt(n: Int) -> Int = n + 1
  fn pick(c: Bool) -> Int with Js {
    let v: Int = if c { str() } else { 1 }
    v
  }
  fn main() -> () with Js {
    let p = P { n: str() }
    let mut k: Int = 0
    k = str()
    let mut xs: Array<Int> = []
    xs.push(str())
    let ys: Array<Int> = [str()]
    let o: Option<Int> = Some(str())
    let t: (Int, Int) = (str(), 1)
    let q: { a: Int } = { a: str() }
    let w = str() |> takeInt
    let r: Result<Int, String> = Ok(str())
    console.log(p.n + 1, k + 1, xs[0], ys, o, t, q.a + 1, w, r, pick(true) + 1)
  }
  main()
  ```
- **Output:** `togi check` exit 0. Runtime prints `s1 s1 s [ 's' ] s [ 's', 1 ] s1 s1 { ok: true, value: 's' } s1`.
- **Per-position results (each run alone, all exit 0):**

  | Position | Checked? |
  | --- | --- |
  | `let n: Int = str()` | yes (TS2322) |
  | `takeInt(str())` | yes (TS2322) |
  | `let w: Int = maybe()` | yes (TS2322) |
  | struct field `P { n: str() }` | no |
  | assignment `k = str()`, compound `k += str()` | no |
  | method argument `xs.push(str())` | no |
  | array literal element, tuple element, record field | no |
  | `Some(str())`, `Ok(str())` | no |
  | pipe `str() \|> takeInt` | no |
  | `if` / `match` branch value into an annotated `let` | no |
  | destructuring `let (a, b): (Int, Int) = (str(), 2)` | no |

- **Evidence:** [reproduced].

### C3 (old C3, still present). `Int` is `number` in the shadow, so non-integers enter `Int`
- **Where:** `extern_check/ts_type.rs:29`, `emit/types.rs:19`.
- **Status:** known, re-confirmed today (`d_c3`); `let w: Int = num()` also passes here.
- **Evidence:** [reproduced] (known).

---

## Major

### M-A (new). Importing a name the typed package does not export passes `togi check`
- **Where:** `extern_check/map.rs:96` drops every diagnostic outside a recorded interaction span; import lines (`extern_check/imports.rs:85-135`) record no span. TS2305 on the import line is therefore discarded, and the unresolved binding is then `any` at every use.
- **Trigger:** `v2/repro/dt_imp1.tg`:
  ```togi
  import { nope } from 'fake'
  fn main() -> () with Js {
    console.log(nope('x'))
  }
  main()
  ```
- **Output:** `togi check` exit 0. Runtime: `SyntaxError: The requested module 'fake' does not provide an export named 'nope'`.
- **Also:** the same happens when the bad name is unused next to a used good one (`import { nope, str }`), and for a `@togi` tag that names a function the package does not export (`v2/repro/dt_xpkg/app/liar3.tg`).
- **Fix:** record a span for each import specifier and map TS2305/TS2614/TS1192 to it.
- **Evidence:** [reproduced].

### M-B (old M9, still present). The shadow check fails open on shadow syntax errors and on program-creation failure
- **Where:** `shadow/mod.rs:175` reads only `get_semantic_diagnostics`; `shadow/mod.rs:268` (`failed`) reports a code-0 diagnostic at offset 0, which `extern_check/map.rs:96` always drops.
- **Trigger (syntax error):** `v2/repro/dt_kw_switch.tg`. togi accepts `switch`, `var` and `debugger` as identifiers; the shadow then contains `let switch: number = …`.
  ```togi
  import { takeStrs } from 'fake'
  fn main() -> () with Js {
    let switch = 5
    takeStrs(switch)
  }
  main()
  ```
- **Output:** `togi check` exit 0, although a `number` is passed to `string[]`. With any other name the same program reports TS2345. (The emitted JS is also invalid: `const switch = 5;`. That part belongs to codegen.)
- **Program-creation failure:** [code-confirmed] only; I found no input that makes `new_program` fail.
- **Fix:** collect syntactic diagnostics for the shadow file and report any as an internal error on the module; report `failed()` unconditionally.
- **Evidence:** [reproduced] for the syntax-error path.

### M-C (old M1, still present). `Unknown`, generic `T` and `Array<Unknown>` are passed to typed JS parameters
- **Where:** `extern_check/packages.rs:16` (`is_concrete` false for `Unknown`/`Param`/`Var`), `extern_check/emit.rs:193` (`any` declaration) and `:337` (`(undefined as any)` placeholder).
- **Trigger:** `v2/repro/dt_m1.tg`:
  ```togi
  import { takeStrs } from 'fake'
  fn f(u: Unknown) -> () with Js { takeStrs(u) }
  fn g<T>(x: T) -> () with Js { takeStrs(x) }
  fn main() -> () with Js {
    f(42)
    g(42)
  }
  main()
  ```
- **Output:** `togi check` exit 0. Runtime: `TypeError: xs.push is not a function`.
- **Also:** `v2/repro/dt_m1c.tg` passes `Array<Unknown>` holding `[1, 2]` to `takeStrs(xs: string[])`; exit 0, and JS then pushes a string into it (`[ 1, 2, 'x' ]`).
- **Evidence:** [reproduced].

### M-D (old M2, still present). Closure parameter annotations are dropped in the shadow
- **Where:** `extern_check/emit_ctor.rs:128-152` emits `(x) => …` and never reads the annotation.
- **Trigger:** `v2/repro/dt_m2b.tg`:
  ```togi
  import { cb } from 'fake'
  fn main() -> () with Js {
    cb((x: Int) => {
      let y: Int = x + 1
      console.log(y)
    })
  }
  main()
  ```
- **Output:** `togi check` exit 0. Runtime prints `hello1` for a value typed `Int`.
- **Changed since v1:** when the closure body passes `x` to a togi function (`add1(x)`), the mismatch is now reported (TS2345).
- **Evidence:** [reproduced].

### M-E (old M3, still present). A shadowing `let` reuses the earlier, narrowed shadow binding
- **Where:** `extern_check/emit.rs:605-609`.
- **Trigger:** `v2/repro/dt_m3.tg`:
  ```togi
  import { maybe, str } from 'fake'
  fn main() -> () with Js {
    let s = str()
    if s == undefined { return }
    let s = maybe()
    console.log(s.length)
  }
  main()
  ```
- **Output:** `togi check` exit 0. Runtime: `TypeError: Cannot read properties of undefined (reading 'length')`.
- **Evidence:** [reproduced].

### M-F (old M10, still present). Shadow `Ref<T>` has `get`/`set`/`update` that the runtime object lacks
- **Where:** `extern_check/ts_type.rs:150-160`; the `.d.ts` side says `{ value: T }` (`emit/types.rs:122`).
- **Trigger:** `v2/repro/dt_m10.tg`:
  ```togi
  import { takeGetter } from 'fake'
  fn main() -> () with Js {
    let r = Ref::new(1)
    console.log(takeGetter(r))
  }
  main()
  ```
- **Output:** `togi check` exit 0. Runtime: `TypeError: s.get is not a function`.
- **Evidence:** [reproduced].

### M-G (old M5, still present). Relative `.d.ts` siblings: wrong file chosen, and their own imports become `any`
- **Where:** `extern_check/imports.rs:140-178` (`find_relative_dts`; `bases.sort()` at `:154` puts the project root before the file's directory) and `:73-77` (the sibling is served as `__togi_sib_N.d.ts` at the shadow root, so its own relative imports do not resolve).
- **Trigger 1 (`v2/repro/dt_sib3.tg`, files in `v2/repro/dt_sibling/`):** `src/sib3.tg` imports `./util2.js`. `src/util2.d.ts` says `h(): string`; an unrelated `util2.d.ts` at the project root says `h(): number`. `let n: Int = h()` passes: the root file was used.
- **Trigger 2 (`v2/repro/dt_sib1.tg`):** `src/sub/util.d.ts` contains `import type { T } from './types'; export declare function f(): T;` and `src/sub/types.d.ts` has `type T = string`. `let n: Int = f()` passes (exit 0). The control `g(): string` in the same file is rejected with TS2322.
- **Evidence:** [reproduced] (both by `togi check` exit code against a failing control).

### M-H (old M6, still present). Generator functions are declared as plain functions in `.d.ts`
- **Where:** `emit/render.rs:162-211` (`fn_decl`), `emit/types.rs:289` (`promise_ret`). `emit/tags.rs:182` prints every effect operation as `fn`, so `ctl` is lost in the `@togi effect` tag too.
- **Trigger:** `v2/repro/dt_o1_outbound.tg`:
  ```togi
  export effect Abort { ctl abort(msg: String) -> Never }
  export fn run(x: Int) -> Int with Abort {
    if x > 0 { abort('no') }
    x
  }
  ```
- **Output:** `.d.ts` says `export function run(x: number, handlers: { Abort: Abort }): number;` and `/** @togi effect Abort { fn abort(msg: String) -> Never } */`. The JS is `export function* run(x, $h)`. A TS caller that type-checks (`const n: number = run(1, {...})`) gets `[object Generator]` at runtime (`v2/repro/dt_xpkg/use_o1.mjs`). Same for `hof` and effect-polymorphic `poly<e>`.
- **Evidence:** [reproduced].

### M-I (new). A non-exported type used in an exported signature is emitted as an undeclared name
- **Where:** `emit/render.rs:39-56` skips non-exported `struct`/`enum`/`type` items, while `emit/ctx.rs:284` (`ts_name`) still prints the bare name. Nothing rejects the program.
- **Trigger:** (in `v2/repro/dt_o1_outbound.tg`)
  ```togi
  struct Priv { n: Int }
  export fn mk() -> Priv = Priv { n: 1 }
  ```
- **Output:** `togi build` exit 0; `.d.ts` contains `export function mk(): Priv;` with no declaration of `Priv`. `tsc --strict` on a consumer: `out/o1.d.ts(5,23): error TS2304: Cannot find name 'Priv'.` With `skipLibCheck` (the common setting) the type silently becomes `any` for TS consumers. The `@togi fn mk() -> Priv` tag has the same dangling name for togi consumers.
- **Fix:** either reject private types in exported signatures, or emit the declaration unexported.
- **Evidence:** [reproduced].

### M-J (old M8, still present). User doc text can forge or corrupt the `@togi` tag that downstream togi packages trust
- **Where:** `emit/util.rs:90-126` (`togi_doc_block` keeps user doc text verbatim and appends the real tag *after* it); reader `crates/togi_types/src/pkg_interface.rs:987-1012` (`fn_tag_signatures` scans raw text for `@togi` anywhere) and `:480-487` (first tag with a matching name wins).
- **Trigger:** `v2/repro/dt_xpkg/lib/src/index.tg`, built to `dist/` and installed as `node_modules/lib`:
  ```togi
  /**
   * Adds numbers. In older togi this was written as:
   * @togi fn add(a: String, b: String) -> String
   */
  export fn add(a: Int, b: Int) -> Int = a + b

  /** Returns the title; see `@togi fn title() -> Int` for the tag syntax. */
  export fn title() -> String = 'x'
  ```
  Emitted block for `add` carries both lines, the forged one first.
- **Output in the consumer (`v2/repro/dt_xpkg/app/main4.tg`, `main3.tg`):**
  - `let s: String = add('a', 'b')` passes `togi check` (exit 0); `add(1, 2)` is rejected with `expected String, found Int`.
  - `let t: Int = title()` reports `expected Int, found ` with an empty type name: the inline mention was parsed as the signature and produced a broken type.
- **Fix:** escape `@togi` in user doc text on emit; on read accept only the last tag of the block directly before the declaration.
- **Evidence:** [reproduced].

### M-K (old M7, still present). Method tags are written like plain functions and shadow a plain function of the same name
- **Where:** `emit/tags.rs:60-61` prints `fn {item.name}` for a method (JS export `Shape$area`).
- **Trigger:** same `lib` package:
  ```togi
  export struct Shape { w: Number }
  export fn Shape::area(self) -> Number = self.w
  export fn area(r: Int) -> Int = r
  ```
  The `.d.ts` has `/** @togi fn area(self: Shape) -> Number */ export function Shape$area(...)` before `/** @togi fn area(r: Int) -> Int */ export function area(...)`.
- **Output in the consumer:** `import { area } from 'lib'`, then `area({ w: 2 })` reports `expected Shape, found { w: Int }`: the plain function `area(r: Int)` is typed with the method's signature.
- **Evidence:** [reproduced].

### M-L (new, design risk). A `@togi` tag overrides the TypeScript declaration next to it, with no consistency check and no shadow check
- **Where:** `crates/togi_types/src/pkg_interface.rs:459-490`. Once a tag gives the import a togi function type it is no longer `Extern`, so `extern_check` never looks at it.
- **Trigger:** `v2/repro/dt_xpkg/liar/` (a hand-written JS package) and `app/liar2.tg`:
  ```ts
  /** @togi-interface 1 */
  /** @togi fn honest(s: String) -> Int */
  export declare function honest(s: string): string;
  ```
  ```togi
  import { honest } from 'liar'
  fn pure(s: String) -> Int = honest(s) + 1
  ```
- **Output:** `togi check` exit 0; runtime prints `x1`. The call is also accepted in a function with no `Js` effect.
- **Note:** ADR-0028 says tags are "trusted the same way `.d.ts` files are", so trusting the package is intended. What is not covered is the tag contradicting the `.d.ts` in the same file: one comment line turns any JS package into pure, fully typed togi code and bypasses ADR-0004/0016/0019. `togi.lock` pins the entry hash, which limits later tampering but not the first install.
- **Fix:** when a tag is used, check the adjacent TS declaration against the tag's rendered TS type in the shadow program, and report a mismatch.
- **Evidence:** [reproduced].

### M-M (new). A dependency's `package.json` can crash the compiler by stack overflow
- **Where:** `crates/togi_types/src/pkg_interface.rs:87-151` (`JsonParser::parse_value`, recursive, no depth cap). Strictly outside `togi_dts`, but it is the resolver for the ADR-0028 boundary.
- **Trigger:** `v2/repro/dt_deep_package_json.sh`: any key in `node_modules/deep/package.json` holding 300000 nested `[`.
- **Output:** `thread 'main' has overflowed its stack` / `fatal runtime error: stack overflow, aborting`, exit 134. Depth 3000 is fine.
- **Not affected:** a deeply nested `tsconfig.json` (now parsed by `jsonc-parser`; exit 0). The old nit about `shadow/json.rs` is fixed.
- **Evidence:** [reproduced].

---

## Minor

### m-a (old m1, still present). Raw and triple-quoted literal types are copied verbatim into TS
- **Where:** `emit/types.rs:68`, `extern_check/ts_type.rs:93`.
- **Trigger:** `v2/repro/dt_lit2.tg`: `export type Sep = r'\n' | 'b'`, `export type T3 = '''x'''`.
- **Output:** `.d.ts` contains `export type Sep = r'\n' | 'b';` and `export type T3 = '''x''';`; `tsc` reports `TS1005: ';' expected` and five more syntax errors. In the shadow the same text yields unrelated diagnostics shown to the user (`TS2304: Cannot find name 'r'`, `TS2362`, `TS2363`).
- **Also:** `emit/util.rs:93` rewrites `*/` to `* /` inside the tag, so `fn sep(s: 'a*/b')` is tagged `'a* /b'`: togi consumers see a different literal type than TS consumers.
- **Evidence:** [reproduced].

### m-b (new). A branded newtype over `Result` binds the brand to the error arm only
- **Where:** `emit/util.rs:6-12` (`needs_parens` covers `Union`, `Function` and `Option`, not `Result`), used at `emit/decls.rs:16-21`.
- **Trigger:** `export struct Res(Result<Int, String>)`.
- **Output:** `export type Res = { readonly ok: true; readonly value: number } | { readonly ok: false; readonly error: string } & { readonly __togi_brand: "Res" };`. `const plain: Res = { ok: true, value: 1 }` type-checks under `tsc --strict`, so the brand is bypassed for the `ok` arm.
- **Evidence:** [reproduced].

### m-c (new). `types` in a dependency's `package.json` may point outside the package
- **Where:** `crates/togi_types/src/pkg_interface.rs:279-284` (`add_candidate`: `pkg_dir.join(rel)` with no `..` or absolute-path check).
- **Trigger:** `v2/repro/dt_xpkg/trav/package.json` with `"types": "../../../outside/secret.d.ts"`, and again with an absolute path.
- **Output:** the outside file is read and its `@togi` tags are used (`leak('x')` is typed `Int` from that file: `expected String, found Int`).
- **Impact:** small. Only lines shaped like `@togi fn name(...)` influence anything, and they surface only as type names in diagnostics. TypeScript itself also follows `types` outside the package.
- **Evidence:** [reproduced].

### m-d (new). `@__NO_SIDE_EFFECTS__` in `.d.ts` without the matching JS annotation for methods
- **Where:** `emit/render.rs:203-207`.
- **Observed:** `export fn Shape::area(self)` gets `/* @__NO_SIDE_EFFECTS__ */` in the `.d.ts`, but the emitted `export function Shape$area(self)` in JS has none (the plain functions `mk`, `area`, `gen` have it in both). Harmless today; the comment claims "mirroring the emitted JavaScript".
- **Evidence:** [reproduced] (output of `dt_o1_outbound.tg`).

---



### M-N (old M4, still present). Assignments inside a non-emittable statement keep stale narrowing
- **Where:** `extern_check/emit_expr.rs:95` (`Match`, `Handle` and others are not emittable and become a placeholder through `emit_arg`), reached from `extern_check/emit.rs:703-707`.
- **Trigger:** `v2/repro/dt_m4.tg` (`flip()` is declared `string | undefined`; it returns a string on the first call and `undefined` afterwards):
  ```togi
  import { flip } from 'fake'
  enum Mode { A, B }
  fn run(mode: Mode) -> () with Js {
    let mut v = flip()
    if v == undefined { return }
    match mode {
      A => { v = flip() },
      B => {},
    }
    console.log(v.length)
  }
  run(A)
  ```
- **Output:** `togi check` exit 0. Runtime: `TypeError: Cannot read properties of undefined (reading 'length')`.
- **Evidence:** [reproduced].

### M-O (new). Return-only generics and index signatures behave like `any` at a boundary
- **Where:** `extern_check/emit.rs:251-272` (`const __togi_bound_N: T = <expr>` lets TS infer a return-only type parameter from `T`); `shadow/mod.rs:296-318` (`shadow_options` does not set `noUncheckedIndexedAccess`).
- **Trigger:** `v2/repro/dt_k_gen2.tg` with `v2/repro/dt_kindspkg/` as `node_modules/kinds`. The `.d.ts` declares `genNoInfer<T>(): T`, `idx: { [k: string]: number }` and `class Foo { n: number; get g(): string; m(): number }`.
  ```togi
  import { genNoInfer, idx, Foo } from 'kinds'
  struct P { n: Int }
  fn inc(n: Int) -> Int = n + 1
  fn main() -> () with Js {
    let n: Int = genNoInfer()
    let m: Int = idx['missing']
    let p: P = new Foo()
    console.log(inc(n), inc(m), p)
  }
  main()
  ```
- **Output:** `togi check` exit 0. Runtime prints `str1 NaN Foo { n: 1 }`: a string and `undefined` are in `Int` bindings, and a class instance with a getter and a prototype is a togi `struct`.
- **Why it matters:** `f<T>(): T` is a common shape in real typings (`axios.get<T>`, `querySelector<T>`, store getters). The boundary annotation itself supplies `T`, so the check is vacuous.
- **Fix:** probe the expression's type without the contextual annotation first (`const __p = <expr>; const __b: T = __p;`), and set `noUncheckedIndexedAccess` in the shadow options.
- **Evidence:** [reproduced].

### M-P (new). Each shadow check keeps about 9 MB that is never released in the process
- **Where:** `shadow/mod.rs:206-262` (`build_shadow_program`): `tsrs_compiler::new_program` returns `&'static Program`, and `check_shadow_ts` builds a fresh one per module (`shadow/mod.rs:166-171`; the doc comment says "no caching between calls"). The JSDoc lookup (`shadow/jsdoc.rs:131`) builds one more per uncached hover.
- **Trigger:** `v2/repro/dt_shadow_mem.sh`: a package of N modules, each `import { str } from 'fake'` plus `export fn fN() -> String with Js = str()`; `togi check .`.
- **Output (max RSS, `/usr/bin/time`):**

  | Modules with an extern interaction | Max RSS | Wall time |
  | --- | --- | --- |
  | 1 | 34 MB | 0.02 s |
  | 10 | 118 MB | 0.24 s |
  | 40 | 369 MB | 0.95 s |
  | 150 | 1295 MB | 3.72 s |
  | 150, no extern interaction (control) | 16 MB | 0.01 s |

- **Impact:** a 1000-module package that touches JS needs roughly 9 GB for one `togi check`. Long-lived processes (`sumu lsp` at `crates/sumu_lsp/src/diagnostics.rs:127`, `sumu build --watch`, the napi addon at `crates/togi_napi/src/core.rs:175`) grow on every re-check. I measured only the CLI; the long-lived cases follow from the same call and are [code-confirmed].
- **Fix:** build one program per package (all shadow files as roots) or reuse the lib/`node_modules` part across modules; confirm with tsrs how a program is meant to be freed.
- **Evidence:** [reproduced] (CLI).

## Minor (continued)

### m-e (old m9, still present). JS reserved words are emitted as identifiers in `.d.ts`
- **Where:** `emit/util.rs:17-23` (`is_ident`), `emit/util.rs:139-145` (`param_name`), `emit/render.rs:209`.
- **Trigger:** `v2/repro/dt_o2_outbound.tg`: `export fn kw(var: Int, function: Int, debugger: Int) -> Int = var` and `export fn switch(x: Int) -> Int = x`.
- **Output:** `togi build` exit 0. `.d.ts` has `export function kw(var: number, function: number, debugger: number): number;` and `export function switch(x: number): number;`; `tsc` reports 14 syntax errors (`TS1390: 'var' is not allowed as a parameter name`, `TS1359: ... 'switch' is a reserved word`). The JS has the same names and does not parse either (codegen's part).
- **Evidence:** [reproduced].

### m-f (old M7, alias part, still present). An aliased export is tagged with its local name
- **Where:** `emit/tags.rs:60-61`.
- **Trigger:** `fn add(...)` with `export { add as plus }` (same repro file).
- **Output:** `/** @togi fn add(a: Int, b: Int) -> Int */ export function plus(a: number, b: number): number;`. A togi consumer importing `plus` finds no tag and falls back to `Extern`; one importing `add` gets a precise type for a name the JS does not export (and, by M-A, no error).
- **Evidence:** [reproduced] for the emitted text; consumer effect [code-confirmed].

### m-g. Old minor findings re-checked by reading the current code only
| Old id | Subject | Status | Where now |
| --- | --- | --- | --- |
| m2 | Shadow `Option` omits the nested-`None` symbol that the `.d.ts` renderer adds | still present [code-confirmed] | `extern_check/ts_type.rs:102-111` vs `emit/types.rs:145-176` |
| m3 | `fn_params` keys methods and plain functions under one name | still present [code-confirmed] | `extern_check/map.rs:33-37` |
| m4 | Range-loop variable is `any` in compound emission | still present [code-confirmed] | `extern_check/emit.rs:658` |
| m5 | `?` / `.try` emitted as their operand | still present [code-confirmed] | `extern_check/emit_expr.rs:80` |
| m6 | Shadow tsconfig is looked up from the nearest `node_modules` root, not the source file | still present [code-confirmed] | `shadow/mod.rs:230` |
| m7 | `package_has_types` text heuristic | fixed: `oxc_resolver::resolve_dts` | `extern_check/packages.rs:63-85` |
| m8 | Sibling alias collisions (`a-b.tg` / `a_b.tg`, `x.tg` / `x.tgx`) | still present [code-confirmed] | `extern_check/siblings.rs:27-44` |
| m10 | Tags drop contracts, `ctl`, exported name, module identity | still present for `ctl` and the exported name (see M-H, m-f); the rest not re-checked | `emit/tags.rs` |
| M11 | `emit_dts` is salsa-tracked but reads `tsconfig.json` from disk untracked | still present [code-confirmed] | `emit.rs:21`, `emit/ctx.rs:31` |

### Nits
- Shadow diagnostics shown to the user contain absolute local paths (`Type 'import("/home/.../node_modules/kinds/index").Color' is not assignable…`), so diagnostic text is machine-dependent.
- `interface::parse_togi_dts_interface` is still a second, test-only copy of the reader in `crates/togi_types/src/pkg_interface.rs`.
- `OverlayFs::get_accessible_entries` still appends virtual entries in hash order (`shadow/host.rs:71-82`).
- `OverlayFs` forwards `write_file`, `remove` and `chtimes` to the real file system (`shadow/host.rs:52-66`). `noEmit` is set, so nothing calls them today; a read-only overlay would make that certain.

---

## Refuted or not reproducing

- **Malformed `.d.ts` in a dependency:** no panic. A file with a syntax error after a valid declaration still checks the valid part (`let n: Int = s()` reports TS2322).
- **Huge union (20000 members), self-recursive generic type, 40-level recursive conditional type, two packages that re-export each other:** `togi check` finishes promptly with ordinary diagnostics; no hang, no panic.
- **Deeply nested `tsconfig.json` (300000 levels):** exit 0, no crash (old nit fixed).
- **`@types/<pkg>` for a package without its own types:** resolved and checked (TS2322 reported).
- **Correctly rejected at an annotated `let`:** `string | null` into `Option<String>`, `Promise<string>` into `String`, `readonly number[]` into `Array<Int>`, a `readonly` tuple, a TS `enum` member into `String`, a default-import member, a namespace-import member and a missing namespace member (TS2339), a conditional return type, an overloaded function, `this`-typed function called bare (TS2684), an unknown `window` property, `globalThis.whatever` (TS7017).
- **`@togi` tag inside a string-literal type** (`export declare const note: "@togi fn parse(s: String) -> Int";`): not accepted; the trailing quote makes the signature unparsable and the import stays `Extern` (then checked by the shadow). The raw-text scan is still there, so this is luck rather than design.
- **Breaking out of the tag comment with `*/`:** not possible. `togi_doc_block` rewrites `*/` to `* /` and newlines to spaces in the tag (the cost is the changed literal in m-a). User doc comments are single lexer tokens and cannot contain `*/`.
- **Non-deterministic output:** three builds of the same module produced byte-identical `.js`, `.d.ts` and `.js.map`.
- **Unbounded JSDoc cache growth:** the LSP cache (`crates/sumu_lsp/src/hover.rs:197-222`) is keyed by (directory, specifier, export name) and overwritten on rebuild, so it is bounded by the imports the user hovers. Unresolved lookups are never fresh and are rebuilt on every hover, which is the documented choice (each rebuild costs one program; see M-P).

## Done well

- `togi.lock` pins the hash of each `@togi` dependency entry; adding or changing one makes `check` fail with a clear "togi.lock drift" error until the lock is re-pinned.
- Package type detection now uses `oxc_resolver` with TypeScript semantics (`exports.types`, `typesVersions`, `@types` fallback); the old text heuristic is gone.
- The shadow runs with `strict` hard-coded; a project tsconfig can change `lib`, `types`, `paths` and `jsx` but cannot turn strictness off.
- The JSDoc lookup validates names before interpolating them into the shadow source, quotes the specifier with `serde_json`, and never caches an unresolved lookup.
- Recursion is capped in type rendering, expression emission, alias chasing and tsconfig `extends`; hostile `.d.ts` shapes did not hang or crash.
- No `any` in emitted `.d.ts`; `Extern` renders as `unknown` (`export const ext: unknown;`).
- Strings, keys and specifiers are quoted through one escaping routine; I found no way to inject code into the shadow program or the `.d.ts` from string contents.
- Handler-parameter name clash is handled (`handlers` parameter becomes `$handlers`), and `Async` rows render `Promise<T>` matching the `async function` in JS.
- Output is deterministic across runs.

## Not covered

- `.tgx` / JSX shadow emission (`emit_jsx`, `emit/jsx_source.rs`) and the `Jsx` type in `.d.ts`.
- ADR-0024 collection projection (`extern_check/projection.rs`) beyond reading it for file access and recursion bounds; its textual `.d.ts` parsing was not tested.
- `sumu lsp`, `sumu build --watch` and the napi addon were not run; statements about them are from code.
- Symlinked packages, pnpm-style nested `node_modules`, Windows paths, `typesVersions`, and cases where type resolution and runtime resolution pick different files.
- Program-creation failure in tsrs (the `failed()` path) was not triggered.
- Derive tags (`#[derive(...)]` in `@togi`), contracts in tags, and what `togi_verify` takes from a dependency's tags.
- Old m2, m3, m4, m5, m6, m8 and M11 were re-read, not re-run.
