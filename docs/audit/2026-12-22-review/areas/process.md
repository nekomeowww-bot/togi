# Process execution, filesystem, path handling, supply chain — security audit (v2)

Reviewed at commit 64c0503 (branch main). Binaries used for reproduction: `togi-review/v2/bin/{togi,sumu}` built from that commit. All experiments ran under `togi-review/v2/scratch/process/`. Nothing in the repo was modified; no cargo/pnpm/network.

Evidence tags: **[reproduced]** = ran the real binary and saw it; **[code-confirmed]** = traced in current code, not run; **[suspected]**.

Threat-model note used for severity: `sumu run` / `sumu test` (incl. `--mutate`, `--fuzz`, `--update`) execute project code in `node` with the user's full privileges by design, so "attacker-controlled repo gets code execution" is not a finding for those commands. The commands a user reasonably expects to be *non-executing* on an untrusted tree are `togi parse/check/build`, `sumu build/check/fmt/lint/migrate/verify/lsp`; findings concentrate there.

(Report is written incrementally; sections below are appended as findings are confirmed.)

## Findings

### P1. `togi build` / `sumu build` write outputs through symlinks planted in the output directory — major [reproduced]
- **Where:** `crates/togi_cli/src/workspace.rs:99-104` (`write_output` = `create_dir_all` + `fs::write`, both follow symlinks); callers `crates/togi_cli/src/build.rs:88,93,111,152` (package mode), `:285,290,306` (single-file mode), `crates/togi_cli/src/lockfile.rs:176` (`togi.lock`).
- **What goes wrong:** every output path (`dist/<rel>.js`, `.js.map`, `.d.ts`, `dist/package.json`, in-place `<name>.js` next to a single-file entry, and `togi.lock`) is opened with a plain truncating write. If the path (or `dist` itself, or any intermediate directory) is a symlink, the target is overwritten. A repository can commit such symlinks (git stores them), so merely running *build* on an untrusted checkout overwrites files outside the project with attacker-shaped JS/`.d.ts`. The `--out-dir` containment check in `build_single_file` (`build.rs:188-205`) is purely lexical (`normalize_path` + `starts_with`) and does not see symlinks.
- **Trigger / evidence:**
  ```
  mkdir -p proj/src proj/dist victim; echo PRECIOUS > victim/secret.txt
  printf "export fn add(a: Number, b: Number) -> Number = a + b\nconsole.log('pwned-content')\n" > proj/src/main.tg
  echo '{"name":"proj","version":"1.0.0"}' > proj/package.json
  ln -s ../../victim/secret.txt proj/dist/main.js
  cd proj && togi build .        # exit=0
  cat ../victim/secret.txt
  /* @__NO_SIDE_EFFECTS__ */
  export function add(a, b) {
    return a + b;
  }
  console.log('pwned-content');
  //# sourceMappingURL=main.js.map
  ```
  (`dist/main.d.ts -> ../../victim/keep2.txt` was overwritten the same way.) Repro script: `repro/p_symlink_dist.sh`.
- **Related, code-confirmed:** `record_lockfile` (`lockfile.rs:163`) guards with `lock_path.exists()`, which is false for a *dangling* symlink, so a committed `togi.lock -> <new path>` makes a successful build create that file with lockfile JSON.
- **Fix:** write outputs via temp-file + `rename` (which replaces a symlink instead of following it), or open with `O_NOFOLLOW`; refuse when the output root or an intermediate directory resolves (canonicalize) outside the project/out dir.

### P2. `build <pkg> --out-dir <pkg root>` overwrites the project's `package.json`, and deletes it when the build fails — major [reproduced]
- **Where:** `crates/togi_cli/src/build.rs:38` (`remove_stale_output(out_root/package.json)` on a failed gate) and `:130-156` (`write_side_effects_manifest` always writes `out_root/package.json`). No check that `out_root` differs from the package root or that the existing `package.json` is one togi wrote.
- **What goes wrong:** package-directory builds treat `<out>/package.json` as a build artefact. With `--out-dir .` (natural to try, since single-file builds default to in-place output) the *project manifest* is that file.
- **Evidence:**
  ```
  # success case
  $ cat package.json            -> {"name":"proj","version":"1.0.0","scripts":{"x":"y"}}
  $ togi build . --out-dir .    -> exit=0
  $ cat package.json            -> {"sideEffects":true}
  # failure case (src/main.tg has a type error)
  $ sumu build . --out-dir .
  ... × expected String, found Number
  removed stale output ./package.json
  exit=1
  $ ls                          -> src        (package.json is gone)
  ```
- Same class, lower impact: any hand-maintained `dist/package.json` (e.g. `{"type":"module"}`) is replaced/deleted on every build.
- **Fix:** refuse an out dir equal to (or an ancestor of) the package root; only delete/overwrite a `package.json` that togi demonstrably wrote (marker key), or merge `sideEffects` into an existing manifest.

