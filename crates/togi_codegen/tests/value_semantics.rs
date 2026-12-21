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

#[test]
fn aliased_record_binding_copies_on_bind() {
  // ADR-0006 records half (ACS 30): `let s = r` copies, so mutating
  // `r` afterwards leaves `s` alone.
  let stdout = compile_and_run(
    "alias-record",
    "let mut r = { x: 1 }\nlet s = r\nr.x = 2\nconsole.log(s.x)\nconsole.log(r.x)\n",
  );
  assert_eq!(stdout, "1\n2\n");
}

#[test]
fn aliased_record_assignment_copies() {
  let stdout = compile_and_run(
    "alias-record-assign",
    "let mut r = { x: 1 }\nlet mut s = { x: 0 }\ns = r\nr.x = 2\nconsole.log(s.x)\nconsole.log(r.x)\n",
  );
  assert_eq!(stdout, "1\n2\n");
}

#[test]
fn aliased_struct_binding_copies_on_bind() {
  // A struct is a nominal record: binding it copies the object.
  let stdout = compile_and_run(
    "alias-struct",
    "struct Point { x: Int, y: Int }\nlet mut p = Point { x: 1, y: 2 }\nlet s = p\np.x = 9\nconsole.log(s.x)\nconsole.log(p.x)\n",
  );
  assert_eq!(stdout, "1\n9\n");
}

#[test]
fn inner_shadowing_let_does_not_corrupt_outer_mut() {
  // R2-4: an inner immutable `let xs` must not leak its
  // immutability to the outer `let mut xs` after the block exits.
  let stdout = compile_and_run(
    "shadow-outer-mut",
    "fn f() -> Int {\n  let mut xs = [1, 2]\n  let n = if true {\n    let xs = [9]\n    xs.length\n  } else {\n    0\n  }\n  let _ = xs.push(3)\n  xs.length\n}\nconsole.log(f())\n",
  );
  assert_eq!(stdout.trim(), "3");
}

#[test]
fn inner_mut_let_does_not_leak_to_outer_immutable() {
  // R2-4: an inner `let mut xs` must not make the outer immutable
  // `let xs` mutable after the block exits.
  let diags = diagnostics(
    "fn f() -> Int {\n  let xs = [1, 2]\n  let n = if true {\n    let mut xs = [9]\n    xs.push(10)\n    xs.length\n  } else {\n    0\n  }\n  xs.push(3)\n}\n",
  );
  assert!(
    diags
      .iter()
      .any(|d| d.code() == togi_db::ASSIGN_TO_IMMUTABLE_CODE),
    "expected togi/assign-to-immutable, got: {}",
    diags
      .iter()
      .map(|d| format!("{}: {}", d.code(), d.message()))
      .collect::<Vec<_>>()
      .join("; ")
  );
}

#[test]
fn sibling_closures_do_not_share_param_mutability() {
  // R2-4: a mutating closure parameter is fine; its immutable
  // sibling (same parameter name) is still rejected.
  let stdout = compile_and_run(
    "sibling-closures-ok",
    "let f = (mut xs: Array<Int>) => xs.push(1)\nlet g = (xs: Array<Int>) => xs.length\nconsole.log(f([1]))\nconsole.log(g([1, 2]))\n",
  );
  assert_eq!(stdout, "2\n2\n");
  let diags = diagnostics(
    "let f = (mut xs: Array<Int>) => xs.push(1)\nlet g = (xs: Array<Int>) => xs.push(2)\n",
  );
  assert!(
    diags
      .iter()
      .any(|d| d.code() == togi_db::ASSIGN_TO_IMMUTABLE_CODE),
    "expected togi/assign-to-immutable, got: {}",
    diags
      .iter()
      .map(|d| format!("{}: {}", d.code(), d.message()))
      .collect::<Vec<_>>()
      .join("; ")
  );
}

#[test]
fn mut_parameter_does_not_clobber_the_caller() {
  // Finding #10: a `mut` collection parameter is copied on entry.
  let stdout = compile_and_run(
    "mut-param-clobber",
    "fn clobber(mut xs: Array<Int>) -> Int {\n  xs.push(9)\n  xs.length\n}\nlet mut a = [1]\nconsole.log(clobber(a))\nconsole.log(a.length)\n",
  );
  assert_eq!(stdout, "2\n1\n");
}

#[test]
fn mut_struct_parameter_does_not_clobber_the_caller() {
  // Ember MEDIUM: a `mut` struct parameter copies on entry like an
  // anonymous record parameter, so field assignment inside the
  // callee never leaks into the caller's struct.
  let stdout = compile_and_run(
    "mut-struct-param-clobber",
    "struct Point { x: Int, y: Int }\nfn bump(mut p: Point) -> Int {\n  p.x = 9\n  p.x\n}\nlet mut p = Point { x: 1, y: 2 }\nconsole.log(bump(p))\nconsole.log(p.x)\n",
  );
  assert_eq!(stdout, "9\n1\n");
}

