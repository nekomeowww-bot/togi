//! `togi.lock` pinning of `@togi` inputs (ADR-0033, ledger 33.4): a
//! build records resolved `@togi` deps beside `package.json`, and a
//! later drift — in `node_modules` or in the lockfile itself — fails
//! the build and the check, naming the drifted dependency.

use std::{
  env,
  fs,
  path::{Path, PathBuf},
  process::Command,
};

fn bin() -> PathBuf {
  PathBuf::from(env!("CARGO_BIN_EXE_togi"))
}

fn root(name: &str) -> PathBuf {
  let dir = env::temp_dir().join(format!("togi-cli-lockfile-{name}-{}", std::process::id()));
  let _ = fs::remove_dir_all(&dir);
  fs::create_dir_all(&dir).unwrap();
  dir
}

fn write(root: &Path, rel: &str, text: &str) {
  let path = root.join(rel);
  fs::create_dir_all(path.parent().unwrap()).unwrap();
  fs::write(path, text).unwrap();
}

fn run_togi(dir: &Path, verb: &str, arg: &str) -> (i32, String, String) {
  let output = Command::new(bin())
    .arg(verb)
    .arg(dir.join(arg))
    .output()
    .unwrap();
  (
    output.status.code().unwrap_or(-1),
    String::from_utf8_lossy(&output.stdout).into_owned(),
    String::from_utf8_lossy(&output.stderr).into_owned(),
  )
}

const DEP_DTS: &str = "/** @togi-interface 1 */\n\n\
  /** @togi fn double(x: Int) -> Int */\n\
  export function double(x: number): number;\n";

/// An app package importing the `@togi` dep installed in its
/// `node_modules`, with an app `package.json` for the lockfile to
/// sit beside.
fn app_with_togi_dep(name: &str) -> PathBuf {
  let app = root(name);
  write(&app, "package.json", "{\n  \"name\": \"app\"\n}\n");
  write(
    &app,
    "node_modules/dep-togi/package.json",
    "{\n  \"name\": \"dep-togi\",\n  \"version\": \"1.2.3\",\n  \"exports\": {\n    \".\": {\n      \"types\": \"./dist/index.d.ts\",\n      \"import\": \"./dist/index.js\"\n    }\n  }\n}\n",
  );
  write(&app, "node_modules/dep-togi/dist/index.d.ts", DEP_DTS);
  write(
    &app,
    "node_modules/dep-togi/dist/index.js",
    "export function double(x) { return x * 2; }\n",
  );
  write(
    &app,
    "src/main.tg",
    "import { double } from 'dep-togi'\n\nconsole.log(double(21))\n",
  );
  app
}

#[test]
fn build_records_togi_lock_and_rebuild_keeps_it() {
  let app = app_with_togi_dep("records");
  let lock = app.join("togi.lock");

  let (status, _stdout, stderr) = run_togi(&app, "build", ".");
  assert_eq!(status, 0, "first build must pass: {stderr}");
  let text = fs::read_to_string(&lock)
    .unwrap_or_else(|_| panic!("togi.lock must be written beside package.json: {stderr}"));
  assert!(text.contains("\"dep-togi\""), "lock names the dep:\n{text}");
  assert!(
    text.contains("\"version\": \"1.2.3\""),
    "lock records the installed version:\n{text}"
  );
  let hash_at = text.find("\"sha256\": \"").unwrap() + "\"sha256\": \"".len();
  let hash = &text[hash_at .. hash_at + 64];
  assert!(
    hash
      .chars()
      .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()),
    "sha256 must be 64 lowercase hex chars: {hash}"
  );

  // A rebuild — and a check — accept the recorded pin unchanged.
  let (status, _stdout, stderr) = run_togi(&app, "build", ".");
  assert_eq!(status, 0, "rebuild against the lock must pass: {stderr}");
  assert_eq!(
    fs::read_to_string(&lock).unwrap(),
    text,
    "a matching lockfile is left byte-identical"
  );
  let (status, _stdout, stderr) = run_togi(&app, "check", ".");
  assert_eq!(status, 0, "check against the lock must pass: {stderr}");
  let _ = fs::remove_dir_all(&app);
}

