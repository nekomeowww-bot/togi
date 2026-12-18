//! `togi check` end-to-end: diagnostics-only checking of a single file
//! (its relative imports included), exit codes, and the `--types` dump.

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
  let dir = env::temp_dir().join(format!("togi-cli-check-{name}-{}", std::process::id()));
  let _ = fs::remove_dir_all(&dir);
  fs::create_dir_all(&dir).unwrap();
  dir
}

fn write(root: &Path, rel: &str, text: &str) {
  let path = root.join(rel);
  fs::create_dir_all(path.parent().unwrap()).unwrap();
  fs::write(path, text).unwrap();
}

fn run(dir: &Path, args: &[&str]) -> (i32, String, String) {
  let mut command = Command::new(bin());
  command.arg("check");
  for arg in args {
    if *arg == "--types" {
      command.arg(arg);
    } else {
      command.arg(dir.join(arg));
    }
  }
  let output = command.output().unwrap();
  (
    output.status.code().unwrap_or(-1),
    String::from_utf8_lossy(&output.stdout).into_owned(),
    String::from_utf8_lossy(&output.stderr).into_owned(),
  )
}

#[test]
fn check_clean_file_passes() {
  let dir = root("clean");
  write(
    &dir,
    "main.tg",
    "fn add(a: Int, b: Int) -> Int = a + b\n\nconsole.log(add(20, 22))\n",
  );
  let (status, stdout, stderr) = run(&dir, &["main.tg"]);
  assert_eq!(status, 0, "clean check must pass: {stdout}\n{stderr}");
  assert!(stdout.is_empty(), "no --types, no stdout: {stdout}");
  assert!(stderr.is_empty(), "no diagnostics: {stderr}");
}

#[test]
fn check_reports_type_mismatch() {
  let dir = root("mismatch");
  write(
    &dir,
    "main.tg",
    "fn add(a: Int, b: Int) -> String = a + b\n",
  );
  let (status, _stdout, stderr) = run(&dir, &["main.tg"]);
  assert_eq!(status, 1, "a type mismatch must exit 1: {stderr}");
  assert!(
    stderr.contains("togi/type-mismatch: expected String, found Int"),
    "stderr must name the mismatch: {stderr}"
  );
}

#[test]
fn check_reports_missing_annotation() {
  let dir = root("missing");
  write(
    &dir,
    "main.tg",
    "export fn greet(name: String) = 'hi {name}'\n",
  );
  let (status, _stdout, stderr) = run(&dir, &["main.tg"]);
  assert_eq!(status, 1, "a missing return type must exit 1: {stderr}");
  assert!(
    stderr.contains("togi/missing-return-type"),
    "stderr must name the missing return type: {stderr}"
  );
}

#[test]
fn check_types_dumps_signatures_and_bindings() {
  let dir = root("types");
  write(
    &dir,
    "main.tg",
    "fn double(x: Int) = x * 2\n\nlet y: Int = double(21)\n",
  );
  let (status, stdout, stderr) = run(&dir, &["main.tg", "--types"]);
  assert_eq!(status, 0, "clean check must pass: {stdout}\n{stderr}");
  assert!(
    stdout.contains("fn double(x: Int) -> Int"),
    "dump: {stdout}"
  );
  assert!(stdout.contains("let y: Int"), "dump: {stdout}");
}

#[test]
fn check_unreachable_arm_warns_but_passes() {
  let dir = root("unreachable");
  write(
    &dir,
    "main.tg",
    "fn describe(flag: Bool) -> String = match flag {\n  true => 'on'\n  false => 'off'\n  _ => 'other'\n}\n\nconsole.log(describe(true))\n",
  );
  let (status, _stdout, stderr) = run(&dir, &["main.tg"]);
  assert_eq!(status, 0, "a warning must not fail check: {stderr}");
  assert!(
    stderr.contains("togi/unreachable-arm"),
    "stderr must name the unreachable arm: {stderr}"
  );
}

#[test]
fn check_non_exhaustive_match_fails() {
  let dir = root("nonexhaustive");
  write(
    &dir,
    "main.tg",
    "enum Shape {\n  Circle { radius: Number },\n  Empty,\n}\n\nfn area(shape: Shape) -> Number = match shape {\n  Circle { radius } => radius\n}\n",
  );
  let (status, _stdout, stderr) = run(&dir, &["main.tg"]);
  assert_eq!(status, 1, "a non-exhaustive match must exit 1: {stderr}");
  assert!(
    stderr.contains("togi/non-exhaustive-match: non-exhaustive match: missing `Empty`"),
    "stderr must name the missing pattern: {stderr}"
  );
}

#[test]
fn check_single_file_sees_imported_modules() {
  let dir = root("imports");
  write(
    &dir,
    "math.tg",
    "export fn add(a: Int, b: Int) -> Int = a + b\n",
  );
  write(
    &dir,
    "main.tg",
    "import { add } from './math.tg'\n\nlet total: String = add(1, 2)\n",
  );
  let (status, _stdout, stderr) = run(&dir, &["main.tg"]);
  assert_eq!(
    status, 1,
    "the imported call mismatch must exit 1: {stderr}"
  );
  assert!(
    stderr.contains("togi/type-mismatch: expected String, found Int"),
    "stderr must name the mismatch through the import: {stderr}"
  );
}