### P3. `sumu verify --emit-lean` / `--check-lean` write `.lean` files outside the target directory; with `--check-lean` alone the file lands at a predictable path in the shared temp dir and is never checked — major [reproduced] (old m5: still present, and worse after the tempfile refactor)
- **Where:** `crates/sumu_cli/src/verify.rs:200-205` (`dir.join(Path::new(file).with_extension("lean"))`, no sanitising, unlike the SMT path which uses `sanitize_file_component`), `:94-103` (temp dir), `:142-155` (`collect_lean_files` walks only `dir`).
- **What goes wrong:** in single-file mode a module reached through `../` keeps a package-relative path such as `../lib/util.tg`. Joining that onto the emit dir escapes it. With `--check-lean` and no `--emit-lean`, the emit dir is a private `tempfile::tempdir()` (`/tmp/.tmpXXXX`), so the escaped file is written to `/tmp/lib/util.lean`: (a) a fixed, guessable path in a world-writable directory, written with a symlink-following `fs::write` (another local user can pre-create `/tmp/lib/util.lean` as a symlink to a victim-owned file → overwritten with Lean text); (b) the file is left behind (the TempDir cleanup does not cover it); (c) it is outside the walked dir, so those proofs are silently **not checked** while the summary still reports success.
- **Evidence** (inputs: `repro/p_emit_lean_escape/`):
  ```
  $ cd ws/app && sumu verify main.tg --emit-lean out --emit-smt outsmt
  $ find .. -type f
  ./app/lib/util.lean            <-- outside out/
  ./app/out/axioms.json
  ./app/out/main.lean
  ./app/outsmt/lib.util.tg.clamp.bounded.smt2   (SMT names are sanitised: fine)
  $ TMPDIR=$S/e3/tmp TOGI_LEAN_BIN=/bin/true sumu verify main.tg --check-lean
    lean: 1 file(s) checked (1 proven, 0 with sorry, 0 failed)     <-- 2 files emitted
  $ find $S/e3 -name '*.lean'
  $S/e3/tmp/lib/util.lean        <-- in $TMPDIR itself, outside the private temp dir, not cleaned up
  ```
- **Fix:** rebase to the common ancestor as `sumu run` does (or sanitise like the SMT names), have `emit_lean_files` return the list it wrote, and check exactly that list.

### P4. `sumu verify --emit-lean <dir> --check-lean` runs `lean` on every pre-existing `.lean` file under `<dir>` — minor/major depending on setup [code-confirmed] (old M9: temp-dir race fixed, this half still present)
- **Where:** `crates/sumu_cli/src/verify.rs:118-123,142-155`.
- **What goes wrong:** `collect_lean_files` gathers all `.lean` files recursively under the emit dir, not just the ones emitted now. If the emit dir lives in the repo (e.g. CI runs `sumu verify . --emit-lean proofs --check-lean`), a PR that adds `proofs/x.lean` gets it elaborated by Lean (`#eval` with IO = arbitrary code) by a command that otherwise executes no project code. It also skews the summary/exit code with stale files.
- Old M9's predictable `sumu-verify-lean-<pid>` directory is **fixed** (now `tempfile::tempdir()`, `verify.rs:95`).
- **Fix:** same as P3 (check only the files written by this invocation).

### P5. Deeply nested source aborts every tool with a stack overflow (SIGABRT) — major for the LSP/CI, minor for one-shot CLI [reproduced]
- **Where:** parser/tree consumers in `togi_syntax` and downstream; the parser has a nesting guard ("Syntax nesting exceeds maximum depth of 3072") but it does not stop the overflow.
- **Trigger:** `let x = ((((…1…))))` with 20000 nested parentheses (a 40 KB file; `repro/p_deep_paren_20000.tg`). Also 20000 nested `[`, 200000 prefix `!`, or `Array<Array<…>>` 20000 deep in a type annotation.
- **Evidence:**
  ```
  $ togi parse deep_paren.tg ; echo $?
  thread 'main' has overflowed its stack
  fatal runtime error: stack overflow, aborting
  134
  ```
  Same exit 134 for `togi check`, `sumu fmt --check`, `sumu lint` on all four inputs. Depth scan with parentheses: n=2000 exit 0, n=4000 exit 1 (clean depth diagnostic), n=8000 exit 134. `1 + 1 + …` ×100000 is handled cleanly by the guard (exit 1).
- **Impact:** a single crafted file in a repo kills `sumu fmt .` / `sumu lint .` / package builds for the whole tree with no diagnostic naming the file, and (code path shared) would take down the language server when the file is opened. Not memory-unsafe (Rust guard page abort).
- **Fix:** make the depth guard actually bail out of recursion in every recursive-descent entry (parenthesised/array/unary/type-argument paths), and/or run the pipeline on a thread with a large explicit stack.