#[test]
fn mut_record_parameter_does_not_clobber_the_caller() {
  // Twin of the struct case: an anonymous record `mut` parameter
  // already copies on entry.
  let stdout = compile_and_run(
    "mut-record-param-clobber",
    "fn bump(mut p: { x: Int }) -> Int {\n  p.x = 9\n  p.x\n}\nlet mut p = { x: 1 }\nconsole.log(bump(p))\nconsole.log(p.x)\n",
  );
  assert_eq!(stdout, "9\n1\n");
}

#[test]
fn docs_bindings_example_matches_shipped_copy_semantics() {
  // The `docs/syntax.md` Bindings example: `let alias = counter`
  // copies the record, so mutating `counter` leaves `alias.value`
  // at 0; the array alias likewise stays length 1, while the
  // closure mutating `tally.value` in place still prints 1.
  let stdout = compile_and_run(
    "docs-bindings-example",
    "let counter = { value: 0 }\nlet alias = counter\ncounter.value = 2\nconsole.log(alias.value)\nlet mut xs = [1]\nlet ys = xs\nxs.push(2)\nconsole.log(ys.length)\nlet tally = { value: 0 }\nlet bump = () => {\n  tally.value += 1\n}\nbump()\nconsole.log(tally.value)\n",
  );
  assert_eq!(stdout, "0\n1\n1\n");
}

#[test]
fn function_result_alias_does_not_leak_to_the_source() {
  // Finding #10: `let b = id(a)` copies the returned collection,
  // so mutating `a` afterwards leaves `b` alone.
  let stdout = compile_and_run(
    "function-result-alias",
    "fn id(xs: Array<Int>) -> Array<Int> = xs\nlet mut a = [1]\nlet b = id(a)\nlet _ = a.push(2)\nconsole.log(b.length)\n",
  );
  assert_eq!(stdout.trim(), "1");
}

#[test]
fn some_payload_alias_does_not_leak_through_unwrap_or() {
  // Finding #10: `Some(a)` payloads alias `a`, but binding the
  // `unwrapOr` result copies it, so mutating `a` leaves `b` alone.
  let stdout = compile_and_run(
    "some-unwrap-alias",
    "let mut a = [1]\nlet opt = Some(a)\nlet b = opt.unwrapOr([])\nlet _ = a.push(2)\nconsole.log(b.length)\n",
  );
  assert_eq!(stdout.trim(), "1");
}

#[test]
fn struct_field_collection_copies_on_construction() {
  // P0: `Holder { xs: s_arr }` must not alias `s_arr`.
  let stdout = compile_and_run(
    "struct-field-alias",
    "struct Holder { xs: Array<Int> }\nlet mut s_arr = [1, 2]\nlet h = Holder { xs: s_arr }\nlet _ = s_arr.push(3)\nconsole.log(h.xs.length)\nconsole.log(s_arr.length)\n",
  );
  assert_eq!(stdout, "2\n3\n");
}

#[test]
fn tuple_and_array_elements_copy_on_construction() {
  // P0: `let t = (a, a)` copies both slots; `[a]` does too.
  let stdout = compile_and_run(
    "tuple-element-alias",
    "let mut a = [1, 2]\nlet t = (a, a)\nlet arr = [a]\nlet _ = a.push(3)\nconsole.log(t[0].length)\nconsole.log(t[1].length)\nconsole.log(arr[0].length)\n",
  );
  assert_eq!(stdout, "2\n2\n2\n");
}

#[test]
fn map_and_set_struct_fields_copy_on_construction() {
  let stdout = compile_and_run(
    "struct-map-set-alias",
    "struct Bag { m: Map<String, Int>, s: Set<Int> }\nlet mut m: Map<String, Int> = Map::new()\nlet mut s: Set<Int> = Set::new()\nlet bag = Bag { m: m, s: s }\nlet _ = m.set('a', 1)\nlet _ = s.add(1)\nconsole.log(bag.m.size)\nconsole.log(bag.s.size)\nconsole.log(m.size)\nconsole.log(s.size)\n",
  );
  assert_eq!(stdout, "0\n0\n1\n1\n");
}

#[test]
fn mutating_method_on_non_name_receiver_is_rejected() {
  // R2-4: `a[0].push(2)` mutates through a computed receiver, not
  // a `let mut` binding.
  for source in [
    "let a = [[1, 2]]\nlet _ = a[0].push(3)\n",
    "let mut a = [[1]]\nlet _ = a[0].push(2)\n",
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
