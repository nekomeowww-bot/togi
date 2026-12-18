//! Integration tests for `sumu lint` against the built binary.

use std::{
  fs,
  path::{Path, PathBuf},
  process::Command,
};

fn sumu() -> Command {
  Command::new(env!("CARGO_BIN_EXE_sumu"))
}

fn temp_dir(tag: &str) -> PathBuf {
  let dir = std::env::temp_dir().join(format!("sumu-lint-cli-test-{tag}-{}", std::process::id()));
  let _ = fs::remove_dir_all(&dir);
  fs::create_dir_all(&dir).expect("create temp dir");
  dir
}

fn write(path: &Path, text: &str) {
  if let Some(parent) = path.parent() {
    fs::create_dir_all(parent).expect("create parent");
  }
  fs::write(path, text).expect("write fixture");
}

#[test]
fn lint_json_reports_warning_with_location_and_rule() {
  let dir = temp_dir("json");
  let file = dir.join("bad.tg");
  write(&file, "fn bad_name() = 1\n");
  let output = sumu()
    .args(["lint", "--json"])
    .arg(&file)
    .output()
    .expect("run sumu lint");
  let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
  assert!(
    output.status.success(),
    "status {:?} stderr {}",
    output.status,
    String::from_utf8_lossy(&output.stderr)
  );
  assert!(stdout.starts_with('['), "{stdout}");
  assert!(stdout.contains("\"code\":\"sumu/naming\""), "{stdout}");
  assert!(stdout.contains("\"severity\":\"warning\""), "{stdout}");
  assert!(stdout.contains("\"line\":1"), "{stdout}");
  assert!(stdout.contains("\"column\":4"), "{stdout}");
  assert!(stdout.contains("bad_name"), "{stdout}");
  let _ = fs::remove_dir_all(&dir);
}

#[test]
fn lint_json_is_empty_array_for_clean_files() {
  let dir = temp_dir("json-clean");
  let file = dir.join("good.tg");
  write(&file, "fn goodName() = 1\n");
  let output = sumu()
    .args(["lint", "--json", "--deny-warnings"])
    .arg(&file)
    .output()
    .expect("run sumu lint");
  assert!(output.status.success(), "{output:?}");
  assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "[]");
  let _ = fs::remove_dir_all(&dir);
}

#[test]
fn lint_denies_warnings_and_reports_architecture_errors() {
  let dir = temp_dir("deny");
  let domain = dir.join("src/domain/main.tg");
  write(
    &dir.join("package.json"),
    r#"{"togi":{"rules":[{"files":"src/domain/**","denyImports":["react"],"denyEffects":["Js"]}]}}"#,
  );
  write(
    &domain,
    "import React from 'react'\nfn fetchIt() -> String with Js = React\n",
  );

  let denied = sumu()
    .args(["lint", "--json", "--deny-warnings"])
    .arg(&domain)
    .output()
    .expect("run sumu lint");
  let stdout = String::from_utf8_lossy(&denied.stdout).into_owned();
  assert_eq!(denied.status.code(), Some(1), "{stdout}");
  assert!(stdout.contains("sumu/architecture"), "{stdout}");
  assert!(stdout.contains("\"severity\":\"error\""), "{stdout}");

  // Errors fail the run even without --deny-warnings.
  let plain = sumu()
    .args(["lint"])
    .arg(&domain)
    .output()
    .expect("run sumu lint");
  assert_eq!(plain.status.code(), Some(1));
  let human = String::from_utf8_lossy(&plain.stdout).into_owned();
  assert!(human.contains("sumu/architecture"), "{human}");
  assert!(human.contains("main.tg:1:"), "{human}");
  let _ = fs::remove_dir_all(&dir);
}

#[test]
fn lint_walks_directories_and_usage_errors_exit_2() {
  let dir = temp_dir("walk");
  write(&dir.join("sub/good.tg"), "fn goodName() = 1\n");
  write(&dir.join("sub/bad.tg"), "fn bad_name() = 1\n");

  let walked = sumu()
    .args(["lint", "--deny-warnings"])
    .arg(&dir)
    .output()
    .expect("run sumu lint");
  assert_eq!(walked.status.code(), Some(1));
  let stdout = String::from_utf8_lossy(&walked.stdout).into_owned();
  assert!(stdout.contains("bad_name"), "{stdout}");
  assert!(!stdout.contains("goodName"), "{stdout}");

  let unknown = sumu()
    .args(["lint", "--nope"])
    .arg(&dir)
    .output()
    .expect("run sumu lint");
  assert_eq!(unknown.status.code(), Some(2));

  let no_files = sumu().args(["lint"]).output().expect("run sumu lint");
  assert_eq!(no_files.status.code(), Some(2));
  let _ = fs::remove_dir_all(&dir);
}