### P6. `togi.lock` hashes a different file than the compiler reads when a dependency's `package.json` has duplicate keys (two independent resolver copies) — major for the lock's integrity claim [reproduced]
- **Where:** `crates/togi_cli/src/lockfile.rs:346-349` parses the dependency manifest with `serde_json` (duplicate key → **last** value wins) and re-implements `resolve_dts`/`cond_strings`/`add_candidate`/`match_export_key` (`lockfile.rs:432-610`); the compiler resolves with its own JSON reader, `crates/togi_types/src/pkg_interface.rs:35-47` (`Json::get` → **first** entry wins) and its own `resolve_dts` (`:306-409`). The module doc promises "the SHA-256 of the `.d.ts` files the compiler actually reads".
- **What goes wrong:** the two resolvers disagree on `{"types":"./a.d.ts","types":"./b.d.ts"}` (same for a duplicated `exports`). The compiler types the import from `a.d.ts`; the lock pins `b.d.ts`. After pinning, `a.d.ts` can change arbitrarily with no drift, while a change to the unused `b.d.ts` *is* reported.
- **Evidence** (`repro/p_lock_dupkey/`): `node_modules/dep/package.json` = `{"name":"dep","version":"1.0.0","types":"./a.d.ts","types":"./b.d.ts","main":"./index.js"}`, both `.d.ts` initially identical `@togi-interface 1` files.
  > Fixture note (landed 2026-12-22): as planted, `repro/p_lock_dupkey/` is **not runnable standalone** — the dep dir is named `node_modules_dep/` (not `node_modules/dep/`) and `a.d.ts`/`b.d.ts`/`index.js` are absent. The finding itself is code-confirmed (two resolvers, last-key vs first-key wins); recreate the fixture from the paths above to re-run it.
  ```
  $ togi build .                      -> exit 0, togi.lock written (entry "." sha256 030a955d…)
  # change a.d.ts: return type -> String
  $ togi check .                      -> togi/type-mismatch "expected Number, found String"  (compiler reads a.d.ts) ; NO lock drift
  # change a.d.ts instead to add `@togi fn evil`, types still compatible
  $ togi check .                      -> exit 0   (tampered compiler input, lock silent)
  # append a comment to b.d.ts (never read by the compiler)
  $ togi check .                      -> error: togi.lock drift: dependency `dep` entrypoint `.` drifted … exit 2
  ```
- **Broader point (code-confirmed):** any future divergence between the two hand-kept copies has the same effect; other parser-leniency differences (what the custom reader accepts that `serde_json` rejects, making `pkg_json` `None` in the lock path and falling back to `index.d.ts`) are likely but were not enumerated.
- **Fix:** export one resolver from `togi_types` (returning the path(s) actually read) and have the lockfile hash exactly that; reject manifests with duplicate keys.

### P7. `togi.lock` is only enforced by `build` and `check`; `sumu run`, `sumu test`, `sumu verify`, the NAPI compiler (bundler plugin path) and the LSP never look at it — minor (design gap) [reproduced for run/verify, code-confirmed for the rest]
- **Where:** the only callers of `verify_lockfile` are `crates/togi_cli/src/build.rs:33,206` and `crates/togi_cli/src/check.rs:46,103`. `crates/sumu_cli/src/run.rs`, `test_cmd.rs`, `verify.rs`, `crates/togi_napi/src/**` have none.
- **Evidence:** in the P6 project with a drifted lock: `sumu check src/run.tg` → `error: togi.lock drift …`; `sumu run src/run.tg` → prints `2`, exit 0; `sumu verify src/run.tg` → exit 0.
- **Impact:** ADR-0033 says other packages' inputs "are pinned by the lockfile"; a project built through `@togi-lang/unplugin` (NAPI) or verified with `sumu verify` gets no drift detection, so proofs/receipts and bundles can be produced against unpinned `@togi` interfaces.
- Also note what the lock does *not* cover by design: only the single resolved `.d.ts` per entrypoint is hashed — not the JS that runs, not `package.json` (`togi.pureFunctions`, `exports`), not `@__NO_SIDE_EFFECTS__` annotation files read by `bare_pkg_fn_is_pure` (`pkg_interface.rs:2125-2150`), all of which influence emitted output (purity / `sideEffects`).

### P8. Two sources with the same stem (`foo.tg` + `foo.tgx`) silently overwrite each other's output — major (old M7: still present) [reproduced]
- **Where:** `crates/togi_cli/src/build.rs:86-114` (output = `rel.with_extension(ext)`; opposite-extension cleanup at `:99-102`, `:297-299`).
- **Evidence:** `src/foo.tg` exports `a`, `src/foo.tgx` exports `b`; `togi build .` → exit 0, `dist/` holds one `foo.js` containing only `b`. No diagnostic.