#[test]
fn drifted_dep_fails_build_and_check_naming_the_dep() {
  let app = app_with_togi_dep("drifted-dep");
  let (status, _stdout, stderr) = run_togi(&app, "build", ".");
  assert_eq!(status, 0, "first build must pass: {stderr}");

  // The installed `.d.ts` drifts (same call, tweaked tag comment):
  // its bytes change, so the pin must no longer match.
  write(
    &app,
    "node_modules/dep-togi/dist/index.d.ts",
    &DEP_DTS.replace("double(x: Int)", "double(x: Int) "),
  );
  for verb in ["build", "check"] {
    let (status, _stdout, stderr) = run_togi(&app, verb, ".");
    assert_ne!(status, 0, "{verb} must fail on a drifted dep");
    assert!(
      stderr.contains("togi.lock") && stderr.contains("dep-togi"),
      "{verb} must name the drifted dep and the lockfile:\n{stderr}"
    );
  }
  let _ = fs::remove_dir_all(&app);
}

#[test]
fn tampered_lockfile_hash_fails_build_naming_the_dep() {
  let app = app_with_togi_dep("tampered");
  let (status, _stdout, stderr) = run_togi(&app, "build", ".");
  assert_eq!(status, 0, "first build must pass: {stderr}");

  let lock = app.join("togi.lock");
  let text = fs::read_to_string(&lock).unwrap();
  let hash_at = text.find("\"sha256\": \"").unwrap() + "\"sha256\": \"".len();
  let mut tampered = text.clone();
  tampered.replace_range(
    hash_at ..= hash_at,
    if text.as_bytes()[hash_at] == b'0' {
      "1"
    } else {
      "0"
    },
  );
  fs::write(&lock, &tampered).unwrap();

  let (status, _stdout, stderr) = run_togi(&app, "build", ".");
  assert_ne!(status, 0, "build must fail on a tampered lockfile");
  assert!(
    stderr.contains("togi.lock") && stderr.contains("dep-togi"),
    "stderr must name the drifted dep and the lockfile:\n{stderr}"
  );
  let _ = fs::remove_dir_all(&app);
}

#[test]
fn single_file_check_ignores_pins_outside_its_closure() {
  let app = app_with_togi_dep("single-file-subset");
  let (status, _stdout, stderr) = run_togi(&app, "build", ".");
  assert_eq!(status, 0, "first build must pass: {stderr}");
  assert!(
    app.join("togi.lock").is_file(),
    "full build must record the @togi dep pin"
  );

  // A file that does not import the pinned dep checks clean inside
  // the locked package: pins outside this invocation's resolved set
  // are neither required nor treated as removed.
  write(&app, "src/other.tg", "console.log(1)\n");
  let (status, _stdout, stderr) = run_togi(&app, "check", "src/other.tg");
  assert_eq!(
    status, 0,
    "single-file check must ignore pins it did not resolve: {stderr}"
  );
  let (status, _stdout, stderr) = run_togi(&app, "build", "src/other.tg");
  assert_eq!(
    status, 0,
    "single-file build must ignore pins it did not resolve: {stderr}"
  );

  // Drift in a dependency the invocation does resolve still fails,
  // naming it.
  write(
    &app,
    "node_modules/dep-togi/dist/index.d.ts",
    &DEP_DTS.replace("double(x: Int)", "double(x: Int) "),
  );
  let (status, _stdout, stderr) = run_togi(&app, "check", "src/main.tg");
  assert_ne!(
    status, 0,
    "resolved dep drift must fail a single-file check"
  );
  assert!(
    stderr.contains("togi.lock") && stderr.contains("dep-togi"),
    "drifted resolved dep must be named with the lockfile:\n{stderr}"
  );
  // The file resolving nothing still passes against the same lock.
  let (status, _stdout, stderr) = run_togi(&app, "check", "src/other.tg");
  assert_eq!(
    status, 0,
    "a file resolving no @togi deps still passes: {stderr}"
  );
  let _ = fs::remove_dir_all(&app);
}

const SUB_DTS: &str = "/** @togi-interface 1 */\n\n\
  /** @togi fn triple(x: Int) -> Int */\n\
  export function triple(x: number): number;\n";

