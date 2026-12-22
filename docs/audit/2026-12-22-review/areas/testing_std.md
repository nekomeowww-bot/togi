# Area review: `sumu run` / `sumu test` tooling and `packages/std`

Repo `<repo>` at 64c0503. Reviewed: `crates/sumu_cli/src/{test_cmd,proptest,mutate,record_replay,run,compiler,watch,main}.rs`, `packages/std/src/**`.
Experiments used the prebuilt `sumu` binary from this commit, node v26.15.1, only on copies in `togi-review/v2/scratch/testing/`. Repros are saved under `togi-review/v2/repro/ts_*`.

Evidence tags: [reproduced] = ran it, output quoted; [code-confirmed] = read from current source, not run; [suspected] = hypothesis.

(This file is written incrementally; the summary section at the end is added last.)

---

## A. Test-result integrity (false PASS / never-executed tests)

### A1. major — a test calling `process.exit(0)` turns a failing suite into exit 0 (plain and `--json`) [reproduced]
`crates/sumu_cli/src/test_cmd.rs:2091-2095` (`run_node_json` / `run_node`): the host uses only the node exit status; it never requires the summary line (`N passed, M failed`) or the JSON report to be present. Tests run in-process in the runner (`test_cmd.rs:495-565`), so any `with Js` test (or code it calls, or a dependency) that exits ends the run with that code.

Input `ts_exit0.tg`:
```togi
#[test]
fn first() {
  inspect(1, '2')
}

#[test]
fn sneaky() with Js {
  process.exit(0)
}

#[test]
fn never() {
  inspect(1, '2')
}
```
`sumu test ts_exit0.tg` →
```
FAIL first: inspect failed: expected 2, got 1
FAIL never: inspect failed: expected 2, got 1
exit=0
```
(no summary line). `sumu test ts_exit0.tg --json` → empty stdout, exit 0.
Fix direction: treat a missing summary/report as failure (exit 2), in all modes; `--mutate` already half-does this via `suite_failed`, but note `suite_failed` (`mutate.rs:90-96`) returns `false` when no summary exists, so a mutant whose suite exits 0 early is counted as *surviving*, and a baseline that exits 0 early is accepted as passing.

### A2. major — property test with an unsupported parameter type passes vacuously as "ok (20 cases)" [reproduced]
`crates/sumu_cli/src/proptest.rs:134-137, 548` generate a single `undefined` argument for any type without `derive(Arbitrary)`; the doc comment claims this "fails inside the test rather than silently passing". It only fails if the body happens to dereference the argument. Contract-derived tests do get a visible `skip` (`proptest.rs:1168-1178`), property tests do not.

Input `ts_unsupported_param.tg`:
```togi
struct Plain { n: Int }

#[test]
fn unsupportedParam(p: Plain) {
  inspect(1, '1')
}

#[test]
fn unsupportedBool(p: Plain) -> Bool = true
```
`sumu test` →
```
ok unsupportedBool (20 cases)
ok unsupportedParam (20 cases)
2 passed, 0 failed
exit=0
```
20 identical calls with `undefined`, reported as 20 cases. The same applies to any struct/enum nested past `MAX_PROP_DEPTH` (8) and to recursive types (bottom out as `undefined` deep inside a typed value, `proptest.rs:217-219`).

### A3. major — contract-derived tests silently skip real bugs: any error whose message contains `contract violation: requires` is treated as "precondition not met" [reproduced]
`crates/sumu_cli/src/test_cmd.rs:583-586` (runner) and `:321-324` (shrinker) classify by substring on `error.message`, not by which function raised it. A callee's violated precondition (i.e. a bug in the function under test) is indistinguishable from the tested function's own `requires` rejecting the generated input.