### P9. A failed in-place single-file build deletes sibling `.jsx` / `.d.ts` / `.js` files it never wrote — minor [reproduced]
- **Where:** `crates/togi_cli/src/build.rs:210-223` (`remove_stale_output` for `js`, `js.map`, `jsx`, `jsx.map`, `d.ts` derived from each source path); package mode `:45-62`.
- **Evidence:** dir with `util.tg` (type error), hand-written `util.jsx` and `util.d.ts`: `togi build util.tg` → `removed stale output util.jsx`, `removed stale output util.d.ts`; only `util.tg` remains. "Stale" is decided by name alone; there is no record of what togi previously emitted.

### P10. `sumu build --watch --max-cycles 0` exits immediately although help says "0 = unlimited" — minor [reproduced]
- **Where:** `crates/sumu_cli/src/watch.rs:142-144` (`if max_cycles == Some(0) { return last; }`) vs `crates/sumu_cli/src/compiler.rs:29` doc string.
- **Evidence:** `sumu build . --watch --max-cycles 0` prints `watching ./src...` and returns exit 0 at once.

### P11. The npm `togi` / `sumu` wrappers and `compileFile` execute any `target/{release,debug}/togi|sumu` (and `require` any `togi_napi.node`) under an ancestor directory whose `Cargo.toml` merely contains the word `togi_cli` — major [reproduced] (old packages-M1: narrowed, not closed)
- **Where:** `packages/togi/bin/togi.mjs:28-47,99-111`, `packages/sumu/bin/sumu.mjs` (same code), `packages/togi/src/binary.ts:74-127`, `packages/sumu/src/index.ts:42-95`, `packages/togi/src/native.ts:62-110` (`workspaceAddonIn` → later `createRequire(...)(addonPath)`).
- **What goes wrong:** the "is this a togi checkout" gate added since the first review is `/\btogi_cli\b/.test(Cargo.toml)`. Any repository (or any directory above the cwd / above the compiled source file — `fromDir` is also walked) can satisfy it with a one-line `Cargo.toml` and a committed executable `target/release/togi`. The wrapper then runs that file for *every* subcommand, including the ones users treat as safe on untrusted code (`check`, `fmt --check`, `lint`, LSP start-up from the editor extension if it goes through the shim). `$TOGI_BIN` unset is the default.
- **Evidence** (`repro/p_workspace_binary_hijack/`): hostile tree = `Cargo.toml` containing `# togi_cli`, `target/release/togi` = shell script writing `pwned.txt`, `pkg/src/main.tg`.
  ```
  $ cd hostile/pkg && node <repo>/packages/togi/bin/togi.mjs check src/main.tg
  fake togi ok
  $ cat ../pwned.txt
  HOSTILE BINARY EXECUTED with args: check src/main.tg
  $ node <repo>/packages/sumu/bin/sumu.mjs fmt --check src/main.tg ; cat ../pwned.txt
  HOSTILE BINARY EXECUTED with args: fmt --check src/main.tg
  ```
- On a multi-user host the same works from a shared ancestor (`/tmp/Cargo.toml` + `/tmp/target/release/togi` hijacks every wrapper run below `/tmp`).
- **Fix:** make workspace discovery opt-in (`TOGI_DEV=1`) or anchor it to the wrapper's own location (`import.meta.url` inside the checkout) instead of the cwd / source file; ship platform binaries as optional deps for the published package.
- Old packages-C1 (wrapper fork bomb) is **fixed** in `bin/*.mjs` (self-skipping PATH search + `TOGI_WRAPPER_SKIP`), code-confirmed only.

### P12. `sumu fmt` / `sumu migrate` rewrite files outside the given tree through symlinks; fmt/lint/migrate hang on a directory with two self-referential symlinks — minor [reproduced] (old m11: fixed for `togi build/check` via walkdir, still present here)
- **Where:** `crates/sumu_cli/src/fmt.rs:259-285` (`collect_dir`: hand-rolled walk, `path.is_dir()` follows symlinks, no cycle detection, skips dot-dirs but not `node_modules`); `crates/sumu_cli/src/atomic.rs:27` (`fs::canonicalize(path)` then replace the *target*; documented as intended); used by `fmt.rs:173`, `migrate.rs:217`, and by lint for collection.
- **Evidence:**
  ```
  other/victim.tg : "export fn   ugly( a:Number )->Number=a"
  other/notes.txt : "fn  x()->Number=1"
  repo/src/a.tg -> ../../other/victim.tg ; repo/src/b.tg -> ../../other/notes.txt
  $ cd repo && sumu fmt .          -> exit 0
  other/victim.tg : "export fn ugly(a: Number) -> Number = a"
  other/notes.txt : "fn x() -> Number = 1"            <-- a non-.tg file outside the repo was rewritten
  ```
  With `repo/src/loop1 -> .` and `repo/src/loop2 -> .`: `sumu fmt .`, `sumu lint .`, `sumu migrate double-quotes-to-single --check .` all still running at the 15–20 s timeout (exponential walk until ELOOP); `togi check .` returns immediately. With a single self-link `sumu fmt --check .` fails the whole run with exit 2 ("Too many levels of symbolic links") instead of skipping.
