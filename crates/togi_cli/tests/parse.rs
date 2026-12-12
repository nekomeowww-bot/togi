//! `togi parse` prints the tree to stdout, diagnostics to stderr, and exits
//! non-zero when there are diagnostics.

use std::process::Command;

fn togi_parse(fixture: &str) -> String {
  let output = Command::new(env!("CARGO_BIN_EXE_togi"))
    .current_dir(concat!(
      env!("CARGO_MANIFEST_DIR"),
      "/../togi_syntax/tests/fixtures"
    ))
    .args(["parse", fixture])
    .output()
    .unwrap();
  format!(
    "exit code: {:?}\n\n--- stdout ---\n{}\n--- stderr ---\n{}",
    output.status.code(),
    String::from_utf8_lossy(&output.stdout),
    String::from_utf8_lossy(&output.stderr),
  )
}

#[test]
fn ok_file() {
  insta::assert_snapshot!(togi_parse("ok/functions.tg"));
}

#[test]
fn file_with_errors() {
  insta::assert_snapshot!(togi_parse("err/missing_name.tg"));
}

#[test]
fn not_a_togi_file() {
  insta::assert_snapshot!(togi_parse("ok/functions.ts"));
}