/// An app whose `@togi` dep exposes two entrypoints: the root and
/// `./sub`, imported by separate files.
fn app_with_two_entrypoint_dep(name: &str) -> PathBuf {
  let app = root(name);
  write(&app, "package.json", "{\n  \"name\": \"app\"\n}\n");
  write(
    &app,
    "node_modules/dep-togi/package.json",
    "{\n  \"name\": \"dep-togi\",\n  \"version\": \"1.2.3\",\n  \"exports\": {\n    \".\": {\n      \"types\": \"./dist/index.d.ts\",\n      \"import\": \"./dist/index.js\"\n    },\n    \"./sub\": {\n      \"types\": \"./dist/sub.d.ts\",\n      \"import\": \"./dist/sub.js\"\n    }\n  }\n}\n",
  );
  write(&app, "node_modules/dep-togi/dist/index.d.ts", DEP_DTS);
  write(
    &app,
    "node_modules/dep-togi/dist/index.js",
    "export function double(x) { return x * 2; }\n",
  );
  write(&app, "node_modules/dep-togi/dist/sub.d.ts", SUB_DTS);
  write(
    &app,
    "node_modules/dep-togi/dist/sub.js",
    "export function triple(x) { return x * 3; }\n",
  );
  write(
    &app,
    "src/main.tg",
    "import { double } from 'dep-togi'\n\nconsole.log(double(21))\n",
  );
  write(
    &app,
    "src/subuser.tg",
    "import { triple } from 'dep-togi/sub'\n\nconsole.log(triple(7))\n",
  );
  app
}

#[test]
fn root_only_check_after_full_build_passes_and_sub_drift_names_entrypoint() {
  let app = app_with_two_entrypoint_dep("two-entrypoints");
  let (status, _stdout, stderr) = run_togi(&app, "build", ".");
  assert_eq!(status, 0, "first full build must pass: {stderr}");
  let text = fs::read_to_string(app.join("togi.lock")).unwrap();
  assert!(text.contains("\"version\": 2"), "v2 lock written:\n{text}");
  assert!(
    text.contains("\".\"") && text.contains("\"./sub\""),
    "both entrypoints pinned per-entrypoint:\n{text}"
  );

  // Regression (HIGH-1): a root-only check after a root+sub build
  // must not false-drift — subset semantics are per entrypoint.
  let (status, _stdout, stderr) = run_togi(&app, "check", "src/main.tg");
  assert_eq!(
    status, 0,
    "root-only check must pass against a root+sub lock: {stderr}"
  );
  let (status, _stdout, stderr) = run_togi(&app, "check", "src/subuser.tg");
  assert_eq!(status, 0, "sub-only check must pass: {stderr}");

  // Drift confined to the sub entrypoint: root-only checks still
  // pass, while resolving the sub entrypoint fails naming dep+entry.
  write(
    &app,
    "node_modules/dep-togi/dist/sub.d.ts",
    &SUB_DTS.replace("triple(x: Int)", "triple(x: Int) "),
  );
  let (status, _stdout, stderr) = run_togi(&app, "check", "src/main.tg");
  assert_eq!(
    status, 0,
    "root-only check ignores sub-entrypoint drift: {stderr}"
  );
  let (status, _stdout, stderr) = run_togi(&app, "check", "src/subuser.tg");
  assert_ne!(status, 0, "tampered sub entrypoint must fail");
  assert!(
    stderr.contains("togi.lock") && stderr.contains("dep-togi") && stderr.contains("./sub"),
    "drift must name lockfile, dep and entrypoint:\n{stderr}"
  );
  let _ = fs::remove_dir_all(&app);
}