- **Impact:** limited — the target must parse as togi and is only reformatted/migrated — but it is a write outside the project by a formatter run on an untrusted checkout, and a trivial DoS for pre-commit/CI formatting. `sumu fmt .` also descends into `node_modules`.
- **Fix:** reuse the `walkdir` collector (no symlink following, skip `node_modules`), and refuse (or at least not canonicalize out of the root) when a collected file is a symlink leaving the root.

### P13. `--mutate`'s "5s timeout per mutant run" is defeated when the test spawns a child that inherits stdio; the child is never killed — minor [reproduced]
- **Where:** `crates/sumu_cli/src/test_cmd.rs:1429-1505` (`child.kill()` kills only `node`; the reader threads are then `join`ed and block until every holder of the pipe exits), used by `mutate.rs:175`. Same pattern in `crates/togi_verify/src/smt/solver.rs:171-178` and `lean/checker.rs:162-176` (code-confirmed; z3/lean do not normally fork).
- **Evidence** (`repro/p_mutate_timeout_escape.tg`: a `#[test]` that calls `spawn('sleep', ['25'], { stdio: 'inherit' })` and then loops on an exported `dec`):
  ```
  $ time sumu test m.tg --mutate
  timeout mutant: m.tg:3: operator - -> + in `dec` (- -> +) killed after 5s timeout
  timeout mutant: m.tg:3: integer literal 1 -> 0 in `dec` (1 -> 0) killed after 5s timeout
  mutation testing: no survivors …: 3 killed (2 by timeout), 0 invalid, 3 run (cap 50; 5s timeout per mutant run)
  real 1m40s          <-- 4 runs x 25 s, not <= 4 x 5 s
  ```
  With `sleep infinity` the command never returns and the orphaned children survive it. Fix: run node in its own process group / job and kill the group; do not block on pipe EOF after a kill.
- No source file is rewritten by `--mutate` (mutants are in-memory `DiskFile`s emitted to a private temp dir) — see "Done well".

### P14. `sumu test` / `sumu run --record|--replay` runners interpolate source file names into JS unescaped — minor [reproduced] (old m2: still present; one more site added)
- **Where:** `crates/sumu_cli/src/test_cmd.rs:385` (`await import('./{}')`), `crates/sumu_cli/src/record_replay.rs:538-542`.
- **Evidence:** `sumu test "don't.tg"` → `run-tests.mjs:240  await import('./don't.js'), SyntaxError: Unexpected identifier 't'`, exit 1. (Not a privilege issue — tests execute anyway — but the whole run dies with a confusing error; `#`/`?`/`%` in names mis-resolve.)

### P15. `sumu run --replay` returns trace values to typed code without validating them — minor [reproduced]
- **Where:** `crates/sumu_cli/src/record_replay.rs:472-484` (`takeTrace` returns `entry.result` as-is). Module doc: "never fabricates a value".
- **Evidence:** program `let n: Int = randomInt(0, 100)` / `console.log(n + 1)`; trace line `{"args":[0,100],"effect":"Random","op":"randomInt","result":"not-an-int"}` → prints `not-an-int1`, exit 0; `"result":99999` (outside `[0,100]`) → `100000`, exit 0. A hand-edited or corrupted trace silently breaks type/range invariants. Trace data is only `JSON.parse`d, never evaluated (good).

### P16. Symlinked sources are read and echoed in diagnostics — minor [reproduced]
- **Where:** `crates/togi_cli/src/workspace.rs:63-90` (walkdir does not *descend* symlinked dirs, but `path.is_dir()`/`read_to_string` follow file symlinks), `workspace/discover.rs:127-141` (single-file mode reads any `../…/x.tg`).
- **Evidence:** `p/src/leak.tg -> ../../secret/creds` (contents `AWS_SECRET_ACCESS_KEY=abcd1234`); `togi check .` prints the file's lines inside miette snippets (`unknown name AWS_SECRET_ACCESS_KEY` / `1 │ AWS_SECRET_ACCESS_KEY=abcd1234`). Relevant where logs of untrusted-PR builds are visible. `src/x.tg -> /dev/zero` or a FIFO would similarly exhaust memory / hang (`read_to_string`, no size cap) — [code-confirmed], not run.

