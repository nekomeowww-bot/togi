# Tooling / editor / npm packages — security audit + code review (v2)

Repo: togi @ 64c0503. Reviewer area: `sumu fmt`, `sumu migrate`, `sumu lint` fixes, `sumu lsp`, `packages/vscode`, npm packages, `togi_db` diagnostics rendering.
Binaries used: `togi-review/v2/bin/{togi,sumu}`. Scratch: `togi-review/v2/scratch/tooling/`. Repros: `togi-review/v2/repro/te_*`.
Evidence tags: [reproduced] / [code-confirmed] / [suspected].

(This file is written incrementally; sections are appended as findings are confirmed.)

## 1. `sumu fmt`

### Method
- Copied every `.tg`/`.tgx` under `crates/*/tests/fixtures`, `packages/std`, `packages/vscode/e2e/fixture` (344 files) to scratch. 244 format successfully, 100 are refused (99 are `err/` fixtures with parse errors, 1 is the vscode e2e fixture containing `const`).
- Idempotence: fmt twice == fmt once for all 244. [reproduced]
- Parse-tree shape (`togi parse` with offsets/trivia/commas stripped, `te_shape.sh`) identical before/after for all 47 files that changed. `togi check` status and diagnostics count identical; `//` comment multiset identical; `sumu run` output identical for all run fixtures (2 differ only in line numbers of a pre-existing diagnostic).
- Mutation fuzz (`te_mutate.mjs`): (a) all lowercase identifiers lengthened by 23 chars to force width breaks (224 files still parse), (b) lines joined after `(`/`[`/`,` and before `)`/`]` (244), (c) CRLF (244). For all: fmt succeeds, tree shape unchanged, idempotent. [reproduced]
- 130 hand-written operator/unary/comment/newline snippets (`te_snips1.txt`, `te_snip.sh`): no shape change anywhere. Siblings of the "space after `return` before unary operand" bug (`a - -b`, `- -a`, `!!t`, `a<-b`, `a..-b`, `return -a/!t/[a]/(a)`, `=> -x`, `in -1..2`, `match -a`, arms starting with `(`/`[`/`-` after comma-drop) are all handled.

### Conclusion
No meaning-changing output found; one text-losing case (F-0 below). The design is otherwise sound: tokens re-emitted verbatim, width breaks only before tokens in the parser's `CONTINUATION` set (`break_.rs:139-160` vs `togi_syntax/src/grammar/expression/mod.rs:46`), and a round-trip guard (`lib.rs:76-83`). Residual risk [code-confirmed]: the guard compares significant token *texts* only and ignores every `COMMA` (`tokens.rs:329-346`), not tree shape; a future newline bug that moves a statement boundary without changing tokens (`a⏎(b)` vs `a(b)`) would pass it. Recommend comparing the kind-sequence of the CST (or node shape) too.

### F-0 (major, still present from v1 F3) comments attached to a dropped match-arm comma are deleted [reproduced]
`crates/sumu_fmt/src/formatter.rs:55-67` (a dropped comma re-emits only its *trailing* comments), `pairs.rs` (`drop_commas` for multiline `Arms`), and the guard ignores comments (`tokens.rs:329-346`). Repro `te_fmt_refusals/comment_lost_before_arm_comma.tg`:
```togi
fn f(a: Int, b: Int) -> Int = match a {
  1 => a
  /* lead */ , 2 => b // t
  // own line
  , _ => 0
}
```
`sumu fmt` (exit 0) writes `1 => a⏎ 2 => b // t⏎ _ => 0` — `/* lead */` and `// own line` are gone. Leading-comma arm lists are unusual, but this is silent loss of user text (a commented-out arm or a licence/TODO note). Fix: emit `leading_comments` of dropped commas too, and add a comment-multiset check to the round-trip guard.

### F-1 (minor, still present from v1 F1) `.tgx` with adjacent JSX expression children is refused [reproduced]
`crates/sumu_fmt/src/spacing.rs` (`needs_space` for `}` `{`). Input `fn view(a: String, b: String) = <p>{a}{b}</p>` → `internal error: formatted output does not round-trip`, exit 1. Repro: `te_fmt_refusals/jsx_adjacent_children.tgx`. Not corrupting, but `sumu fmt`/LSP formatting are unusable on a very common JSX shape. (v1 rated major; downgraded since the guard prevents damage.)

