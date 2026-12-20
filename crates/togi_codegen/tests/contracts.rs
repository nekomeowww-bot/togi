//! Runtime contract assertions (ADR-0029): `#[requires(...)]` throws
//! at entry and `#[ensures(...)]` at every return when violated.

use std::{
  io::Write as _,
  process::{Command, Stdio},
};

use togi_db::{Database, Package, SourceFile};
use togi_syntax::FileKind;

fn emit(source: &str) -> String {
  let db = Database::default();
  let file = SourceFile::new(&db, "main.tg".to_owned(), source.to_owned(), FileKind::Tg);
  let package = Package::new(&db, String::new(), vec![file]);
  let diagnostics = togi_types::module_diagnostics(&db, package, file);
  assert!(
    diagnostics.is_empty(),
    "must compile cleanly, got:\n{}",
    diagnostics
      .iter()
      .map(|d| d.render("main.tg", source))
      .collect::<String>()
  );
  togi_codegen::emit_js(&db, package, file)
    .code
    .expect("a clean module emits code")
}

/// Runs `code` (plus `script`) with node as an ES module and returns
/// its stdout.
fn run(code: &str, script: &str) -> String {
  let mut child = Command::new("node")
    .args(["--input-type=module", "-"])
    .stdin(Stdio::piped())
    .stdout(Stdio::piped())
    .stderr(Stdio::piped())
    .spawn()
    .expect("node is on PATH");
  let mut input = child.stdin.take().expect("stdin");
  let payload = format!("{code}\n{script}\n");
  let writer = std::thread::spawn(move || {
    let _ = input.write_all(payload.as_bytes());
  });
  let output = child.wait_with_output().expect("run node");
  let _ = writer.join();
  assert!(
    output.status.success(),
    "node failed: {}",
    String::from_utf8_lossy(&output.stderr)
  );
  String::from_utf8_lossy(&output.stdout).into_owned()
}

const CONTRACTED: &str = "#[requires(valid: x > 0)]\n\
                          #[ensures(hit: result > x)]\n\
                          export fn bump(x: Int) -> Int = x + 1\n\
                          #[requires(x > 0)]\n\
                          #[ensures(result > 0)]\n\
                          export fn positive(x: Int) -> Int = x\n";

#[test]
fn passing_contracts_run() {
  let code = emit(CONTRACTED);
  let out = run(&code, "console.log(bump(2)); console.log(positive(3))");
  assert_eq!(out, "3\n3\n");
}

#[test]
fn violated_requires_throws_with_clause_name() {
  let code = emit(CONTRACTED);
  let out = run(
    &code,
    "try { bump(-1); console.log('no-throw') } catch (e) { console.log(e.message) }",
  );
  assert!(out.contains("contract violation: requires"), "{out}");
  assert!(out.contains("valid"), "{out}");
  assert!(out.contains("bump"), "{out}");
}

#[test]
fn violated_ensures_throws_on_early_return() {
  let source = "#[ensures(hit: result > 0)]\n\
                export fn early(x: Int) -> Int {\n\
                  if x < 0 {\n\
                    return x\n\
                  }\n\
                  x\n\
                }\n";
  let code = emit(source);
  let out = run(
    &code,
    "try { early(-2); console.log('no-throw') } catch (e) { console.log(e.message) }",
  );
  assert!(out.contains("contract violation: ensures"), "{out}");
  assert!(out.contains("hit"), "{out}");
  assert!(out.contains("early"), "{out}");
  // The passing path still returns normally.
  let out = run(&code, "console.log(early(5))");
  assert_eq!(out, "5\n");
}

#[test]
fn no_contracts_no_check_code() {
  let code = emit("export fn plain(x: Int) -> Int = x + 1\n");
  assert!(!code.contains("contract violation"), "{code}");
}