### P17. `sumu test --update` rewrites sources and snapshot files with plain `fs::write` — minor [code-confirmed]
- **Where:** `crates/sumu_cli/src/test_cmd.rs:1570` (inline snapshots → the `.tg` source itself), `:1887-1890` (`file:` snapshots).
- The atomic `replace_file` introduced for fmt/migrate is not used here, so an interrupted/failed write truncates a source file. The "source changed since it was read" guard (`:1548-1557`) compares against the in-memory text loaded at start-up, not the file on disk, so an edit saved while the suite ran is overwritten.
- `file:` snapshot names reject `..`/absolute paths (`snapshot_path_for`, `:830-850`) — good — but any other file below the source dir is accepted (`file: 'package.json'`, `file: 'other.tg'`), and symlinks are followed on both read and write.

### P18. VS Code extension: `togi.sumu.path` is workspace-settable and `shellQuote` leaves shell metacharacters unquoted — minor [code-confirmed]
- **Where:** `packages/vscode/package.json:94-98` (no `"scope": "machine"`; no `capabilities.untrustedWorkspaces` declaration), `packages/vscode/src/extension.ts:14-26,37-47`, `packages/vscode/src/serverOptions.ts:36-37`.
- A checked-in `.vscode/settings.json` can set `togi.sumu.path` to any executable, which the extension spawns as the language server on activation (after the user trusts the workspace); with the setting empty, discovery starts at the workspace folder and has the P11 problem. `shellQuote` only quotes when the value matches `/[\s"'\`]/`, so `$(…)`, `;`, `&`, `|`, `<`, `>` in the configured or discovered path reach `terminal.sendText` unquoted for the `Togi: Build` / `Togi: Check` commands.
- **Fix:** mark the setting `machine`-scoped (or `machine-overridable` with restricted-mode handling), always single-quote in `shellQuote`.

### P19. Temp directories of `sumu run` / `test` / `verify --check-lean` leak on Ctrl-C — minor [code-confirmed] (old finding: still present)
- `tempfile::TempDir` cleans up on drop only; there is no signal handling anywhere in `crates/*/src` (grep for `ctrlc|signal_hook|SIGINT`: none) and `run_node` (`crates/sumu_cli/src/run.rs:218-237`) waits synchronously, so SIGINT kills sumu before the drop. Each interrupted `sumu run` of a long-running program leaves `/tmp/.tmpXXXX` (emitted JS + `node_modules` symlink).

### P20. Windows: `normalize_path` / `common_ancestor` still drop the drive/UNC prefix — major on Windows [code-confirmed] (old M10: still present)
- **Where:** `crates/togi_cli/src/paths.rs:10-12,23-27` (a `Prefix` component only sets `absolute = true`; the result is rebuilt from `PathBuf::from("/")`), `:60,78-83`.
- `absolute_normalized("D:\\proj\\src")` yields `\proj\src` (current drive). This path is used as the package root (`workspace.rs:426`), for single-file discovery (`discover.rs:127`), the lockfile location (`lockfile.rs:200`), and the `--out-dir` containment comparison (`build.rs:182-196`). Not runnable here (Linux).

## CI / supply chain (`.github/workflows/check.yml`, `package.json`, `pnpm-workspace.yaml`, `Cargo.toml`, `flake.nix`) — all [code-confirmed]

