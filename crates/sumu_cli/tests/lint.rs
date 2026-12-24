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
  assert!(stdout.contains("\"related\":[]"), "{stdout}");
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
#[allow(
  clippy::too_many_lines,
  reason = "one table row per rule case keeps the cases readable"
)]
fn lint_reports_anti_slop_rules_and_honors_allow_with_reason() {
  // (source, rule code, expected present?) per anti-slop rule: a positive
  // trigger, a negative non-trigger, and an `#[allow(...)]` suppression.
  let cases: &[(&str, &str, bool)] = &[
    (
      "fn f(opt: Option<Int>) -> Int = opt.unwrap()\n",
      "sumu/no-unwrap",
      true,
    ),
    (
      "#[test]\nfn t(opt: Option<Int>) {\n  inspect(opt.unwrap(), '1')\n}\n",
      "sumu/no-unwrap",
      false,
    ),
    (
      "#[allow(sumu/no-unwrap, reason: 'fixture')]\nfn f(opt: Option<Int>) -> Int = opt.unwrap()\n",
      "sumu/no-unwrap",
      false,
    ),
    (
      "fn f() = JSON.parse('[]').try.unwrapOr(0)\n",
      "sumu/swallowed-error",
      true,
    ),
    (
      "fn f() = JSON.parse('[]').try\n",
      "sumu/swallowed-error",
      false,
    ),
    (
      "#[allow(sumu/swallowed-error, reason: 'fixture')]\nfn f() = JSON.parse('[]').try.unwrapOr(0)\n",
      "sumu/swallowed-error",
      false,
    ),
    (
      "fn f(shape) = match shape {\n  Circle(radius) => radius\n  _ => 0\n}\n",
      "sumu/wildcard-match",
      true,
    ),
    (
      "fn f(x) = match x {\n  0 => 'zero'\n  _ => 'other'\n}\n",
      "sumu/wildcard-match",
      false,
    ),
    (
      "#[allow('sumu/wildcard-match', reason: 'fixture')]\nfn f(shape) = match shape {\n  Circle(radius) => radius\n  _ => 0\n}\n",
      "sumu/wildcard-match",
      false,
    ),
    (
      "#[test]\nfn nothingChecked() {\n}\n",
      "sumu/empty-test",
      true,
    ),
    (
      "#[test]\nfn checked() {\n  inspect(1, '1')\n}\n",
      "sumu/empty-test",
      false,
    ),
    (
      "#[allow(sumu/empty-test, reason: 'fixture')]\n#[test]\nfn nothingChecked() {\n}\n",
      "sumu/empty-test",
      false,
    ),
    ("fn f(a) = a.x == a.x\n", "sumu/suspicious-op", true),
    ("fn f(a) = a.x == a.y\n", "sumu/suspicious-op", false),
    (
      "#[allow(sumu/suspicious-op, reason: 'fixture')]\nfn f(a) = a.x == a.x\n",
      "sumu/suspicious-op",
      false,
    ),
    (
      "fn f() = items.map(item => formatValue(item))\n",
      "sumu/redundant-closure",
      true,
    ),
    (
      "fn f() = items.map(item => formatValue(item.length))\n",
      "sumu/redundant-closure",
      false,
    ),
    (
      "#[allow(sumu/redundant-closure, reason: 'fixture')]\nfn f() = items.map(item => formatValue(item))\n",
      "sumu/redundant-closure",
      false,
    ),
    (
      "fn f() {\n  loadValue().try\n  1\n}\n",
      "sumu/unused-must-use",
      true,
    ),
    ("fn f() {\n  Ok(1)\n  1\n}\n", "sumu/unused-must-use", true),
    ("fn f() = loadValue().try\n", "sumu/unused-must-use", false),
    (
      "#[allow(sumu/unused-must-use, reason: 'side effect only')]\nfn f() {\n  loadValue().try\n  1\n}\n",
      "sumu/unused-must-use",
      false,
    ),
    (
      "#[allow(sumu/naming, reason: 'TODO')]\nfn bad_name() = 1\n",
      "sumu/placeholder-reason",
      true,
    ),
    (
      "#[allow(sumu/naming, reason: 'legacy JS API')]\nfn bad_name() = 1\n",
      "sumu/placeholder-reason",
      false,
    ),
  ];
  let dir = temp_dir("anti-slop");
  for (index, (source, code, expected_present)) in cases.iter().enumerate() {
    let file = dir.join(format!("case{index}.tg"));
    write(&file, source);
    let output = sumu()
      .args(["lint", "--json"])
      .arg(&file)
      .output()
      .expect("run sumu lint");
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    assert!(
      output.status.success(),
      "case {index} ({code}): status {:?} stderr {} stdout {stdout}",
      output.status,
      String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
      stdout.contains(code),
      *expected_present,
      "case {index} source {source:?} stdout {stdout}"
    );
  }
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

#[test]
fn lint_unnecessary_mut_allows_mutating_method_calls() {
  let dir = temp_dir("unnecessary-mut");
  let mutated = dir.join("mutated.tg");
  write(
    &mutated,
    "fn f() -> Int {\n  let mut arr = []\n  arr.push(1)\n  arr.length\n}\n",
  );
  let output = sumu()
    .args(["lint", "--json"])
    .arg(&mutated)
    .output()
    .expect("run sumu lint");
  assert!(output.status.success(), "{output:?}");
  assert!(
    !String::from_utf8_lossy(&output.stdout).contains("sumu/unnecessary-mut"),
    "{}",
    String::from_utf8_lossy(&output.stdout)
  );

  let plain = dir.join("plain.tg");
  write(&plain, "fn f() -> Int {\n  let mut x = 1\n  x + 2\n}\n");
  let output = sumu()
    .args(["lint", "--json"])
    .arg(&plain)
    .output()
    .expect("run sumu lint");
  assert!(output.status.success(), "{output:?}");
  assert!(
    String::from_utf8_lossy(&output.stdout).contains("sumu/unnecessary-mut"),
    "{}",
    String::from_utf8_lossy(&output.stdout)
  );
  let _ = fs::remove_dir_all(&dir);
}

#[test]
fn lint_loads_project_ast_grep_rules_from_package_json() {
  let dir = temp_dir("astgrep-rules");
  write(
    &dir.join("package.json"),
    "{\"togi\":{\"lint\":{\"rules\":[\"./rules/no-panic.yaml\"]}}}",
  );
  write(
    &dir.join("rules/no-panic.yaml"),
    "id: no-panic\nmessage: \"no panic: $MSG\"\nrule:\n  pattern: panic($MSG)\n",
  );
  let file = dir.join("main.tg");
  write(&file, "fn f() {\n  panic('boom')\n}\n");
  let output = sumu()
    .args(["lint", "--json"])
    .arg(&file)
    .output()
    .expect("run sumu lint");
  let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
  assert!(
    !output.status.success(),
    "an error-severity ast-grep finding must fail lint: {stdout}"
  );
  assert!(stdout.contains("\"code\":\"custom/no-panic\""), "{stdout}");
  assert!(stdout.contains("\"severity\":\"error\""), "{stdout}");
  assert!(stdout.contains("no panic: 'boom'"), "{stdout}");
  let _ = fs::remove_dir_all(&dir);
}

#[test]
fn lint_bad_ast_grep_pattern_is_an_error_not_silence() {
  let dir = temp_dir("astgrep-bad-pattern");
  write(
    &dir.join("package.json"),
    "{\"togi\":{\"lint\":{\"rules\":[\"./rules/bad.yaml\"]}}}",
  );
  write(
    &dir.join("rules/bad.yaml"),
    "id: bad\nmessage: \"bad\"\nrule:\n  pattern: \"if (((\"\n",
  );
  let file = dir.join("main.tg");
  write(&file, "fn f() = 1\n");
  let output = sumu()
    .args(["lint", "--json"])
    .arg(&file)
    .output()
    .expect("run sumu lint");
  let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
  assert!(
    !output.status.success(),
    "an unparseable ast-grep rule must fail lint: {stdout}"
  );
  assert!(
    stdout.contains("\"code\":\"sumu/ast-grep-rule\""),
    "{stdout}"
  );
  assert!(stdout.contains("\"severity\":\"error\""), "{stdout}");
  assert!(stdout.contains("bad.yaml"), "{stdout}");
  assert!(stdout.contains("does not parse"), "{stdout}");
  let _ = fs::remove_dir_all(&dir);
}

#[test]
fn lint_jsx_only_rule_on_tg_file_is_an_error() {
  let dir = temp_dir("astgrep-jsx-on-tg");
  write(
    &dir.join("package.json"),
    "{\"togi\":{\"lint\":{\"rules\":[\"./rules/no-old-box.yaml\"]}}}",
  );
  write(
    &dir.join("rules/no-old-box.yaml"),
    "id: no-old-box\nmessage: \"old box\"\nrule:\n  pattern: <OldBox>$X</OldBox>\n",
  );
  let file = dir.join("main.tg");
  write(&file, "fn f() = 1\n");
  let output = sumu()
    .args(["lint", "--json"])
    .arg(&file)
    .output()
    .expect("run sumu lint");
  let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
  assert!(
    !output.status.success(),
    "a JSX-only rule on a .tg file must fail lint: {stdout}"
  );
  assert!(
    stdout.contains("\"code\":\"custom/no-old-box\""),
    "{stdout}"
  );
  assert!(stdout.contains("does not compile"), "{stdout}");
  let _ = fs::remove_dir_all(&dir);
}