#[test]
fn v1_lock_is_rejected_with_upgrade_message_then_deleting_repins_v2() {
  let app = app_with_togi_dep("v1-upgrade");
  let (status, _stdout, stderr) = run_togi(&app, "build", ".");
  assert_eq!(status, 0, "first build must pass: {stderr}");

  // A version-1 lock (one aggregate `sha256` per dependency) is
  // drift-with-upgrade-message: exit 2 naming the versions and the
  // delete-and-rebuild remedy, not a silent pass or a rewrite.
  let v1 = "{\n  \"version\": 1,\n  \"dependencies\": {\n    \"dep-togi\": {\n      \"version\": \"1.2.3\",\n      \"sha256\": \"0000000000000000000000000000000000000000000000000000000000000000\"\n    }\n  }\n}\n";
  fs::write(app.join("togi.lock"), v1).unwrap();
  let (status, _stdout, stderr) = run_togi(&app, "check", ".");
  assert_ne!(status, 0, "v1 lock must not verify clean");
  assert!(
    stderr.contains("version 1")
      && stderr.contains("version 2")
      && stderr.contains("delete togi.lock"),
    "v1 rejection must carry the upgrade message:\n{stderr}"
  );
  assert_eq!(
    fs::read_to_string(app.join("togi.lock")).unwrap(),
    v1,
    "rejected v1 lock left byte-identical"
  );

  // The documented remedy: delete and rebuild re-pins as v2.
  fs::remove_file(app.join("togi.lock")).unwrap();
  let (status, _stdout, stderr) = run_togi(&app, "build", ".");
  assert_eq!(status, 0, "rebuild after deleting v1 lock passes: {stderr}");
  let text = fs::read_to_string(app.join("togi.lock")).unwrap();
  assert!(text.contains("\"version\": 2"), "re-pinned as v2:\n{text}");
  let _ = fs::remove_dir_all(&app);
}

#[test]
fn plain_non_togi_dep_writes_no_lockfile() {
  let app = root("plain");
  write(&app, "package.json", "{\n  \"name\": \"app\"\n}\n");
  write(
    &app,
    "node_modules/plain/package.json",
    "{\n  \"name\": \"plain\",\n  \"version\": \"9.9.9\",\n  \"types\": \"./index.d.ts\",\n  \"import\": \"./index.js\"\n}\n",
  );
  write(
    &app,
    "node_modules/plain/index.d.ts",
    "export function inc(x: number): number;\n",
  );
  write(
    &app,
    "node_modules/plain/index.js",
    "export function inc(x) { return x + 1; }\n",
  );
  write(
    &app,
    "src/main.tg",
    "import { inc } from 'plain'\n\nconsole.log(inc(41))\n",
  );
  let (status, _stdout, stderr) = run_togi(&app, "build", ".");
  assert_eq!(status, 0, "build must pass: {stderr}");
  assert!(
    !app.join("togi.lock").exists(),
    "a plain .d.ts dep is not a @togi input and pins nothing"
  );
  let _ = fs::remove_dir_all(&app);
}

#[test]
fn single_file_check_with_intact_locked_dep_passes() {
  let app = app_with_togi_dep("single-file-intact");
  let (status, _stdout, stderr) = run_togi(&app, "build", ".");
  assert_eq!(status, 0, "first build must pass: {stderr}");
  // Regression (Fix-S9F behaviour preserved): a single-file check
  // that imports the pinned dep, intact, passes.
  let (status, _stdout, stderr) = run_togi(&app, "check", "src/main.tg");
  assert_eq!(
    status, 0,
    "single-file check with intact dep must pass: {stderr}"
  );
  let _ = fs::remove_dir_all(&app);
}

#[test]
fn deleted_dts_for_imported_locked_dep_drifts_but_unimported_file_passes() {
  let app = app_with_togi_dep("deleted-dts");
  let (status, _stdout, stderr) = run_togi(&app, "build", ".");
  assert_eq!(status, 0, "first build must pass: {stderr}");
  assert!(app.join("togi.lock").is_file(), "lock written: {stderr}");

  fs::remove_file(app.join("node_modules/dep-togi/dist/index.d.ts")).unwrap();
  for verb in ["check", "build"] {
    let (status, _stdout, stderr) = run_togi(&app, verb, "src/main.tg");
    assert_eq!(
      status, 2,
      "{verb} of a file importing the locked dep must exit 2 when its .d.ts is deleted:\n{stderr}"
    );
    assert!(
      stderr.contains("togi.lock") && stderr.contains("dep-togi") && stderr.contains("`.`"),
      "{verb} drift must name lockfile, dep and entrypoint:\n{stderr}"
    );
  }
  // Subset semantics preserved: a file that does not import the
  // dep still passes against the same lock.
  write(&app, "src/other.tg", "console.log(1)\n");
  let (status, _stdout, stderr) = run_togi(&app, "check", "src/other.tg");
  assert_eq!(
    status, 0,
    "a file not importing the broken dep must still pass: {stderr}"
  );
  let _ = fs::remove_dir_all(&app);
}