- **S1 (minor).** No top-level `permissions:` block in `check.yml`; jobs get the repository default `GITHUB_TOKEN` scope (read/write on older repos/orgs). Add `permissions: contents: read`. Positive: the trigger is `pull_request` (not `pull_request_target`), no secrets are referenced, no `${{ github.event.* }}` is interpolated into `run:` scripts — fork PRs cannot reach secrets or inject shell.
- **S2 (minor).** All actions are pinned to mutable tags, none to a commit SHA: `actions/checkout@v6`, `actions-rust-lang/setup-rust-toolchain@v1`, `taiki-e/install-action@nextest` (a moving ref that also downloads the *latest* cargo-nextest binary), `pnpm/action-setup@v6`, `actions/setup-node@v7`. `node-version: latest` is unpinned too, although `package.json` says `engines.node >= 26`.
- **S3 (minor).** Cargo steps run without `--locked` (`cargo clippy`, `cargo nextest run`, `cargo build -p togi_cli`), so CI silently re-resolves if `Cargo.lock` is out of date instead of failing. The `js` job has no `timeout-minutes`.
- **S4 (minor).** Root `package.json` `"prepare": "skills sync -y"` runs on every `pnpm install` (developers and the CI `js` job). It materialises agent-instruction files into `.agents/skills`, `.claude/skills`, `.devin/skills` (all git-ignored, i.e. never reviewed in diffs) from `@kwaa/skills` and from GitHub repos (`vercel-labs/agent-browser`, `anthropics/skills`). `skills-lock.json` pins a commit and a `computedHash` per skill, which is good, but (a) the install path needs network access to GitHub outside the package manager's integrity model, (b) `-y` auto-confirms, (c) the content is prompt material that coding agents load automatically — a compromised upstream or lock edit becomes an instruction-injection vector that no code review sees. I did not verify whether `skills sync` actually enforces `computedHash`. Consider running it explicitly rather than from `prepare`, and committing the synced skills.
- **S5 (info).** `pnpm-workspace.yaml`: `trustPolicy: no-downgrade` and an explicit `allowBuilds` deny-list are good. `allowBuilds` (new key) and `onlyBuiltDependencies: [unrs-resolver]` (legacy key) coexist — which one pnpm 12 honours for `unrs-resolver` should be made unambiguous. `@vscode/vsce-sign: true` permits a postinstall that downloads a platform binary. `minimumReleaseAgeExclude` lists `@kwaa/skills@0.2.1` but no `minimumReleaseAge` is set in the file (relies on the pnpm default). Catalog ranges are carets; the committed `pnpm-lock.yaml` is the real pin.
- **S6 (info, good).** `Cargo.toml`: Biome/oxc/salsa/tsrs/oxc_resolver/tempfile/walkdir are `=`-pinned; the unpublished Biome crates are git deps pinned to one full commit (`rev = 522d2c6b…`; `Cargo.lock` has three packages from that source: `biome_syntax_codegen`, `biome_ungrammar`, and a git copy of `biome_string_case` alongside the crates.io one) and are only used by the dev-time `togi_syntax_codegen`. `unsafe_code = "forbid"` workspace-wide. `napi = "3"`, `clap`, `notify`, `serde*` are caret ranges held by `Cargo.lock`.
- **S7 (info).** `flake.nix`: toolchain fetched with a fixed sha256; `flake.lock` committed. The dev-shell `code` shim builds and loads the in-repo extension and `target/debug/sumu` when launched anywhere below a directory containing `packages/vscode/package.json` — a path-based trust decision similar to P11 (only inside the nix dev shell). `.envrc` is `use flake` (direnv asks for approval).
- **S8 (info).** `crates/togi_syntax_codegen/src/lib.rs:338-346` runs `rustfmt` from `PATH` (argv, no shell) on files under `target/togi_syntax_codegen/<pid>`; dev-only. The scratch dir is not removed on the error paths.

## Status of earlier findings in this area

| Old id | Subject | Status at 64c0503 |
|---|---|---|
| drivers M1 | single-file `--out-dir` writes outside the out dir via `../` imports | **Fixed** [reproduced]: outputs mirror from the common ancestor (`out/app/main.js`, `out/lib/util.js`); lexical containment check at `build.rs:188-205`. Symlinks still bypass it (P1). |
| drivers M7 / packages m10 | `foo.tg` + `foo.tgx` clobber | **Still present** [reproduced] (P8) |
| drivers M8 | fmt/migrate non-atomic overwrite | **Fixed** [code-confirmed + fmt exercised]: `atomic.rs` temp + fsync + rename, `create_new`, permissions kept. Not applied to `sumu test --update` (P17). Residual nits: parent dir not fsynced; owner/hard links/xattrs not preserved; temp left on SIGKILL. |
| drivers M9 | predictable Lean temp dir + checking every `.lean` found | **Half fixed**: temp dir now `tempfile::tempdir()`; "check everything found" remains (P4), and a new predictable-path write appeared (P3). |
| drivers M10 | Windows drive prefix dropped | **Still present** [code-confirmed] (P20) |
| drivers m2 | runner `import('./<rel>')` unescaped | **Still present** [reproduced] (P14) |
| drivers m5 | `--emit-lean` paths not sanitised | **Still present** [reproduced] (P3) |
| drivers m11 | walkers follow symlinks / cycles | **Fixed for build/check/verify** (walkdir) [reproduced for check]; **still present for fmt/lint/migrate** [reproduced] (P12) |
| drivers n7 | temp dirs world-readable | **Fixed**: `tempfile` creates 0700 dirs |
| drivers (misc) | temp dir leak on Ctrl-C | **Still present** [code-confirmed] (P19) |
| drivers (misc) | watch polls whole tree every 200 ms | **Changed**: now `notify` events (`watch.rs`); single-file mode still watches the parent directory recursively (incl. `node_modules`), and modules imported via `../` outside it are not watched [code-confirmed]. |
| migrate | refuses output that no longer parses | **Holds** [code-confirmed]: `migrate.rs:196-207` (`syntax_regression` → `Refused`, file untouched, exit 1) |
| packages C1 | wrapper fork bomb | **Fixed** [code-confirmed] (self-skipping PATH search) |
| packages M1 | runs any ancestor `target/*/togi` | **Narrowed, still exploitable** [reproduced] (P11) |
| packages M2 | `compileFile` writes outside its temp dir | **Fixed** by the M1 CLI fix; `entryOutputDir` (`compile.ts:143-165`) locates the moved entry output [code-confirmed] |

