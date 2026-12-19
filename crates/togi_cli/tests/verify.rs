//! `togi verify <path> [--only <prefix>] [--json]` (ADR-0029):
//! prints a verification receipt for `#[requires]`/`#[ensures]`
//! contracts, exits 0 when clean, 1 on diagnostics, 2 on usage/IO
//! errors.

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
  let dir = env::temp_dir().join(format!("togi-cli-verify-{name}-{}", std::process::id()));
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
  let output = Command::new(bin())
    .current_dir(dir)
    .arg("verify")
    .args(args)
    .output()
    .unwrap();
  (
    output.status.code().unwrap_or(-1),
    String::from_utf8_lossy(&output.stdout).into_owned(),
    String::from_utf8_lossy(&output.stderr).into_owned(),
  )
}

const CONTRACTED: &str = "#[requires(valid: x > 0)]\n\
                          #[ensures(hit: result > x)]\n\
                          fn bump(x: Int) -> Int = x + 1\n\
                          #[requires(x > 0)]\n\
                          fn drop(x: Int) -> Int = x\n";

#[test]
fn verify_clean_contracts_print_receipt_and_exit_0() {
  let dir = root("clean");
  write(&dir, "main.tg", CONTRACTED);

  let (status, stdout, stderr) = run(&dir, &[dir.join("main.tg").to_str().unwrap()]);
  assert_eq!(status, 0, "clean contracts must verify: {stdout}\n{stderr}");
  assert!(stdout.contains("receipt"), "receipt heading: {stdout}");
  assert!(
    stdout.contains("verified") && stdout.contains("runtime-guarded"),
    "receipt must report verified/runtime-guarded counts: {stdout}"
  );
  assert!(
    stdout.contains("(3 runtime-guarded"),
    "receipt must count 3 obligations: {stdout}"
  );
  assert!(
    stdout.contains("bump") && stdout.contains("requires"),
    "{stdout}"
  );
}

#[test]
fn verify_json_prints_structured_receipt() {
  let dir = root("json");
  write(&dir, "main.tg", CONTRACTED);

  let (status, stdout, stderr) = run(&dir, &[dir.join("main.tg").to_str().unwrap(), "--json"]);
  assert_eq!(status, 0, "clean contracts must verify: {stdout}\n{stderr}");
  for needle in [
    "\"obligations\"",
    "\"kind\":\"requires\"",
    "\"kind\":\"ensures\"",
    "\"function\":\"bump\"",
    "\"name\":\"valid\"",
    "\"status\":\"runtime-guarded\"",
    "\"runtime_guarded\":3",
    "\"errors\":0",
    "\"diagnostics\":0",
  ] {
    assert!(stdout.contains(needle), "missing {needle} in: {stdout}");
  }
}

#[test]
fn verify_only_filters_obligations() {
  let dir = root("only");
  write(&dir, "main.tg", CONTRACTED);

  let (status, stdout, stderr) = run(&dir, &[
    dir.join("main.tg").to_str().unwrap(),
    "--only",
    "bum",
    "--json",
  ]);
  assert_eq!(status, 0, "filtered verify must pass: {stdout}\n{stderr}");
  assert!(
    stdout.contains("\"function\":\"bump\"") && !stdout.contains("\"function\":\"drop\""),
    "only bump obligations may be listed: {stdout}"
  );
  assert!(stdout.contains("\"runtime_guarded\":2"), "{stdout}");
}

#[test]
fn verify_broken_contract_exits_1() {
  let dir = root("broken");
  write(&dir, "main.tg", "#[requires(x)]\nfn f(x: Int) -> Int = x\n");

  let (status, stdout, stderr) = run(&dir, &[dir.join("main.tg").to_str().unwrap()]);
  assert_eq!(
    status, 1,
    "a broken contract must exit 1: {stdout}\n{stderr}"
  );
  assert!(stdout.contains("receipt"), "{stdout}");
  assert!(
    stdout.contains("\"error\"") || stdout.contains("[error]"),
    "{stdout}"
  );
}

#[test]
fn verify_missing_file_exits_2() {
  let dir = root("missing");
  let (status, _stdout, stderr) = run(&dir, &[dir.join("nope.tg").to_str().unwrap()]);
  assert_eq!(status, 2, "a missing file is a usage/IO error: {stderr}");
}

#[test]
fn verify_package_directory() {
  let dir = root("package");
  write(&dir, "src/main.tg", CONTRACTED);

  let (status, stdout, stderr) = run(&dir, &[dir.to_str().unwrap()]);
  assert_eq!(status, 0, "package verify must pass: {stdout}\n{stderr}");
  assert!(stdout.contains("receipt"), "{stdout}");
}
