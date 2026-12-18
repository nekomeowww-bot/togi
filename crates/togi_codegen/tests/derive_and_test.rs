//! `#[derive(Eq, Inspect, Decode, Encode)]`, `#[test]` and the
//! `inspect` built-in (ADR-0009, ADR-0032): derived functions emit as
//! `Type$encode` etc., `Eq` compares structurally, test functions
//! are omitted from normal emission and exported as `$test_<name>`
//! in test mode.

use std::{env, fs, path::PathBuf, process::Command};

use togi_db::{Database, Package, SourceFile};
use togi_syntax::FileKind;

const SOURCE: &str = "\
#[derive(Eq, Inspect, Decode, Encode)]
export struct User { id: Int, name: String }

#[derive(Eq, Inspect, Decode, Encode)]
export enum Status {
  Ready(String),
  Pending,
}

export fn sameUser(first: User, second: User) -> Bool = first == second

export fn checkId(user: User) -> String with Js {
  inspect(user.id, '7')
  User::inspect(user)
}

#[test]
fn userIdRoundTrips() {
  let user = User { id: 7, name: 'Ada' }
  inspect(user.id, '7')
}

#[test]
fn statusRoundTrips() {
  let ready = Status::Ready('yes')
  let decoded = Status::decode(Status::encode(ready))
  inspect(decoded.map(status => Status::inspect(status)).unwrapOr('bad'), 'Ready(yes)')
}
";

fn module(source: &str) -> (Database, Package, SourceFile) {
  let db = Database::default();
  let file = SourceFile::new(&db, "m.tg".to_owned(), source.to_owned(), FileKind::Tg);
  let package = Package::new(&db, String::new(), vec![file]);
  (db, package, file)
}

fn emit(source: &str, test_mode: bool) -> String {
  let (db, package, file) = module(source);
  let diagnostics = togi_types::module_diagnostics(&db, package, file);
  assert!(
    diagnostics.is_empty(),
    "source must compile cleanly, got:\n{}",
    diagnostics
      .iter()
      .map(|d| d.render("m.tg", source))
      .collect::<String>()
  );
  let output = if test_mode {
    togi_codegen::emit_js_test(&db, package, file)
  } else {
    togi_codegen::emit_js(&db, package, file)
  };
  output.code.expect("emission must produce code")
}

#[test]
fn derive_emits_functions_and_structural_equality() {
  let code = emit(SOURCE, false);
  // Derived associated functions for both types.
  for needle in [
    "function User$encode(value)",
    "function User$decode(raw)",
    "function User$inspect(value)",
    "function Status$encode(value)",
    "function Status$decode(raw)",
    "function Status$inspect(value)",
  ] {
    assert!(code.contains(needle), "missing {needle}:\n{code}");
  }
  // `Eq` compares fields structurally, not by reference.
  assert!(
    code.contains("first.id === second.id") && code.contains("first.name === second.name"),
    "structural equality missing:\n{code}"
  );
  // Decode rejects a wrong-typed field at runtime.
  assert!(
    code.contains("Number.isInteger(raw.id)") && code.contains("expected User.id to be Int"),
    "decode checks missing:\n{code}"
  );
  // `inspect` lowers inline to a conditional throw.
  assert!(
    code.contains("inspect failed: expected "),
    "inspect throw missing:\n{code}"
  );
  // Test functions are omitted from normal emission (ADR-0032).
  assert!(
    !code.contains("$test_") && !code.contains("userIdRoundTrips"),
    "test functions must not emit in normal mode:\n{code}"
  );
}

#[test]
fn test_mode_emits_test_functions() {
  let code = emit(SOURCE, true);
  assert!(
    code.contains("export function $test_userIdRoundTrips()")
      && code.contains("export function $test_statusRoundTrips()"),
    "test-mode exports missing:\n{code}"
  );
}

fn has_node() -> bool {
  Command::new("node")
    .arg("--version")
    .output()
    .is_ok_and(|output| output.status.success())
}

#[test]
fn derived_round_trip_runs_on_node() {
  if !has_node() {
    eprintln!("skipping node round-trip test: no node on PATH");
    return;
  }
  let code = emit(SOURCE, true);
  let dir = env::temp_dir().join(format!("togi-derive-roundtrip-{}", std::process::id()));
  let _ = fs::remove_dir_all(&dir);
  fs::create_dir_all(&dir).unwrap();
  fs::write(dir.join("package.json"), "{ \"type\": \"module\" }\n").unwrap();
  fs::write(dir.join("m.js"), &code).unwrap();
  fs::write(
    dir.join("run.mjs"),
    "import * as m from './m.js';\n\
     m.$test_userIdRoundTrips();\n\
     m.$test_statusRoundTrips();\n\
     const user = { id: 7, name: 'Ada' };\n\
     const decoded = m.User$decode(m.User$encode(user));\n\
     console.log(JSON.stringify(decoded));\n\
     console.log(m.User$inspect(user));\n\
     console.log(m.sameUser(user, { id: 7, name: 'Ada' }));\n\
     console.log(m.sameUser(user, { id: 8, name: 'Ada' }));\n\
     const bad = m.User$decode({ id: 'x', name: 'Ada' });\n\
     console.log(bad.ok, bad.error);\n",
  )
  .unwrap();
  let output = Command::new("node")
    .arg(dir.join("run.mjs"))
    .output()
    .unwrap();
  let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
  let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
  assert!(
    output.status.success(),
    "node round-trip failed: {stdout}\n{stderr}"
  );
  assert!(
    stdout.contains("{\"ok\":true,\"value\":{\"id\":7,\"name\":\"Ada\"}}"),
    "decode(encode(user)) must round-trip, got:\n{stdout}"
  );
  assert!(stdout.contains("User {id: 7, name: Ada }"), "{stdout}");
  assert!(stdout.contains("true"), "sameUser structural: {stdout}");
  assert!(stdout.contains("false"), "sameUser differs: {stdout}");
  assert!(
    stdout.contains("false expected User.id to be Int"),
    "bad decode must error, got:\n{stdout}"
  );
  let _ = PathBuf::from(&dir);
}