#[test]
fn untagged_replacement_dts_for_imported_locked_dep_drifts() {
  let app = app_with_togi_dep("untagged-replacement");
  let (status, _stdout, stderr) = run_togi(&app, "build", ".");
  assert_eq!(status, 0, "first build must pass: {stderr}");
  assert!(app.join("togi.lock").is_file(), "lock written: {stderr}");

  // Replace the @togi .d.ts with plain TS declarations carrying
  // no @togi header/tags: it resolves, but no longer yields a
  // @togi input, so the pin must drift.
  write(
    &app,
    "node_modules/dep-togi/dist/index.d.ts",
    "export function double(x: number): number;\n",
  );
  for verb in ["check", "build"] {
    let (status, _stdout, stderr) = run_togi(&app, verb, "src/main.tg");
    assert_eq!(
      status, 2,
      "{verb} must exit 2 when the locked dep's .d.ts loses its @togi tags:\n{stderr}"
    );
    assert!(
      stderr.contains("togi.lock") && stderr.contains("dep-togi") && stderr.contains("`.`"),
      "{verb} drift must name lockfile, dep and entrypoint:\n{stderr}"
    );
  }
  let _ = fs::remove_dir_all(&app);
}

#[test]
fn build_pins_togi_dep_when_exports_names_only_js_entry() {
  let cases = [
    (
      "js-sibling",
      "{\n  \"name\": \"dep-togi\",\n  \"version\": \"1.2.3\",\n  \"exports\": {\n    \".\": {\n      \"import\": \"./dist/index.js\"\n    }\n  }\n}\n",
      "node_modules/dep-togi/dist/index.js",
      "node_modules/dep-togi/dist/index.d.ts",
    ),
    (
      "mjs-sibling",
      "{\n  \"name\": \"dep-togi\",\n  \"version\": \"1.2.3\",\n  \"exports\": {\n    \".\": {\n      \"import\": \"./dist/index.mjs\"\n    }\n  }\n}\n",
      "node_modules/dep-togi/dist/index.mjs",
      "node_modules/dep-togi/dist/index.d.mts",
    ),
    (
      "top-level-types",
      "{\n  \"name\": \"dep-togi\",\n  \"version\": \"1.2.3\",\n  \"types\": \"./types/index.d.ts\",\n  \"exports\": \"./dist/index.js\"\n}\n",
      "node_modules/dep-togi/dist/index.js",
      "node_modules/dep-togi/types/index.d.ts",
    ),
  ];

  for (name, pkg_json, js_rel, dts_rel) in cases {
    let app = root(name);
    write(&app, "package.json", "{\n  \"name\": \"app\"\n}\n");
    write(&app, "node_modules/dep-togi/package.json", pkg_json);
    write(&app, dts_rel, DEP_DTS);
    write(
      &app,
      js_rel,
      "export function double(x) { return x * 2; }\n",
    );
    write(
      &app,
      "src/main.tg",
      "import { double } from 'dep-togi'\n\nconsole.log(double(21))\n",
    );

    let (status, _stdout, stderr) = run_togi(&app, "build", ".");
    assert_eq!(status, 0, "{name}: build must pass: {stderr}");
    let lock = app.join("togi.lock");
    let text = fs::read_to_string(&lock).unwrap_or_else(|_| {
      panic!("{name}: togi.lock must be written beside package.json: {stderr}")
    });
    assert!(
      text.contains("\"dep-togi\"") && text.contains("\"version\": \"1.2.3\""),
      "{name}: lock must pin dep-togi:\n{text}"
    );
    let _ = fs::remove_dir_all(&app);
  }
}

/// An app importing `dep-togi/ab-cd` from a dep whose manifest is
/// `pkg_json` and which carries two byte-identical `@togi`
/// declarations, `a-a.d.ts` and `b-ab-c.d.ts`. Which one the
/// compiler reads is observable only through which file the lock
/// pins: tampering the read file must drift, tampering the other
/// must not.
fn app_with_ambiguous_dep(name: &str, pkg_json: &str) -> PathBuf {
  let app = root(name);
  write(&app, "package.json", "{\n  \"name\": \"app\"\n}\n");
  write(&app, "node_modules/dep-togi/package.json", pkg_json);
  write(&app, "node_modules/dep-togi/a-a.d.ts", DEP_DTS);
  write(&app, "node_modules/dep-togi/b-ab-c.d.ts", DEP_DTS);
  write(&app, "node_modules/dep-togi/dead.d.ts", DEP_DTS);
  write(
    &app,
    "src/main.tg",
    "import { double } from 'dep-togi/ab-cd'\n\nlet y: Int = double(21)\nconsole.log(y)\n",
  );
  app
}

