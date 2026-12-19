//! ADR-0006/ADR-0024 value semantics: mutating collection methods
//! (`push`, `set`, `add`, …) require a `let mut` receiver binding,
//! and binding or assigning a collection read from an existing
//! binding copies it, so mutating the source never leaks into the
//! alias. Fresh literals stay uncopied.

use std::{env, fs, path::PathBuf, process::Command};

use togi_db::{Database, Package, SourceFile};
use togi_syntax::FileKind;

fn node_path() -> PathBuf {
  if let Some(paths) = env::var_os("PATH") {
    for dir in env::split_paths(&paths) {
      let candidate = dir.join("node");
      if candidate.is_file() {
        return candidate;
      }
    }
  }
  panic!(
    "node is not on PATH: this harness runs emitted JavaScript with node; \
     install Node.js or run the tests through the nix dev shell (`nix develop`)"
  );
}

fn diagnostics(source: &str) -> Vec<togi_db::Diagnostic> {
  let db = Database::default();
  let file = SourceFile::new(&db, "main.tg".to_owned(), source.to_owned(), FileKind::Tg);
  let package = Package::new(&db, String::new(), vec![file]);
  togi_types::module_diagnostics(&db, package, file)
}

fn compile_and_run(case: &str, source: &str) -> String {
  let diags = diagnostics(source);
  assert!(
    diags.is_empty(),
    "{case} must compile cleanly, got:\n{}",
    diags
      .iter()
      .map(|d| d.render("main.tg", source))
      .collect::<Vec<_>>()
      .join("\n")
  );
  let db = Database::default();
  let file = SourceFile::new(&db, "main.tg".to_owned(), source.to_owned(), FileKind::Tg);
  let package = Package::new(&db, String::new(), vec![file]);
  let emitted = togi_codegen::emit_js(&db, package, file);
  let code = emitted
    .code
    .unwrap_or_else(|| panic!("{case} must emit code"));
  let dir = env::temp_dir().join(format!(
    "togi-value-semantics-{case}-{}",
    std::process::id()
  ));
  fs::create_dir_all(&dir).unwrap();
  fs::write(dir.join("package.json"), "{\"type\":\"module\"}\n").unwrap();
  let js_path = dir.join("main.js");
  fs::write(&js_path, &code).unwrap();
  let output = Command::new(node_path()).arg(&js_path).output().unwrap();
  assert!(
    output.status.success(),
    "{case}: node must run the emitted JavaScript, stderr:\n{}",
    String::from_utf8_lossy(&output.stderr)
  );
  String::from_utf8(output.stdout).expect("node stdout is UTF-8")
}

#[test]
fn mutating_method_on_immutable_binding_is_rejected() {
  for source in [
    "let xs = [1, 2]\nlet _ = xs.push(3)\n",
    "let m: Map<String, Int> = Map::new()\nlet _ = m.set('a', 1)\n",
    "let s: Set<Int> = Set::new()\nlet _ = s.add(1)\n",
    "fn f(xs: Array<Int>) -> Int = xs.pop().unwrapOr(0)\nconsole.log(f([1]))\n",
  ] {
    let diags = diagnostics(source);
    assert!(
      diags
        .iter()
        .any(|d| d.code() == togi_db::ASSIGN_TO_IMMUTABLE_CODE),
      "expected togi/assign-to-immutable for {source:?}, got: {}",
      diags
        .iter()
        .map(|d| format!("{}: {}", d.code(), d.message()))
        .collect::<Vec<_>>()
        .join("; ")
    );
  }
}

#[test]
fn mutating_method_on_mut_binding_is_allowed() {
  let stdout = compile_and_run(
    "mut-push",
    "let mut xs = [1, 2]\nlet _ = xs.push(3)\nconsole.log(xs.length)\n",
  );
  assert_eq!(stdout.trim(), "3");
}

#[test]
fn aliased_array_binding_copies_on_bind() {
  let stdout = compile_and_run(
    "alias-array",
    "let mut a = [1, 2]\nlet b = a\nlet _ = a.push(3)\nconsole.log(b.length)\nconsole.log(a.length)\n",
  );
  assert_eq!(stdout, "2\n3\n");
}

#[test]
fn aliased_map_and_set_bindings_copy_on_bind() {
  let stdout = compile_and_run(
    "alias-map-set",
    "let mut m: Map<String, Int> = Map::new()\nlet m2 = m\nlet _ = m.set('a', 1)\nconsole.log(m2.size)\nconsole.log(m.size)\nlet mut s: Set<Int> = Set::new()\nlet s2 = s\nlet _ = s.add(1)\nconsole.log(s2.size)\nconsole.log(s.size)\n",
  );
  assert_eq!(stdout, "0\n1\n0\n1\n");
}
