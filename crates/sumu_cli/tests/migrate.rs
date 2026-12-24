//! Integration tests for `sumu migrate <ast-grep-rule.yaml>`
//! failure modes against the built binary: a rule that cannot
//! compile or cannot rewrite must exit 2 with a named message,
//! never exit 0 silently.

use std::{
  fs,
  path::{Path, PathBuf},
  process::Command,
};

fn sumu() -> Command {
  Command::new(env!("CARGO_BIN_EXE_sumu"))
}

fn temp_dir(tag: &str) -> PathBuf {
  let dir = std::env::temp_dir().join(format!(
    "sumu-migrate-cli-test-{tag}-{}",
    std::process::id()
  ));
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

fn combined(output: &std::process::Output) -> String {
  format!(
    "{}{}",
    String::from_utf8_lossy(&output.stdout),
    String::from_utf8_lossy(&output.stderr)
  )
}

#[test]
fn migrate_bad_pattern_exits_2() {
  let dir = temp_dir("bad-pattern");
  let rule_file = dir.join("bad.yaml");
  write(
    &rule_file,
    "id: bad\nmessage: \"bad\"\nrule:\n  pattern: \"if (((\"\nfix: foo()\n",
  );
  let file = dir.join("main.tg");
  write(&file, "fn f() = 1\n");
  let output = sumu()
    .args([
      "migrate",
      &rule_file.to_string_lossy(),
      &file.to_string_lossy(),
    ])
    .output()
    .expect("run sumu migrate");
  assert_eq!(output.status.code(), Some(2), "{output:?}");
  let text = combined(&output);
  assert!(text.contains("does not parse"), "{text}");
  assert_eq!(
    fs::read_to_string(&file).expect("read back"),
    "fn f() = 1\n"
  );
  let _ = fs::remove_dir_all(&dir);
}

#[test]
fn migrate_missing_fix_exits_2_naming_fix() {
  let dir = temp_dir("missing-fix");
  let rule_file = dir.join("diagnose-only.yaml");
  write(
    &rule_file,
    "id: no-foo\nmessage: \"no foo\"\nrule:\n  pattern: foo($X)\n",
  );
  let file = dir.join("main.tg");
  write(&file, "fn f() = foo(1)\n");
  let output = sumu()
    .args([
      "migrate",
      &rule_file.to_string_lossy(),
      &file.to_string_lossy(),
    ])
    .output()
    .expect("run sumu migrate");
  assert_eq!(output.status.code(), Some(2), "{output:?}");
  let text = combined(&output);
  assert!(text.contains("missing a `fix:`"), "{text}");
  assert_eq!(
    fs::read_to_string(&file).expect("read back"),
    "fn f() = foo(1)\n"
  );
  let _ = fs::remove_dir_all(&dir);
}

#[test]
fn migrate_yaml_syntax_error_reports_line_1() {
  let dir = temp_dir("yaml-line-1");
  let rule_file = dir.join("broken.yaml");
  write(&rule_file, "id: [unclosed\n");
  let file = dir.join("main.tg");
  write(&file, "fn f() = 1\n");
  let output = sumu()
    .args([
      "migrate",
      &rule_file.to_string_lossy(),
      &file.to_string_lossy(),
    ])
    .output()
    .expect("run sumu migrate");
  assert_eq!(output.status.code(), Some(2), "{output:?}");
  let text = combined(&output);
  assert!(text.contains("line 1"), "{text}");
  assert!(!text.contains("language: Togi"), "{text}");
  let _ = fs::remove_dir_all(&dir);
}

#[test]
fn migrate_jsx_pattern_rewrites_tgx_file() {
  let dir = temp_dir("jsx-tgx");
  let rule_file = dir.join("rename-box.yaml");
  write(
    &rule_file,
    "id: rename-box\nmessage: \"rename\"\nrule:\n  pattern: <OldBox>$X</OldBox>\nfix: <NewBox>$X</NewBox>\n",
  );
  let file = dir.join("main.tgx");
  write(&file, "let el = <OldBox>hi</OldBox>\n");
  let applied = sumu()
    .args([
      "migrate",
      &rule_file.to_string_lossy(),
      &file.to_string_lossy(),
    ])
    .output()
    .expect("run sumu migrate");
  assert_eq!(applied.status.code(), Some(0), "{applied:?}");
  assert_eq!(
    fs::read_to_string(&file).expect("read back"),
    "let el = <NewBox>hi</NewBox>\n"
  );
  let _ = fs::remove_dir_all(&dir);
}

#[test]
fn migrate_jsx_pattern_on_tg_file_exits_2() {
  let dir = temp_dir("jsx-on-tg");
  let rule_file = dir.join("rename-box.yaml");
  write(
    &rule_file,
    "id: rename-box\nmessage: \"rename\"\nrule:\n  pattern: <OldBox>$X</OldBox>\nfix: <NewBox>$X</NewBox>\n",
  );
  let file = dir.join("main.tg");
  write(&file, "fn f() = 1\n");
  let output = sumu()
    .args([
      "migrate",
      &rule_file.to_string_lossy(),
      &file.to_string_lossy(),
    ])
    .output()
    .expect("run sumu migrate");
  assert_eq!(output.status.code(), Some(2), "{output:?}");
  let text = combined(&output);
  assert!(text.contains("does not compile for .tg"), "{text}");
  let _ = fs::remove_dir_all(&dir);
}