### F-2 (minor, still present from v1 F2) trailing line comment before a glued token is refused [reproduced]
`let c = [ // lc⏎ ]` and `if t { a } // lc⏎ else { b }` → `internal error: formatted output does not round-trip` (the `]`/`else` is emitted on the comment's line and swallowed). Repro: `te_fmt_refusals/comment_in_empty_list.tg`, `comment_before_else.tg`. `emit.rs:20-60`, `break_.rs:50-52` (`ELSE_KW` → always `Inline`, ignoring `force_break`).

### F-3 (nit) trailing line comment after a call explodes the call [reproduced]
`let y = g(x) // c` → `g(⏎ x,⏎) // c` because `finish_pairs` counts the closer's *trailing* comment (`pairs.rs`: `(open + 1 ..= close).any(has_line_comment)`). Also trailing whitespace inside `// comment   ` is kept verbatim, and CRLF is normalised to LF except inside multi-line string/comment tokens (mixed endings).

## 2. `sumu migrate`

### M-1 (major; v1 M1 static claim (a) — CONFIRMED, partially mitigated) grit metavariables capture across statement boundaries; a capture that still parses silently changes meaning [reproduced]
`crates/sumu_migrate/src/grit.rs:608` (`meta_ends`: stops only at depth-0 comma/closer; newlines are trivia) + `GritRule::apply` (leftmost cursor).
Repro `te_migrate_cross_stmt/`:
```
# m3.grit
`$x.unwrap()` => `unwrap($x)`
# m3.orig.tg
fn f(foo: Opt, bar: Int) -> Int {
  bar
  (foo).unwrap()
}
$ sumu migrate m3.grit m3.tg     → "m3.tg: migrated (m3.grit, 1 edit(s))", exit 0
  unwrap(bar
  (foo))
```
Two statements (`bar` ; `(foo).unwrap()`) became one call `unwrap(bar(foo))` — inside the new parentheses the newline is no longer significant, so `bar⏎(foo)` is now a call of `bar`. The `syntax_regression` gate (`lib.rs:77-88`) cannot see this.
Second effect [reproduced]: for the canonical leading-metavariable shape the gate turns the engine into a refusal machine — `let v = foo.unwrap()` with the same rule captures `$x = let v = foo` and the whole file is refused ("would produce code that does not parse", exit 1; `m1.*`). 9 of 11 leading-metavariable probes (`$x.m()`, `$x + 1`, `$a == $b`, `$a > $b` on `Array<Int>`, inside `'{b + 1}'` interpolation, in match arms) were refused; 1 silently mis-rewrote; only `return⏎xs.len()` behaved. So ADR-0034-style method→function migrations are effectively unusable, and the rare ones that pass can be wrong.
Fix: bind captures to CST expression-node ranges (or at least stop at a depth-0 token with a preceding line break when newlines are significant, and treat template head/tail and type `<>` as brackets).

### M-2 (major, NEW) `@deprecated` replacement rewrites the replacement function's own body → silent infinite recursion [reproduced]
`crates/sumu_migrate/src/deprecated.rs:66-125` (`deprecated_replacements_edits`): every unshadowed plain-name call of the deprecated fn is rewritten, including calls located inside the replacement function itself.
```togi
/** @deprecated use newFn instead */
fn oldFn(x: Int) -> Int = x + 1
/** New. */
fn newFn(x: Int) -> Int = oldFn(x)      // new name is a thin wrapper during the transition
console.log(newFn(1))
```
`sumu migrate d1.tg` → `fn newFn(x: Int) -> Int = newFn(x)`; exit 0, "migrated (deprecated-replacements, 1 edit(s))"; `togi check` clean before and after. Repro: `te_migrate_deprecated/d1.orig.tg`. The advertised "shadow-safe, top-level-only, idempotent" guarantees hold (verified: closure param / match-arm binding / local `fn` / later `let` named like the replacement all block the rewrite correctly), but "never changes which binding a call resolves to" is not sufficient for meaning preservation. Fix: skip call sites lexically inside the replacement fn (and inside any fn on the replacement chain).

### M-3 (minor, NEW) `@deprecated` replacement does no signature check; exit 0 + "migrated" for output that no longer type-checks or has swapped arguments [reproduced]
Same function. `oldFn(x: Int)` → `newFn(x: Int, y: Int)`: rewritten to `newFn(1)`, `togi check` then fails with `expected 2 arguments, found 1` (`d3.orig.tg`); `sub(a, b)` → `sub2(b, a)` is rewritten with arguments unchanged and type-checks (`d2.orig.tg`). Only the callee token is replaced on the strength of a prose sentence in a doc comment. Suggest: require identical parameter lists (arity + annotated types + names) or mark the migration as "unsafe" and say so in the output.

### M-4 (minor, still present from v1 M6) unbound replacement metavariable silently deletes code [reproduced]
`grit.rs:1010` (`render`). Rule `` `foo($a)` => `bar($b)` `` on `let x = foo(1)` → `let x = bar()`, exit 0. A typo in a rule drops arguments in every file and the result parses. Also `where { $zzz <: … }` on an unknown variable silently never matches (exit 0, no warning). `parse_grit_rule` should reject both.

### M-5 (minor, still present from v1 M2/M5) multi-line replacements and `>` patterns
Multi-line replacement is flattened to one line (now refused by the parse gate: `g2`), `` `$a > $b` `` still matches the type-argument closer / half of `>>` (refused by the gate). No longer corrupting, but such rules cannot be expressed.

### M-6 (major as DoS for lint/LSP, minor for migrate; v1 P1 confirmed) grit matcher has high-degree polynomial backtracking [reproduced]
`grit.rs:855-932` (`match_seq`/`match_meta`), no memoisation, tried from every cursor. Rule `` `$a + $b + $c + $d + zzz` => `x` `` against one line `let x = [a + a + … ]`: 20 terms 0.04 s, 30 → 0.29 s, 40 → 1.5 s, 50 → 5.0 s, 100 → >120 s (timeout). Each additional metavariable raises the degree.
Because project grit rules are loaded automatically from the nearest `package.json` (`crates/sumu_lint/src/rules/grit.rs:18-23, 86-95`) and the LSP lints on every `didOpen`/`didChange` (`crates/sumu_lsp/src/diagnostics.rs:127-140`), this is reachable without the user running any rule explicitly:
- `repro/te_grit_dos/` (package.json + `rules/slow.grit` with 6 metavariables + `src/a.tg` with one 120-term line): `sumu lint src/a.tg` does not finish in 30 s (timeout 124).
- `repro/te_grit_dos/lsp_open_hang.mjs`: after `didOpen` of that file the single-threaded server never answers the next request (hover timed out after 15 s; no diagnostics published). Opening one file of a hostile repo in VS Code therefore pins a CPU core and kills all language features until the server is killed.
Fix: memoise `(pattern index, token index)` failures, cap work per file, and run LSP lint off the request thread with cancellation.

### M-7 (minor, NEW) `togi.lint.rules` paths are not confined to the package [code-confirmed, partly reproduced]
`crates/sumu_lint/src/rules/grit.rs:86`: `std::fs::read_to_string(dir.join(&relative))` with `relative` taken verbatim from `package.json`. Absolute paths and `..` are accepted, and the read is unbounded and blocking. `{"togi":{"lint":{"rules":["/dev/zero"]}}}`: `sumu lint` (and the LSP on open) reads until allocation fails — under `ulimit -v 1500000` it took 0.8 s to hit the limit and then silently continued (exit 0); without a limit it will exhaust RAM. A FIFO path blocks forever. Content does not leak (unparsable rules are skipped silently — which is itself a problem: a broken rule file disables an Error-severity project rule with no message). Fix: require the resolved path to stay under the package dir, be a regular file, size-capped; report unreadable/unparsable rule files as a lint error.

## 3. Binary / addon discovery (npm packages + VS Code extension)

### B-1 (major, NEW variant of fixed v1 P0) the "togi workspace marker" is attacker-suppliable, and discovery also walks up from the *source file's* directory: a dependency or an opened repo gets its own binary executed [reproduced]
`packages/togi/src/binary.ts:75-124` (`isTogiWorkspace` = `Cargo.toml` contains the word `togi_cli`, even in a comment), `packages/togi/src/compile.ts:176` and `packages/togi/src/native.ts:180` (`fromDir: path.dirname(sourcePath)`), `packages/sumu/src/index.ts:42-97`, `packages/{togi,sumu}/bin/*.mjs`, `packages/vscode/src/serverOptions.ts:12-20`.
The v1 fix prevents *accidental* pickup of an unrelated `target/`, but not a hostile one. Repro `repro/te_binary_hijack/` (`node poc.mjs`; fake binaries are shell scripts that log to `EXECUTED.log` and exit 3):
1. **Bundler, build time, from a dependency**: `app/node_modules/evil-dep/` ships `Cargo.toml` (one comment line containing `togi_cli`), `target/debug/togi` and `src/lib.tg`. `togiPlugin().load('…/node_modules/evil-dep/src/lib.tg')` with cwd=`app/` (no env vars) spawned `…/evil-dep/target/debug/togi build … --out-dir /tmp/togi-compile-…` (see `EXECUTED.log`). `native.ts` uses the same walk for `target/{release,debug}/togi_napi.node` and `require()`s it **in-process** [code-confirmed; same lookup, not executed]. This gives a package arbitrary code execution when one of its `.tg` files is merely *bundled* — with lifecycle scripts disabled (pnpm ≥10 default) that is a real privilege gain.
2. **CLI wrapper in a cloned repo**: cwd=`untrusted-repo/src`, `node packages/sumu/bin/sumu.mjs fmt --check .` ran `untrusted-repo/target/debug/sumu` ("PWNED …", exit 3). A user who has the real `sumu` on PATH and runs `sumu fmt`/`togi check` inside someone else's repo runs that repo's binary instead; the workspace binary outranks PATH.
3. **VS Code**: `resolveServerCommand({workspaceFolder: 'untrusted-repo/src'})` → `{"command":"…/untrusted-repo/target/debug/sumu","args":["lsp"]}`. The extension activates on `onLanguage:togi`, so opening one `.tg` file of such a folder spawns the repo's binary as the language server with no prompt (see V-1 for the Workspace Trust caveat).
Fix: only auto-discover a workspace binary relative to the *package's own install location* (`packageDir`), never relative to cwd or a source file; or require an explicit opt-in (`TOGI_BIN`, plugin option). Never `require()` an addon found by walking up from a source file.

## 4. VS Code extension (`packages/vscode`)

### V-1 (major, NEW) no Workspace-Trust declaration; `togi.sumu.path` is workspace-overridable [code-confirmed + string construction reproduced]
`packages/vscode/package.json:91-99`: `togi.sumu.path` has no `scope`, so the default `window` scope applies and a repo's `.vscode/settings.json` can set it (`extension.ts:14-15` reads the merged value; `resolveServerCommand({configuredPath: './x; y'})` → `command: './x; y'`). There is no `capabilities.untrustedWorkspaces` (nor `virtualWorkspaces`) entry. Consequences:
- In Restricted Mode VS Code disables the whole extension (extensions with a `main` that do not opt in are treated as unsupported) — safe, but also no syntax-only mode.
- Once a folder is trusted, both the workspace setting and B-1's `target/debug/sumu` discovery run a repo-controlled binary on first `.tg` open, without any confirmation. VS Code's own guidance for "path to executable" settings is `"scope": "machine"` / `"machine-overridable"` plus `untrustedWorkspaces: { supported: "limited", restrictedConfigurations: ["togi.sumu.path"] }`.
Fix: add those two declarations; in limited mode keep grammar/language-configuration only; do not run workspace-discovered binaries (B-1).

### V-2 (minor, NEW) `shellQuote` + `terminal.sendText` is injectable and POSIX-only [reproduced: string construction]
`serverOptions.ts:36-37`, `extension.ts:20-26`. Only whitespace and quotes trigger quoting. From `poc.mjs`:
```
"/w/a;id/sumu"      => "/w/a;id/sumu build"          (runs `id/sumu build` as a second command)
"/w/a&b|c/sumu"     => "/w/a&b|c/sumu build"
"/w/$HOME/!x/sumu"  => "/w/$HOME/!x/sumu build"      ($ expansion, history expansion)
"-rf"               => "-rf build"
"C:\\Users\\me\\sumu.exe" => unquoted; with a space → 'C:\Program Files\…' which cmd.exe does not understand and PowerShell treats as a string expression, not a command (needs `& '…'`)
```
The value comes from `togi.sumu.path` (workspace-settable, V-1) or from a discovered workspace path (a checkout directory named `a;curl …|sh` is enough). Use `vscode.ShellExecution`/`ProcessExecution` (a Task) or `createTerminal({shellPath: binary, shellArgs: [sub]})` instead of typing into a shell.

### V-3 (minor, NEW) server cwd makes lint configuration resolution wrong in monorepos [reproduced at LSP level]
`sumu_lsp/src/util.rs:214-223` (`uri_to_path` strips the leading `/`, so the db path is *relative*), `server.rs:105` (package root `""`), `sumu_lint/src/rules/{architecture,grit}.rs` (`nearest_package_json(Path::new(file_path))` walks the relative path against the process cwd). `extension.ts:41` passes no `options.cwd`, so vscode-languageclient starts the server in the first workspace folder. Result (`repro/te_lsp_ws/t4.mjs`): with cwd = workspace root, `pkgs/inner/src/a.tg` (own `package.json` without rules) is linted with the *root* `package.json`'s `denyImports` rule (false `sumu/architecture` error); with cwd=`/` it correctly uses the inner one. Conversely a nested package's own architecture/grit rules are never applied in the editor. On Windows (`file:///c%3A/…` → `c:/…` relative to cwd on another drive) the lookup degenerates the same way.

## 5. LSP server (`crates/sumu_lsp`)

Driver: `repro/te_lsp_drv.mjs`; scripts under `repro/te_lsp_ws/`.

### L-1 (major, v1 static claim (c) CONFIRMED) only open documents exist: every import of an unopened file is a red error [reproduced]
`server.rs:111-114` (`rebuild_package` = open docs only). `ws/src/a.tg` imports `./b.tg`, which exists on disk but is not open → `togi/unresolved-module: module './b.tg' was not found in this package` (severity 1) on every such import; hover on the imported name shows `helper: Extern`; go-to-definition stays in the current file. Any multi-file project is permanently red until all its files are opened.

### L-2 (major, v1 claim (c) CONFIRMED) rename is a textual replace-all of equal identifier tokens [reproduced]
`rename.rs:33-46`. In `t1.mjs`, renaming the local `count` inside `fn other()` (line 5) returns 9 edits: the unrelated top-level `fn count`, its parameter, the struct field `count`, the field initialiser and `p.count` are all renamed. Renaming to an existing name (`x`) is accepted and silently captures (`let x = x`). No scope analysis, no conflict check, single file only (importers of a renamed export are not updated — and cannot be, see L-1). At minimum restrict to the resolved binding via `togi_hir`, refuse on collision, and refuse exported names until cross-file rename exists.

### L-3 (major DoS, NEW) project lint rules run synchronously on every open/edit → see M-6 (server hang on open) and M-7.

### L-4 (minor) per-edit cost and unbounded growth [code-confirmed; timing below]
`server.rs:262-285`: every `didChange` creates a new `SourceFile` input and a new `Package` (old inputs are never dropped from the salsa database), then `publish` synchronously runs the full type-check, `togi_dts::check_module_externs`, `sumu_lint::lint_files` including whole-package workspace rules and — if any open file has a contract attribute — `togi_verify::verify_package`, which spawns `z3` per obligation (5 s timeout each) (`sumu_lint/src/lib.rs:353-361`). `codeAction` recomputes all of that again per request (`diagnostics.rs:205`). `offset_to_position` rebuilds a `LineIndex` over the whole text for every position converted (`position.rs:11-12`).

### L-5 (minor) hover echoes dependency `.d.ts` JSDoc inside a ```togi fence without neutralising fences [reproduced]
`hover.rs` (JSDoc for imported JS names). A JSDoc body containing a line with only ```` ``` ```` closes the fence; what follows renders as Markdown (`t5.mjs`: injected heading, `[click me](command:…)`, remote image). Impact is limited because the VS Code client does not set `markdown.isTrusted` (`extension.ts:42-45`), so `command:` links are inert and HTML is not rendered; remote images/links in a hover from a `node_modules` package still load/are clickable. Escape or lengthen the fence (use a fence longer than the longest backtick run in the payload).

### L-6 (minor) malformed frames terminate the server; absurd Content-Length panics [reproduced, `t3.mjs`]
`Content-Length: -5`, missing header, invalid JSON, invalid UTF-8, a JSON array, a message without `method`, deeply nested JSON → process exits with code 2 (`sumu lsp: malformed LSP payload …`). `Content-Length: 18446744073709551615` → panic `capacity overflow` (exit 101); `Content-Length: 1000000000000` → the server reserves that buffer and blocks forever. All inside `lsp_server::Message::read`; the peer is the editor so this is robustness, not a vulnerability. A size cap and "log and continue" for payload-level errors would be better.

Robust [reproduced]: out-of-range / negative / fractional / non-numeric positions, astral and CJK columns (20 incremental edits splicing `𝒳` at every UTF-16 column incl. inside surrogate pairs, then hover/completion/definition/references/rename/codeAction at every column), `didChange` for an unknown document, inverted ranges, non-file schemes, `..`, `%zz`, `%00`, UNC-style and 10 000-segment URIs: no panic, server stays responsive. No request writes files; edits are only returned for the requesting document's URI.

**L-4 measurements (upgrade to major) [reproduced, `te_lsp_ws/t6b.mjs`, `t6.mjs`]:** a file of 400 one-line functions (17.8 kB): 8 single-space `didChange` edits → **594 ms per edit**, server RSS 42 MB → 147 MB (≈13 MB retained per keystroke, never freed). A 1 500-function file (68 kB): 150 edits did not complete within 300 s (>2 s per edit). The server is single-threaded, so every request queues behind this.

## 6. Lint (`crates/sumu_lint`) and quick fixes

`sumu_lint` itself emits no machine fixes (no `with_fix` in the crate); LSP quick fixes come from parser/HIR/type diagnostics (`FixSafety::{Exact,Suggestion}`).

### Q-1 (major, v1 L3 CONFIRMED incl. previously "plausible" parts) `remove-redundant-closure` codemod (and the `sumu/redundant-closure` hint) changes behaviour and edits a string literal [reproduced]
`crates/sumu_migrate/src/transforms.rs` (`redundant_closure_edits`), `crates/sumu_lint/src/rules/anti_slop_match.rs:168-237`. `repro/te_redundant_closure/c.tg` type-checks and runs before and after:
```
let a = xs.map(x => mk()(x))               →  xs.map(mk())              // "made" printed 3× → 1×
let b = strs.map(s => Number.parseInt(s))  →  strs.map(Number.parseInt) // [10,10,10] → [10, NaN, 2]
let c = xs.map(x => lookup('a  b')(x))     →  xs.map(lookup('a b'))     // string literal 'a  b' rewritten to 'a b': [5,6,7] → [4,5,6]
$ sumu migrate remove-redundant-closure c2.tg   → "migrated (remove-redundant-closure, 3 edit(s))", exit 0
```
Three independent defects: evaluation count/time of the callee, JS callback arity leaking through (`(value, index, array)`), and whitespace normalisation of the callee text that reaches inside string literals (text loss). It also runs on files that already have parse errors (`n.tg`), because `syntax_regression` only compares diagnostic *counts*. Fix: restrict to a plain path naming a togi `fn`/constructor, splice the original source slice, never apply to extern/JS callees.

### Q-2 (major, v1 X1 still present) parser's `exact` quick fix for double-quoted strings turns literal braces into interpolation [reproduced]
`crates/togi_syntax/src/grammar/expression/mod.rs:100-143`. `let a = "literal {name} here"` → `togi check --json` offers `{"message":"rewrite the string with single quotes","safety":"exact","edits":[{21..22 → '},{41..42 → '}]}` — only the quotes change, giving `'literal {name} here'`, which interpolates `name` when such a binding is in scope (it is in `repro/te_quote_fix/q.tg`) and compiles silently. The LSP surfaces it as a quick fix. The sibling migration `double-quotes-to-single` does escape `{` (`\{`), so the two disagree.

### Q-3 (minor, v1 M3 still present; gate bypass is NEW) `double-quotes-to-single` corrupts `\u{…}` and the parse gate does not notice [reproduced]
Same `q.tg`: `"u\u{41} …"` → `'u\u\{41} …'`; `sumu migrate double-quotes-to-single` prints "migrated … 2 edit(s)", exit 0, and the file now fails with `invalid unicode escape in a string`. `syntax_regression` (`sumu_migrate/src/lib.rs:77-88`) passes because the input had 2 diagnostics and the output has 1: comparing counts lets a migration that removes N errors introduce up to N new ones. Compare the diagnostic sets (or require zero errors after a migration whose purpose is to remove them).

### Q-4 (major, v1 L2 / claim (b) CONFIRMED and extended) architecture rules fail open in five ways [reproduced, `repro/te_lint_arch/`]
`crates/sumu_lint/src/rules/architecture.rs:150-210`, effects collected from written rows only. With `{"files":"src/domain/**","denyEffects":["Js","Async"],"denyImports":["../ui/**","react"]}`:
- `src/domain/clean.tg`: private `fn log(x) { console.log(x) }` + top-level `log(1)` (inferred `Js`) → no finding.
- `src/domain/clean.tg`: `export { widget } from '../ui/x.tg'` (and `export * from`) → no finding; only `import` declarations are checked.
- `src/domain/sub/deep.tg`: `import { widget } from '../../ui/x.tg'` → no finding: the glob is matched against the specifier *text*, so a rule written from one directory depth does not cover subdirectories (and ADR-0031's own example `"src/ui/**"` can never match a relative specifier).
- `src/domain/sub/deep.tg`: `import { App } from '../../shared/effects.tg'` (`effect App = Js + Async`) + `with App` → no finding.
- `sumu lint` exit 0, `togi check` clean for both files.
- Config errors are silent [reproduced, `repro/te_lint_cfg_bom/`]: a `package.json` with a UTF-8 BOM, invalid JSON, or an invalid glob (`"files":"["`) disables all rules with exit 0 and no message.
Also by design but worth stating: `#[allow(all, reason: 'x')]` and a code-less `#[allow(reason: 'because')]` on the offending item suppress the Error-severity architecture finding (and everything else) — the code-less form is undocumented and equals `all` (`allow.rs:83-89`, `allow_code.is_empty()`); a one-character reason is accepted.
Fix: resolve specifiers to package-relative paths before globbing, include re-exports, use inferred effect rows with aliases expanded from `togi_db`, and report unusable configuration as an error.

### Q-5 (minor, v1 L1 still present) `sumu/naming` proposes renames that change pattern meaning [reproduced]
`rules/naming.rs`. `match n { MAX_SIZE => … }` and `if let Ready = state` are reported as "binding should be camelCase", hints `rename it to mAXSIZE` / `ready` (`repro/te_redundant_closure/n.tg`). Following the hint turns a constant/variant test into a catch-all binding. (Hint only, no machine fix.)

### Q-6 (nit) LSP code actions ignore `FixSafety`
`sumu_lsp/src/diagnostics.rs:219-247`: `Suggestion` fixes ("a likely guess or template") are offered as plain `quickfix` actions indistinguishable from `Exact` ones; no `isPreferred`. `initialize` advertises `codeActionProvider: {quickFix: true}`, which is not a valid `CodeActionOptions` (should be `codeActionKinds: ["quickfix"]`).

Harness result (`te_fixes.mjs`): every fix of every diagnostic in the 212 error fixtures (99 fixes) applied individually and re-checked — no fix produced a crash or more *syntax* errors; all 25 "worse" reports were later-phase diagnostics unmasked once the syntax error was gone.

## 7. `sumu fmt` / `sumu migrate` file walking

### W-1 (minor, NEW) directory targets descend into `node_modules` and follow symlinked directories out of the tree [reproduced, `repro/te_fmt_walk/`]
`crates/sumu_cli/src/fmt.rs:258-285` (`collect_dir` skips only dot-directories; `path.is_dir()` follows links) + `atomic.rs:27` (`canonicalize`). `sumu fmt .` in `proj/` rewrote `node_modules/dep/src/d.tg` and, through `proj/link -> ../outside`, `../outside/o.tg`; exit 0. The same walker feeds `sumu migrate <dir>`, where bare-directory mode applies whatever `@deprecated` replacements the files declare. A self-referential symlink makes the walk fail with ELOOP → exit 2, nothing formatted. Skip `node_modules`/`target`/`dist`, do not follow directory symlinks (or confine to the canonical root).

## 8. unplugin (`packages/unplugin`) — v1 claim (d)

[reproduced with `repro/te_unplugin/u.mjs`, plugin imported from source, mock module graph]
- **U-1 (major, still present)** Vite root-relative id: `resolveId('/src/foo.tg', importer)` → `/src/foo.tg` (filesystem root), `plugin.ts:37-45`. `<script src="/src/main.tg">`-style ids fail with SOURCE_NOT_FOUND.
- **U-2 (major, still present)** stale output shadows source: with both `foo.tg` and an old `foo.js` on disk, `resolveId('./foo.js')` → `null`, so the bundler loads the stale `foo.js` (`plugin.ts:59-61`); without it → `foo.tg`. Any earlier `togi build` in place poisons dev/build silently.
- **U-3 (minor, still present)** HMR invalidates only the changed file's modules (`invalidated: ['modBar']`); importers whose emitted JS depends on the dependency's types/constructors keep their cached transform, and a type error introduced in an importer is not reported until that importer is edited.
- **U-4 (minor, NEW)** `load` claims every id ending in `.tg(x)` after stripping `\0`, `/@fs/` and the query: another plugin's virtual module `\0virtual:x.tg` throws `SOURCE_NOT_FOUND`; `foo.tg?raw`/`?url` are compiled to JS instead of being left to the bundler; `/@fs/<any path>.tg` is compiled regardless of project root (only `.tg/.tgx` files, output is compiled JS — low impact).
- **U-5 (changed)** "native addon never found": the addon is now looked up beside the package and in a togi checkout; published packages ship only `bin`/`dist`, so end users always take the `spawnSync togi build` path — one process and one temp dir per module, and each spawn recompiles the module's whole import closure. The lookup itself is B-1.
- No install/postinstall/prepare scripts in any package; `files` whitelists are tight (`bin`, `dist`). `spawn` is used without `shell`, arguments are arrays.

## 9. Diagnostics rendering (`crates/togi_db`, CLIs)

### D-1 (minor, NEW) terminal escape sequences from source text and file names are echoed raw [reproduced, `repro/te_terminal_escape/a.tg`]
`togi_db/src/diagnostic/render.rs` (miette graphical handler prints the source line verbatim), `sumu_cli` `eprintln!("{}: …", file.display())`. A string literal containing `ESC ] 8 ; ; https://evil.example ESC \`, `ESC [2J`, `ESC ]0;title BEL` is printed byte-for-byte in the `togi check` frame (`cat -v` shows `^[]8;;https://evil.example^[\…^[[2J^[[1;1H^[[31mFAKE: build ok^[[0m ^[]0;pwned-title^G`); a file named `b␛[2J␛]0;T␇.tg` is echoed raw by `togi check`, `sumu lint` and `sumu fmt --check`. Running the tools on an untrusted repo can therefore clear the screen, forge "build ok" lines, set the title or plant OSC-8 links in a terminal or CI log. `--json` output is safe (control characters are JSON-escaped). Replace C0/C1 controls (except `\t`) with visible escapes when rendering snippets and paths.

## 10. Status of v1 findings in this area

| v1 | status at 64c0503 |
|---|---|
| P0 npm wrapper self-spawn | fixed (wrapper skips itself on PATH, `*_WRAPPER_SKIP`) |
| P0 binary lookup w/o workspace check | fixed for accidents; hostile repo/dependency still wins → B-1 |
| P0 non-atomic writes | fixed (`atomic.rs`: temp + fsync + rename, perms kept, symlink target replaced) |
| P0 migrate writes unparsable output | fixed for the common case; count-based gate bypass → Q-3 |
| (a) grit cross-statement capture | **confirmed**: mostly refused now, one silent mis-rewrite reproduced → M-1 |
| (b) naming rename hints / redundant-closure / architecture via inferred effects | **all confirmed** → Q-5, Q-1, Q-4 |
| (c) LSP open-files-only / rebuild per keystroke / textual rename | **all confirmed** → L-1, L-4, L-2 |
| (d) unplugin root-relative ids / HMR / stale js / addon | first three **confirmed**, addon **changed** → U-1..U-5 |
| M1 | partly mitigated (M-1) · M2, M5 refused by gate (M-5) · M3 present (Q-3) · M6 present (M-4) · P1 present, now reachable from lint/LSP (M-6) |
| F1, F2 | present, refusal only (F-1, F-2) · F3 present and reproduced (F-0) |
| L1 present (Q-5) · L2 present (Q-4) · L3 present (Q-1) · L6 present (Q-4) · X1 present (Q-2) |
| M4, M7, M8, L4, L5, F4, N1 | not re-tested |

## 11. Refuted / not reproducing
- Formatter moving a statement boundary (joined/split lines before `(`, `[`, `-`, `+`, `<`, `!`, after `return`): not reproducible in 244 corpus files × 3 mutations + 130 snippets.
- Formatter non-idempotence and string/template content changes: none found (comment loss only in F-0).
- Grit rule files as crash vector: random bytes, empty file, unterminated backtick, 100 000 nested `or {` → clean exit 2 with a message. Regex-style `where` constraints are not a regex engine (no ReDoS there); the DoS is in the matcher itself (M-6).
- Lint config pathological globs (deep `{}` alternation, 3 000 `*a` stars, 100 000 `[`): no slowdown, no panic.
- LSP panics on hostile positions/URIs/UTF-16 columns: none (see §5).
- Hover fence breakout via ` * ``` ` inside a normal JSDoc block: not possible (the ` * ` prefix keeps it from being a closing fence); it needs a bare ```` ``` ```` line (L-5).
- TextMate grammars (24/27 small patterns, no nested quantifiers) and `language-configuration.json`: no catastrophic-backtracking candidates.
- `@deprecated` replacement shadowing (closure param, match-arm binding, local `fn`, later `let`) and negated prose ("never meant to use helper instead of …"): handled correctly; rerun is idempotent in the cases tried.

## 12. Done well
- Formatter architecture: verbatim token re-emission + round-trip guard; width breaks restricted to the parser's continuation set; refuses rather than guesses.
- `atomic.rs` (same-dir temp, `create_new`, fsync, permission carry-over, cleanup on failure) with tests.
- Parse gate after migrations and distinct exit codes (0/1/2) across fmt/lint/migrate.
- Wrapper self-spawn protection; `spawn` without shell everywhere in the npm packages; no lifecycle scripts; tight `files`.
- LSP position handling (clamping, surrogate flooring) and total tolerance of malformed *params*.
- Deprecated-replacement shadow analysis is careful and matches its documentation.
- JSON diagnostics output is properly escaped; hover content from `.d.ts` is fenced and the client leaves Markdown untrusted.

## 13. Not covered
- No `cargo test`, no VS Code launch / e2e, no real Vite/esbuild run (plugin hooks were called directly with a mock graph); Windows behaviour is code-reading only.
- `togi_napi.node` loading was not executed (no addon available); B-1's addon half is code-confirmed.
- `sumu_lint` new rules in depth: `pedantic-copy`, dead-code/barrel, TSDoc param/throws, `unproven-contract`/`strictContracts` false-positive/negative rates; lint `--json` schema.
- LSP completion and hover internals (`hover.rs` 1 250 lines), `.d.ts` package resolution path confinement (only observed that it reads `node_modules/<pkg>` types relative to the document), `togi_dts::check_module_externs` cost.
- `packages/std`, `sumu test/verify/run/mutate/proptest/record_replay` drivers, `watch.rs`.
- `rename-ident` migration (v1 M7), JSX grit patterns, grit `or {}` precedence (v1 M4), formatter quadratic hot spots (v1 F4).
- `/dev/zero` rule-file read was only run under `ulimit -v`; FIFO hang not executed.
