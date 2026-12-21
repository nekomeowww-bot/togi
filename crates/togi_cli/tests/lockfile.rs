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