Input `ts_contract_nested.tg`:
```togi
#[requires(n >= 0)]
export fn half(n: Int) -> Int = n * 2

#[requires(n >= -5000)]
#[ensures(result >= 0)]
export fn buggy(n: Int) -> Int = half(n - 1)

#[ensures(result == 'ok')]
export fn messageBug(n: Int) -> String {
  if n < 100 {
    panic('contract violation: requires nothing really')
  }
  'ok'
}
```
`sumu test` →
```
ok contract_half (11 cases)
ok contract_buggy (10 cases)
ok contract_messageBug (3 cases)
3 passed, 0 failed
exit=0
```
but `buggy(0)` (which satisfies `buggy`'s own `requires`) throws `Error: contract violation: requires in half` under `sumu run` (repro `ts_contract_main.tg`). Half of the generated inputs for `buggy` hit the bug and were dropped as "skipped"; `messageBug` panics for 17 of 20 inputs and passes. The emitted message already carries the function name (`requires in half`), so the runner could match `requires in <fn under test>` exactly; better, a marker property on the error object.

### A4. major — `--fuzz` adds no coverage: 100 cases are the same 20 argument tuples repeated 5 times [reproduced]
`crates/sumu_cli/src/proptest.rs:885` picks candidate `(case + 7*param) % len` from fixed 20-entry pools (`INT_POOL`, `NUMBER_POOL`, `STRING_POOL`, `proptest.rs:452-483`; arrays have 5 candidates, bools 2). With every pool length dividing 20, case `i` and case `i+20` are identical.

Input `ts_fuzz.tg`:
```togi
#[test]
fn pairs(a: Int, b: Int) with Js {
  console.log('{a},{b}')
}
```
`sumu test ts_fuzz.tg --fuzz | sort | uniq -c | sort -rn | head -3` →
```
      5 999999,-100
      5 7,-10
      5 5,2
```
and `sort -u | wc -l` = 22 (20 distinct pairs + 2 runner lines). The run prints `ok pairs (100 cases, fuzz)`. For two `Int` parameters only 20 of 400 pool pairs are ever tried without `--seed`, and always the same ones (b is always the pool element 7 positions after a). The pools also contain no boundary values: no `MAX_SAFE_INTEGER`/2^31/2^53 for `Int`; no `NaN`, `±Infinity`, `-0` for `Number`; no astral/combining/`'`/`\`/`{` strings. "Property testing" here is a fixed 20-row table; the tool's output (`100 cases, fuzz`) overstates it. ADR-0032 promises `Arbitrary`-driven inputs and a time-budgeted fuzz.

### A5. major — `@example` doctests are silently dropped in several natural spellings; nothing reports them as skipped [reproduced]
`crates/sumu_cli/src/test_cmd.rs:996-1003, 1108-1159`. Input `ts_doctest_skipped.tg` has five wrong-on-purpose examples; only fenced ones run:
- code on the line after a bare `@example` (the common JSDoc form): `* @example` / `* inspect(add(1, 2), '999')` → treated as prose, not run;
- `/** @example add(1, 2) == 999 */` → binary expression → "prose";
- `/** @example inspect(add(1, 2), '999') — wrong on purpose */` → does not parse → "prose".
Output: only `sumu_doctest_add2_0` (fenced) and the method doctest ran; the three above produced no line at all and the run would be green without the deliberately failing method example. `.tgx` files contribute no doctests at all (`test_cmd.rs:1216`). A user cannot tell an executed example from an ignored one; at minimum print `skip` lines (as contract tests do).

### A6. minor — a doctest (or zero-parameter test) that evaluates to `false` passes [reproduced]
`test_cmd.rs:555` ignores the return value for zero-parameter tests, while parameterized `-> Bool` tests fail on `false` (`:511`). Input `ts_boolfalse.tg`: `#[test] fn returnsFalse() -> Bool = false` → `ok returnsFalse`; fenced doctest body `add(1, 2) == 999` → `ok sumu_doctest_add_0` (`ts_doctest_bool.tg`). Inconsistent and a natural way to write an example.

### A7. minor — a fenced example in another language breaks the whole test run, with a diagnostic pointing into generated code [reproduced]
`test_cmd.rs:1123-1127` ignores the fence info string. A ```` ```ts ```` usage example in a doc comment (plausible for a library consumed from TS) makes `sumu test` fail compilation: `ts_doctest_tsfence.tg` (33 lines) reports `` `const` is not togi syntax `` at `d1.tg:47:1` inside `fn sumu_doctest_add5_0() {` — a line that does not exist in the user's file. Only ```` ``` ````/```` ```togi ```` fences should be collected, and diagnostics should be mapped back.

### A8. minor — late asynchronous failures are lost [reproduced]
The runner ends with `process.exit(...)` (`test_cmd.rs:606`), so timers/unawaited work scheduled by a test never run. `ts_async.tg`: `fn lateThrow() with Js { setTimeout(() => panic('late failure'), 0) }` → `ok lateThrow`. (A returned rejected promise *is* caught: `FAIL floatingRejection: boom`.) There is also no `unhandledRejection`/`uncaughtException` hook attributing a failure to a test.

### A9. minor — zero tests collected / filter matching nothing exits 0 [reproduced]
`sumu test empty.tg` → `0 passed, 0 failed`, exit 0; `--filter nomatch` likewise (`{"tests":[],"passed":0,"failed":0}` under `--json`). A typo in `--filter` in CI is a green run. Also `test_cmd.rs:572-574`: a contract test whose export is missing at runtime is silently `continue`d (not counted) [code-confirmed].

### A10. minor — no timeout outside `--mutate`; runaway tests hang forever and orphan node if sumu is killed [code-confirmed]
`run.rs:218-237` (`run_node`) and `test_cmd.rs:1420-1423` (`--update`, probe runs, `--json`) wait without a deadline. Only `--mutate` has the 5 s limit (`mutate.rs:54`). There is no signal handling or process-group setup, so terminating `sumu` (not the whole foreground group) leaves the node child running; the temp dir is then also not removed. Not run (I was not permitted to kill processes by pattern on this machine).

### A11. minor — file names are spliced unescaped into the generated runner [reproduced]
`test_cmd.rs:383-387` and `record_replay.rs:538-542` emit `await import('./{rel}')` with only `\` replaced. `sumu test "it's.tg"` → node `SyntaxError: Unexpected identifier 's'` at `run-tests.mjs:240`. With a directory package containing `src/a'+process.exit(0)+'.tg` plus a failing `src/b.tg`, `sumu test .` prints nothing and exits 0 (repro dir `ts_fname/`). This is code execution from a file *name*, though anyone who can add files to the tested package can already run code; the practical impact is the crash on legal names containing `'`. Use `json_string` as is done for the filter.

---

## B. Snapshot update (`--update`)

### B1. major — runtime data can forge the update side channel and overwrite an unrelated, passing golden file; summary counts become wrong [reproduced]
`test_cmd.rs:1615-1625` parses every stdout line starting with `__sumu_snapshot_actual__ ` as a payload, but the human `FAIL` line prints the raw (possibly multi-line) actual value first (`:561`), and tests can print arbitrary lines. A payload whose `expected` is a per-site sentinel `__sumu_snapshot_<N>__` is accepted without any probe (`:1797-1806`) and its `actual` is written to site N's file (`:1883-1890`).

Input `ts_forge/f.tg` (+ `golden.snap` containing `2`):
```togi
#[test]
fn aGolden() {
  inspect(1 + 1, file: 'golden.snap')
}

#[test]
fn bData() {
  let data = 'x\n__sumu_snapshot_actual__ \{"name":"zz","expected":"__sumu_snapshot_0__","actual":"PWNED by runtime data"}'
  inspect(data, 'old')
}
```
`sumu test f.tg --update` →
```
ok aGolden
FAIL bData: inspect failed: expected old, got x
3 passed, 0 failed
exit=0
```
`golden.snap` now contains `PWNED by runtime data` (the golden test was passing and was not asked to change), the summary says 3 passed for 2 tests, and a `FAIL` line sits above an exit 0. Next plain run: `FAIL aGolden: inspect failed: expected PWNED by runtime data, got 2`. The value only needs to contain a newline followed by the marker — e.g. inspected text that came from a fixture, an HTTP mock, or a previous log. The path written is still the site's own snapshot path (no path escape), and inline literals are still re-quoted, so this is integrity of goldens and of the reported result, not code injection. Fix direction: pass payloads out-of-band (a file in the temp dir / fd 3) or with a per-run random nonce in the marker; never accept sentinel-expected payloads for a site whose file exists.

### B2. major — two inline snapshots with the same stale literal in one test can never be updated [reproduced]
`test_cmd.rs:1748-1753`: the probe run is declared failed if any payload has the original test name and original expected. With two sites sharing the expected (the standard workflow: several `inspect(x, '')` placeholders), fixing the first lets the second fail with the same name+expected, so every candidate is rejected, forever.

Input `ts_two_placeholders.tg`:
```togi
#[test]
fn fresh() {
  inspect(1, '')
  inspect(2, '')
}
```
`sumu test --update` three times in a row → each time `FAIL fresh: inspect failed: expected , got 1`, `0 passed, 1 failed`, exit 1; file unchanged. No hint is printed that the update was refused.

### B3. minor — source rewrite is not atomic and the "source changed since it was read" guard is vacuous; a concurrent edit is clobbered [reproduced]
`test_cmd.rs:1543-1570`: the guard compares the recorded literal against `disk.text` — the in-memory copy loaded before the run — never against the file on disk, then `fs::write`s the stale buffer (truncate-then-write; `sumu fmt`/`migrate` use `atomic.rs`, this path does not). Runs can be long (one probe run of the whole suite per candidate site).

`ts_toctou.tg` appends a line to its own source during the test (standing in for an editor save); after `--update` the appended line is gone and the output is `ok edits (snapshot updated)`. Same for `.snap` writes (`:1887-1890`).

### B4. minor — snapshot writes follow symlinks out of the package [reproduced]
`snapshot_path_for` (`test_cmd.rs:830-850`) rejects `..`/absolute names lexically only. With `link.snap -> ../outside/target.txt`, `inspect(42, file: 'link.snap')` + `--update` rewrote `../outside/target.txt` to `42` (repro `ts_symlink/`). Same for a symlinked source file. Low impact (the repo author controls the links) but worth a `symlink_metadata` check given `--update` is run on checked-out third-party branches.

### B5. minor — a `file:` golden whose value contains a control character can never pass, while `--update` reports success every time [reproduced]
`effective_file_expected` (`test_cmd.rs:866-881`) replaces an "unquotable" snapshot with the sentinel. `ts_ansi.tg`: `inspect('\u{1b}[31mred\u{1b}[0m', file: 'ansi.snap')` → `--update`: `ok ansiGolden (snapshot updated)`, exit 0, file written correctly; plain run right after: `FAIL ansiGolden: inspect failed: expected __sumu_snapshot_0__, got ^[[31mred^[[0m`. ANSI-coloured output is a typical golden. For inline sites the update is silently not applied (`:1907`), with no message why. `quote_togi_string` could emit `\u{…}` for all control characters, as it already does for U+2028/9.

Refuted for this section: see "Refuted" below (quoting/injection through the rewritten literal, CRLF, multi-site same file).

---

## C. Mutation testing

### C1. minor — `--mutate` ignores `@example` doctests, reporting survivors that the normal suite kills [reproduced]
`mutate.rs:118` calls `build_transformed_package` (no doctests), unlike `run_tests` (`test_cmd.rs:2007-2009`). `ts_mutate.tg`: `/** @example inspect(add(2, 3), '5') */ export fn add(...) = a + b` → `surviving mutant: m.tg:2: operator + -> - in `add``, although `sumu test` runs `sumu_doctest_add_0`. `--seed` is also dropped (`mutate.rs:167`), and `--update` combined with `--mutate` is silently ignored.

### C2. minor — early-exit suites are scored wrong [code-confirmed]
See A1: `suite_failed` (`mutate.rs:90-96`) treats "no summary line" as not failed, so with exit code 0 the mutant counts as surviving and such a baseline as passing.

Notes (not findings): equivalent mutants are reported as survivors (e.g. `0 -> -1` in `while i > 0` over a decreasing Int) — inherent; only the first 50 mutants in source order are run (`MAX_MUTANTS`), disclosed in output.

---

(continued below: D determinism/seeds, E record/replay, F std, G run/watch, refuted, done well, not covered)

## D. Determinism, seeds, generation, shrinking

### D1. minor — `derive(Arbitrary)`/property generation does not understand refinement aliases: spurious FAILs with `undefined` inside typed values [reproduced]
`proptest.rs:228-308` resolves only `struct`/`enum` origins; a `type NonNeg = Int where 0 <= self` parameter or field is `Unsupported` → `undefined`.
Input (`ts_refined.tg`):
```togi
export type NonNeg = Int where 0 <= self

#[derive(Arbitrary)]
export struct Acct { balance: NonNeg, name: String }

#[test]
fn refinedParam(n: NonNeg) -> Bool = n >= 0

#[test]
fn refinedField(a: Acct) -> Bool = a.balance >= 0
```
→
```
FAIL refinedField (counterexample: Acct { balance: undefined, name: "" }) seed: 12185676844062616147
FAIL refinedParam (counterexample: undefined): refinement violation: parameter `n` in refinedParam seed: 14316023170780887222
```
Both properties are true for every well-typed value. Combined with A2, an unsupported type yields either a false FAIL or a vacuous PASS depending on whether the body touches the value; neither is announced as "unsupported". Generated struct values are also plain object literals built field-wise (`proptest.rs:361-377`), so any invariant a constructor/refinement would enforce is bypassed.

### D2. minor — generation is a fixed table, not seeded-random (see A4) [code-confirmed]
Without `--seed`, the "seed" printed for a failure is just FNV-1a(`name#index`) used as a case label (`proptest.rs:20-31`); it only influences the `Random` handler stream. With `--seed`, tuples are re-paired by splitmix (`:85-100`, `state % len`: modulo bias is irrelevant at len ≤ 20) but still drawn from the same 20-entry pools. Enum variants are `case % variants.len()` so with > 20 variants (or > 100 under `--fuzz`) later variants are never generated in default mode [code-confirmed, `:405-407`].

### D3. minor — stale comment / lossy Rotate matching [code-confirmed]
`proptest.rs:40-46, 62-64` and `test_cmd.rs:280-287` match a `--seed` against printed seeds via `f64` equality "because printed seeds reach the user through JS f64 rendering"; seeds are now emitted as decimal strings (`proptest.rs:1051-1056`), so the lossy compare is unnecessary and makes ~2^11 neighbouring u64 values alias to "replay case k" instead of a mixed run. Harmless in practice.

Round-trip itself works [reproduced]: default failure prints `seed: 9113424826091594654`; `--seed 9113424826091594654` reproduces the identical line; `--seed 12345` twice gives identical output; `--seed 18446744073709551616` is rejected by clap (exit 2); `--json` carries the seed as a string.

## E. Record / replay (`sumu run --record/--replay`, `packages/std/src/record-replay.ts`)

### E1. minor — replay trusts the trace's `result` values with no type/range validation [reproduced]
`record_replay.rs:455-482` and `record-replay.ts:72-108, 244-264` check only shape (`effect`,`op`,`args`,`result` present). A hand-edited/stale trace with `"result":"__proto__"` for `Random.randomInt(0,2)` is returned into a variable typed `Int`: the program printed `idx __proto__ -> ` (indexing an array with it), and `Clock.now` strings produced `NaN`; exit 0. Through std: `createReplayingHandlers` returned an object for `randomInt(0, 2)`. Traces are parsed with `JSON.parse` only — nothing is `eval`ed and `__proto__` keys do not pollute prototypes (checked: `({}).polluted === undefined`). Suggest validating per-op result types (integer within `[min,max]`, finite number, `null`).

### E2. minor — `--record <trace>` truncates whatever path it is given, including the program's own source [reproduced]
`record_replay.rs:377` (`writeFileSync(TRACE_PATH, '')`) with only a parent-dir check at `:562-570`. `sumu run --record victim.tg victim.tg` (an easy slip, since `--record` takes a value) exits 0 and leaves `victim.tg` containing JSONL. Refuse a trace path that is one of the loaded sources or has a `.tg/.tgx` extension; write via temp+rename.

### E3. info — what is recorded
Only `Random.randomInt`, `Clock.now/sleep`, `Task.sleep` args/results; no env, no Console output, and `Net` refuses in both modes, so no secrets reach the trace today. Divergence detection compares effect/op/`JSON.stringify(args)` in order plus a trailing-entries check; by design a changed program making the same calls with the same args replays silently. The exhaustion check is skipped if the program exits early itself (`process.exit`) [code-confirmed, `record_replay.rs:551-553`].

## F. `packages/std` handlers

### F1. major — the default ("production") `Clock` is frozen and `sleep` does not wait; this contradicts ADR-0030 [reproduced]
`packages/std/src/index.ts:97-114`: `defaultHandlers.Clock` is `createFakeClock(Date.now())` evaluated once at module load; `Clock.sleep`/`Task.sleep` only add to that counter and return immediately. `sumu run --record` mirrors it (`record_replay.rs:396-422`).
- `ts_std_handlers.mjs` (std sources copied to scratch, run with node): `defaultHandlers.Clock.now advanced by 0 ms after 300ms busy wait`; `Task.sleep(2000)+Clock.sleep(2000) took 0 ms wall; clock advanced 4000`.
- `ts_record_clock.tg` under `sumu run --record`: a 300M-iteration loop between two `now()` calls → `elapsed by Clock: 0 ms`; `sleep(3000)` → `wall time spent in sleep(3000): 0 ms; Clock says 3000`.
Consequences for real programs using the default handlers: timestamps never advance (every log line/TTL/token expiry uses process-start time), elapsed-time measurement reads 0, and any retry/backoff/poll/rate-limit loop built on `sleep` becomes a busy loop hammering its target. ADR-0030 says the default handler "uses the JavaScript event loop and `Promise.all`/`Promise.race`"; the JSDoc at `clock.ts:19` ("backed by `Date.now()` and timers") is true only for the unlinked `clockHandler` export, which `defaultHandlers` does not use. If synchronous handlers are a deliberate interim step (commit 94cf52a), `Clock.now` should at least read the real clock and the limitation should be stated in README/ADR.

### F2. minor — default `Task` handler has no concurrency semantics; `race`/`cancel` are inert [reproduced]
`task.ts:131-168`: `race([slow, fast])` → always the first task (`race -> slow [ 'slow' ]`, second never runs); `spawn` runs the task to completion before returning, so `cancel()` afterwards is a no-op (`after cancel join -> 1 aborted true`); a "race against timeout" can never time out. Any closure returning a thenable throws, so `Task` cannot be combined with `Async` work at all. Same ADR-0030 divergence as F1; documented in the interface comment but not in the ADR.

### F3. minor — `randomInt` returns non-integers for very wide ranges; `Math.random` default is undocumented as non-cryptographic [reproduced]
`random.ts:16-31` (and the copies in `test_cmd.rs:223-230`, `record_replay.rs:386-395`): `hi - lo + 1` overflows; `randomInt(-Number.MAX_VALUE, Number.MAX_VALUE)` → `Infinity` three times out of three. From togi the arguments are `Int`, so this needs a JS caller, but ranges wider than 2^53 from togi still lose integrality/uniformity, and the seeded generator has only 32 bits of resolution (mulberry32) for any range > 2^32. Neither `random.ts` nor the README says the default handler is `Math.random` and unsuitable for tokens/IDs/secrets; with an effect literally named `Random` and no crypto alternative, that should be stated (or a `crypto.getRandomValues`-backed handler offered).

### F4. minor — seed aliasing in `createSeededRandom` [reproduced]
`random.ts:62-78` uses `seed >>> 0` for numeric seeds: seeds `0`, `0.5` and `2654435769` give the identical sequence (`358890,105903`), `-1` ≡ `4294967295`, `1.9` ≡ `1`. Also, the `sumu test` runner derives state from FNV-1a-64 of `name#case` (+ seed string) (`test_cmd.rs:171-189`) while `createSeededRandom(string)` uses FNV-1a-32 of the string, so a seed printed by `sumu test` cannot reproduce the same `Random` stream through `createTestHandlers({ randomSeed })` despite the JSDoc saying the two harnesses behave identically [code-confirmed].

### F5. minor — `createTestTaskHandler`: joining a task from inside itself throws `undefined` [reproduced]
`task.ts:240-267`: `runEntry` returns early for a `running` entry, `entry.outcome` is unset, and `throw entry.outcome?.error` throws `undefined` (`self-join threw: undefined`). Should throw a descriptive deadlock/cycle error. Likewise `cancel()` on a running entry only aborts the signal.

### F6. minor — `createFakeClock.sleep` edge values [reproduced]
`clock.ts:46-55`: `sleep(NaN)` resolves immediately (`NaN > 0` is false) instead of rejecting like `advance`/`Task.sleep` do; `sleep(Infinity)` leaves a waiter that no `advance` can ever release (`pending after huge advance 1`).

### F7. info — Net
`net.ts` only refuses; the test runner and record/replay runners also refuse. There is no real network handler in std to audit (no URL validation/redirect/header surface exists yet). Note the handler signature is synchronous `fetch(url) => string`, so a real handler cannot be written against it without blocking I/O.

`noStd` from the std side: std has no knowledge of it; enforcement is entirely in `togi_cli/src/json.rs` (out of my area). Not exercised.

## G. `sumu run` / `watch`

### G1. minor — `--max-cycles 0` exits immediately although help says "0 = unlimited" [reproduced]
`watch.rs:143-145` vs help text in `compiler.rs:29`. `sumu build w.tg --watch --max-cycles 0` → prints `watching w.tg...` and returns in 6 ms, exit 0.

### G2. info/minor — compiled output goes to a world-readable temp dir [reproduced]
`run.rs:201-216` uses `tempfile::tempdir()`; observed `/tmp/.tmp4jEHVa` mode `755` containing `package.json` and the emitted JS (and, for record/replay and tests, the generated runner). Names are random and created with `mkdir` (no symlink race), and the dir is removed on normal exit, but on a shared host other users can read the compiled program while it runs; it is leaked if sumu is killed. Consider mode 0700.

### G3. info — watch-mode notes [code-confirmed]
Single-file watch registers a recursive watch on the file's whole parent directory (`watch.rs:20-33`, e.g. a repo root with `node_modules`), and any `.tg/.tgx` change anywhere under it triggers a rebuild; events are debounced 200 ms but a change arriving during a build is drained only on the next cycle. No path from an event is used for anything but the extension test.

---

## Refuted / did not reproduce

- Code injection from runtime values into source via `--update`: `quote_togi_string` (`test_cmd.rs:897-919`) held for `'`, `\`, `{`, `${`, `"`, `}`, `\n`, `\t`, U+2028, non-ASCII; the rewritten file re-ran green and literal == value. Control characters refuse the rewrite rather than emit raw bytes.
- Wrong inline site rewritten: sites are located by HIR source-map byte ranges and verified against the recorded literal; ambiguous matches go through probe runs. Could not make it rewrite a wrong inline site (the only steering found is B1, limited to `file:` sites).
- CRLF source + value containing `\r\n`: updated correctly, line endings preserved. Two tests updating the same file in one run: both applied.
- Snapshot name path escape via `..`/absolute path: refused (lexically) — only the symlink case (B4) gets out.
- Property test with an inline snapshot being "updated" to the shrunk counterexample: not updated, stays FAIL.
- `sumu run` argument/option injection: node is spawned with an absolute temp path as the script and user args after it (`process.execArgv` empty; `--inspect -e x -- y` arrived as program args); a source file named `-e.tg` runs as a program. No shell is involved anywhere.
- Mutation testing touching user files: mutants are applied to in-memory copies in a fresh database; md5 of the source unchanged after a run including two timeout kills; node children are killed at the 5 s deadline and reaped.
- A test returning a rejected promise: reported as FAIL.
- Prototype pollution / code execution through a trace: `JSON.parse` only; no pollution observed.
- Seed handling: 64-bit seeds round-trip as strings; oversized `--seed` rejected.
- Compile-failing mutants inflating the kill score: they are counted separately as `invalid` (`mutate.rs:637`).

## Done well

- Mutation testing never writes to the working tree; deterministic ordering, explicit cap and timeout disclosed in the summary; invalid mutants are not scored as killed; operators are located via CST tokens (strings/comments cannot be mutated).
- Snapshot literal quoting is careful, and the rewrite is range- and literal-verified rather than regex-based; `file:` names reject `..`/absolute paths; values are transported JSON-encoded rather than scraped from the human line.
- Zero-case contract tests fail loudly; unsupported contract parameter types print a visible `skip`.
- `--json` keeps seeds as strings, captures `console.*` per test, and documents the `process.stdout.write` residual.
- Custom effects in tests are rejected up front with a clear message; `Net` fails closed everywhere.
- Async Task closures fail loudly instead of leaking Promises; rejected thenables are defused.
- Replay divergence errors are specific (index, expected vs got), and trailing unconsumed entries are detected.
- No shell invocation; node receives an absolute script path; filter strings are JSON-escaped.

## Not covered

- `crates/sumu_cli/src/{verify,lint,fmt,migrate,atomic}.rs`, `sumu lsp`; `packages/std/src/model-checker.ts` (only skimmed its exports); the std vitest suites were not run (no `pnpm`).
- Orphaned-process / Ctrl-C behaviour and plain-run hangs (A10) were not executed, only read.
- Windows paths (`link_node_modules`/`link_relative_imports` fallbacks), non-UTF-8 sources, very large outputs, `.tgx` tests.
- Probe-run cost/complexity of `--update` on large suites (one full suite run per candidate site) was not measured.
- `noStd` enforcement (lives in `togi_cli`), and the codegen of contract checks/`inspect` rendering themselves.
- Timing-based watch behaviour (event storms, rename-heavy editors) beyond reading the code.

## Summary

Findings: 0 critical, 8 major (A1, A2, A3, A4, A5, B1, B2, F1), 22 minor (A6-A11, B3-B5, C1-C2, D1-D3, E1-E2, F2-F6, G1), plus info notes (E3, F7, G2, G3).
