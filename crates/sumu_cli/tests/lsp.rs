//! Smoke test for `sumu lsp` against the built binary: it starts,
//! answers `initialize` + `shutdown`, and exits 0 on `exit`.

use std::{
  io::Write,
  process::{Command, Stdio},
};

fn frame(body: &str) -> String {
  format!("Content-Length: {}\r\n\r\n{body}", body.len())
}

#[test]
fn lsp_answers_initialize_and_shuts_down_cleanly() {
  let mut child = Command::new(env!("CARGO_BIN_EXE_sumu"))
    .arg("lsp")
    .stdin(Stdio::piped())
    .stdout(Stdio::piped())
    .stderr(Stdio::piped())
    .spawn()
    .expect("spawn sumu lsp");

  let mut stdin = child.stdin.take().expect("child stdin");
  let payload = [
    frame(r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#),
    frame(r#"{"jsonrpc":"2.0","method":"initialized","params":{}}"#),
    frame(r#"{"jsonrpc":"2.0","id":2,"method":"shutdown","params":null}"#),
    frame(r#"{"jsonrpc":"2.0","method":"exit","params":null}"#),
  ]
  .concat();
  let writer = std::thread::spawn(move || {
    let _ = stdin.write_all(payload.as_bytes());
  });

  let output = child.wait_with_output().expect("wait for sumu lsp");
  let _ = writer.join();
  let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
  assert_eq!(
    output.status.code(),
    Some(0),
    "exit code; stderr: {}",
    String::from_utf8_lossy(&output.stderr)
  );
  assert!(stdout.starts_with("Content-Length:"), "{stdout}");
  assert!(stdout.contains("\"id\":1"), "{stdout}");
  assert!(stdout.contains("\"textDocumentSync\":2"), "{stdout}");
  assert!(
    stdout.contains("\"documentFormattingProvider\":true"),
    "{stdout}"
  );
  assert!(stdout.contains("\"hoverProvider\":true"), "{stdout}");
  assert!(stdout.contains("\"definitionProvider\":true"), "{stdout}");
  assert!(
    stdout.contains("\"documentSymbolProvider\":true"),
    "{stdout}"
  );
  assert!(stdout.contains("\"id\":2"), "{stdout}");
  assert!(stdout.contains("\"result\":null"), "{stdout}");
}

#[test]
fn lsp_exits_nonzero_without_shutdown() {
  let mut child = Command::new(env!("CARGO_BIN_EXE_sumu"))
    .arg("lsp")
    .stdin(Stdio::piped())
    .stdout(Stdio::piped())
    .stderr(Stdio::piped())
    .spawn()
    .expect("spawn sumu lsp");
  let mut stdin = child.stdin.take().expect("child stdin");
  let payload = frame(r#"{"jsonrpc":"2.0","method":"exit","params":null}"#);
  let writer = std::thread::spawn(move || {
    let _ = stdin.write_all(payload.as_bytes());
  });
  let output = child.wait_with_output().expect("wait for sumu lsp");
  let _ = writer.join();
  assert_eq!(output.status.code(), Some(1));
}