/// Build, then prove the lock pins `a-a.d.ts` (the file the compiler
/// resolves `ab-cd` to for both manifests below): changing it drifts
/// naming dep + entrypoint, changing `b-ab-c.d.ts` does not drift.
fn assert_lock_pins_a_a(app: &Path) {
  let (status, _stdout, stderr) = run_togi(app, "build", ".");
  assert_eq!(status, 0, "first build must pass: {stderr}");
  assert!(
    app.join("togi.lock").is_file(),
    "lock must be written: {stderr}"
  );

  let compiler_file = app.join("node_modules/dep-togi/a-a.d.ts");
  write(
    app,
    "node_modules/dep-togi/a-a.d.ts",
    &format!("{DEP_DTS} "),
  );
  let (status, _stdout, stderr) = run_togi(app, "check", ".");
  assert_eq!(status, 2, "changing the compiler-read .d.ts must drift");
  assert!(
    stderr.contains("togi.lock") && stderr.contains("dep-togi") && stderr.contains("./ab-cd"),
    "drift must name lockfile, dep and entrypoint:\n{stderr}"
  );
  fs::write(&compiler_file, DEP_DTS).unwrap();

  write(
    app,
    "node_modules/dep-togi/b-ab-c.d.ts",
    &format!("{DEP_DTS} "),
  );
  let (status, _stdout, stderr) = run_togi(app, "check", ".");
  assert_eq!(
    status, 0,
    "changing a .d.ts the compiler never reads must not drift: {stderr}"
  );
  write(app, "node_modules/dep-togi/b-ab-c.d.ts", DEP_DTS);
  let (status, _stdout, stderr) = run_togi(app, "check", ".");
  assert_eq!(status, 0, "restored inputs must pass: {stderr}");
}

#[test]
fn lock_pins_dts_the_compiler_reads_on_exports_score_tie() {
  // Both patterns match `./ab-cd` with `*` at the same offset. The
  // compiler breaks the tie by key length (`./*b-cd`, capture `a` →
  // `a-a.d.ts`); a lexicographic tiebreak would pick `./*d`
  // (capture `ab-c` → `b-ab-c.d.ts`) instead.
  let app = app_with_ambiguous_dep(
    "score-tie",
    "{\n  \"name\": \"dep-togi\",\n  \"version\": \"1.2.3\",\n  \"exports\": {\n    \
     \"./*b-cd\": { \"types\": \"./a-*.d.ts\" },\n    \
     \"./*d\": { \"types\": \"./b-*.d.ts\" }\n  }\n}\n",
  );
  assert_lock_pins_a_a(&app);
  let _ = fs::remove_dir_all(&app);
}

#[test]
fn lock_pins_dts_the_compiler_reads_with_duplicate_manifest_keys() {
  // Duplicate keys keep the last value (both parsers), and the
  // surviving `exports` value is the score-tie manifest above, so
  // the compiler still reads `a-a.d.ts` and the lock must pin it:
  // the discarded first `exports` (`dead.d.ts`) and the duplicated
  // `types` play no part.
  let app = app_with_ambiguous_dep(
    "dup-keys",
    "{\n  \"name\": \"dep-togi\",\n  \"version\": \"1.2.3\",\n  \
     \"types\": \"./dead.d.ts\",\n  \"types\": \"./b-ab-c.d.ts\",\n  \
     \"exports\": { \"./ab-cd\": \"./dead.d.ts\" },\n  \
     \"exports\": {\n    \
     \"./*b-cd\": { \"types\": \"./a-*.d.ts\" },\n    \
     \"./*d\": { \"types\": \"./b-*.d.ts\" }\n  }\n}\n",
  );
  assert_lock_pins_a_a(&app);
  let _ = fs::remove_dir_all(&app);
}
