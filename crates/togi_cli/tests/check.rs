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
fn check_math_max_ok_and_bad_argument() {
  let dir = root("ext-math");
  write(
    &dir,
    "main.tg",
    "fn best() -> Number = Math.max(1, 2)\n\nconsole.log(best())\n",
  );
  let (status, _stdout, stderr) = run(&dir, &["main.tg"]);
  assert_eq!(
    status, 0,
    "Math.max(1, 2) must pass shadow checking: {stderr}"
  );

  write(&dir, "bad.tg", "fn best() -> Number = Math.max('bad')\n");
  let (status, _stdout, stderr) = run(&dir, &["bad.tg"]);
  assert_eq!(
    status, 1,
    "Math.max('bad') must fail shadow checking: {stderr}"
  );
  assert!(
    stderr.contains("togi/extern-type-error"),
    "stderr must name the extern error: {stderr}"
  );
  assert!(
    stderr.contains("Math.max('bad')"),
    "the diagnostic frame must show the offending call: {stderr}"
  );
}

#[test]
fn check_new_url_ok_and_bad_argument() {
  let dir = root("ext-url");
  write(
    &dir,
    "main.tg",
    "let home = new URL('https://example.com')\nconsole.log(home)\n",
  );
  let (status, _stdout, stderr) = run(&dir, &["main.tg"]);
  assert_eq!(
    status, 0,
    "new URL(string) must pass shadow checking: {stderr}"
  );

  write(&dir, "bad.tg", "let home = new URL(123)\n");
  let (status, _stdout, stderr) = run(&dir, &["bad.tg"]);
  assert_eq!(
    status, 1,
    "new URL(123) must fail shadow checking: {stderr}"
  );
  assert!(
    stderr.contains("togi/extern-type-error"),
    "stderr must name the extern error: {stderr}"
  );
  assert!(
    stderr.contains("new URL(123)"),
    "the diagnostic frame must show the offending call: {stderr}"
  );
}

#[test]
fn check_installed_fake_fs_overload_ok_and_bad() {
  let dir = root("ext-fakefs");
  write(
    &dir,
    "node_modules/fake-fs/index.d.ts",
    "export declare function readFile(path: string, encoding: 'utf8'): Promise<string>;\n\
     export declare function readFile(path: string, options: { encoding: 'utf8' }): Promise<string>;\n\
     export declare function readFile(path: string): Promise<Uint8Array>;\n",
  );
  write(
    &dir,
    "main.tg",
    "import { readFile } from 'fake-fs'\n\nfn load() = readFile('a.txt', 'utf8').await\n",
  );
  let (status, _stdout, stderr) = run(&dir, &["main.tg"]);
  assert_eq!(
    status, 0,
    "readFile('a.txt', 'utf8') must pass shadow checking: {stderr}"
  );

  write(
    &dir,
    "bad.tg",
    "import { readFile } from 'fake-fs'\n\nfn load() = readFile(123, true).await\n",
  );
  let (status, _stdout, stderr) = run(&dir, &["bad.tg"]);
  assert_eq!(
    status, 1,
    "readFile(123, true) must fail shadow checking: {stderr}"
  );
  assert!(
    stderr.contains("togi/extern-type-error"),
    "stderr must name the extern error: {stderr}"
  );
  assert!(
    stderr.contains("readFile(123, true)"),
    "the diagnostic frame must show the offending call: {stderr}"
  );
}

#[test]
fn check_uninstalled_package_is_not_an_error() {
  let dir = root("ext-uninstalled");
  write(
    &dir,
    "main.tg",
    "import { z } from 'zod'\n\nlet schema = z.string()\nconsole.log(schema)\n",
  );
  let (status, _stdout, stderr) = run(&dir, &["main.tg"]);
  assert_eq!(
    status, 0,
    "an uninstalled package must not produce TS2307 noise: {stderr}"
  );
  assert!(!stderr.contains("TS2307"), "no TS2307 expected: {stderr}");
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