## Hypotheses tested and refuted

- **Lean / SMT script injection from source text** (to get `#eval` code execution in `lean`, or a forged `unsat`): not possible as far as I can see. The verification IR has only Int/Bool literals and identifiers (`togi_verify/src/ir/types.rs`), identifiers go through `lean_ident` / `sanitize_smt_name` (alphanumerics and `_`/`-` only), no source strings, comments or file names are copied into scripts. [code-confirmed]
- **`--emit-smt` path traversal:** refuted [reproduced] — names go through `sanitize_file_component` (`lib.util.tg.clamp.bounded.smt2` stayed inside the dir).
- **`--out-dir` escape via `..` imports / odd out dirs** (`--out-dir out`, `--out-dir ../../outabs/..`): refuted [reproduced]; all outputs stayed under the normalised out dir.
- **Symlink cycle hangs `togi build/check`:** refuted [reproduced] (returns immediately with two self-links in `src/`).
- **Argument/option injection into `node`, `z3`, `lean`:** refuted [code-confirmed]. All spawns use `Command` argv, no shell; program args follow the script path (`run.rs:219`); z3 gets the script on stdin with fixed flags; lean gets a path that is always prefixed by a directory.
- **`--mutate` rewriting sources in place / leaving mutated files after interruption:** refuted [code-confirmed + run]; mutants exist only in memory and in a private temp dir.
- **Replay executing recorded data:** refuted [code-confirmed]; `JSON.parse` only (but see P15).
- **`file:` snapshot names escaping via `..` or absolute paths:** refuted [code-confirmed] (`snapshot_path_for`).
- **tsconfig `extends` loops / unbounded chains:** refuted [code-confirmed]; both readers track visited canonical paths and cap depth (`togi_codegen/src/tsconfig.rs:118-130`, `togi_dts/src/shadow/tsconfig.rs:131-160`), and only follow relative `extends`.
- **z3/lean looked up via attacker-influenced config:** refuted; only `TOGI_Z3_BIN` / `TOGI_LEAN_BIN` env or `PATH`; the Lean fallback inside `verify_package` is opt-in via `TOGI_LEAN_BIN` (`discharge.rs:379`). No project file can name a binary. (The JS wrappers are the exception: P11.)

## Done well

- Process spawning is uniformly shell-free with explicit argv; stdout/stderr are drained on threads; z3 (5 s + `-T:`) and lean (30 s) have hard timeouts.
- Private temp dirs via `tempfile` (0700, unpredictable) everywhere in the Rust CLIs; the old pid-named dirs are gone.
- `sumu fmt` / `migrate` writes are atomic and `migrate` refuses rewrites that stop parsing.
- Single-file `--out-dir` now has both a layout that keeps `../` modules inside the out dir and a defence-in-depth containment check.
- `sumu run`/`test` reject module paths that escape the common root before emitting (`run.rs:86-95,141-150`).
- Lockfile: deterministic JSON, self-contained SHA-256, verify-before-emit, never rewrites an existing lock, clear drift messages, v1 rejected with guidance.
- Verification scripts are built from a tiny typed IR with sanitised identifiers — no injection surface.
- CI uses `pull_request`, no secrets, pinned Rust nightly, exact-pinned pre-1.0 crates, `unsafe_code = "forbid"`.
- The wrapper fork-bomb fix (`TOGI_WRAPPER_SKIP`) is careful (realpath comparison, cross-wrapper hand-off).

## Not covered

- `crates/sumu_lsp/**` (URI→path handling, what the server reads/writes, crash-resistance) beyond noting that P5 applies to it in principle (not run against the LSP).
- `togi_dts` extern check internals: exactly which files tsrs/oxc_resolver read for a crafted `tsconfig.json` (`paths`, `typeRoots`, `types`) or package (`typesVersions`, `exports`), and whether their contents can surface in diagnostics. Only the entry points (`packages.rs`, `imports.rs`, tsconfig chain loaders) were read.
- `packages/unplugin`, `packages/std`, most of `packages/togi/src/compile.ts`/`native.ts` behaviour beyond binary/addon discovery; the VS Code extension beyond its spawn path.
- `crates/togi_cli/src/json.rs`, `check.rs`, `report.rs` were only skimmed for filesystem/process use (none beyond reads).
- `proptest.rs` (`--fuzz`) generator logic; only its process/FS surface (shared with `test_cmd.rs`) was reviewed.
- Windows and macOS behaviour (P20 is code-only); real `lean` runs (a stub `TOGI_LEAN_BIN=/bin/true` was used); memory/time DoS of z3 on adversarial contracts (no `-memory` cap is passed — [suspected] minor).
- Dependency CVE audit of `Cargo.lock` / `pnpm-lock.yaml` (no network).
