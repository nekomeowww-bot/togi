//! The built-in `Ref<T>` shared mutable cell (pure `get`/`set`/
//! `update` on an immutable binding, mutated inside closures) and
//! the pure `Number`/`parseInt`/`parseFloat` coercions: emission
//! shape, `.d.ts` rendering, and node execution.

use std::{env, fs, process::Command};

use togi_db::{Database, Package, SourceFile};
use togi_syntax::FileKind;

fn module(source: &str) -> (Database, Package, SourceFile) {
  let db = Database::default();
  let file = SourceFile::new(&db, "m.tg".to_owned(), source.to_owned(), FileKind::Tg);
  let package = Package::new(&db, String::new(), vec![file]);
  (db, package, file)
}

fn assert_clean(source: &str) {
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
}

fn emit(source: &str) -> String {
  let (db, package, file) = module(source);
  assert_clean(source);
  togi_codegen::emit_js(&db, package, file)
    .code
    .expect("emission must produce code")
}

fn run_node(name: &str, code: &str) -> String {
  let dir = env::temp_dir().join(format!("togi-ref-dx-{name}-{}", std::process::id()));
  let _ = fs::remove_dir_all(&dir);
  fs::create_dir_all(&dir).unwrap();
  fs::write(dir.join("package.json"), "{ \"type\": \"module\" }\n").unwrap();
  fs::write(dir.join("m.js"), code).unwrap();
  let output = Command::new("node")
    .arg(dir.join("m.js"))
    .output()
    .expect("node must run");
  let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
  let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
  assert!(output.status.success(), "node failed: {stdout}\n{stderr}");
  stdout
}

#[test]
fn ref_new_and_methods_emit_cell_access() {
  let code = emit(
    "fn count() -> Int {\n  let r = Ref::new(0)\n  r.set(41)\n  r.update((n) => n + 1)\n  r.get()\n}\n",
  );
  assert!(code.contains("value"), "expected cell access in:\n{code}");
  assert!(code.contains(".value ="), "expected assignment in:\n{code}");
}

#[test]
fn ref_mutated_inside_closure_runs_under_node() {
  let code = emit(
    "fn count() -> Int {\n  let r = Ref::new(0)\n  let inc = () => r.update((n) => n + 1)\n  inc()\n  inc()\n  r.set(10)\n  r.get()\n}\n\nconsole.log(count())\n",
  );
  assert_eq!(run_node("closure", &code).trim(), "10");
}

#[test]
fn ref_in_annotation_and_dts_render_as_value_object() {
  let source = "export fn bump(r: Ref<Int>) -> Int {\n  r.update((n) => n + 1)\n  r.get()\n}\n";
  let (db, package, file) = module(source);
  assert_clean(source);
  let dts = togi_dts::emit_dts(&db, package, file).expect("dts emitted");
  assert!(
    dts.contains("{ value: number }"),
    "expected Ref<T> as {{ value: T }} in:\n{dts}"
  );
}

#[test]
fn ref_new_clones_collection_argument() {
  // The cell owns a copy: pushing to the source afterwards does
  // not leak into the cell.
  let code = emit(
    "fn count() -> Int {\n  let mut a = [1, 2]\n  let r = Ref::new(a)\n  let _ = a.push(3)\n  r.get().length\n}\n\nconsole.log(count())\n",
  );
  assert_eq!(run_node("new-clone", &code).trim(), "2", "{code}");
}

#[test]
fn ref_set_clones_collection_argument() {
  let code = emit(
    "fn count() -> Int {\n  let mut a = [1, 2]\n  let r = Ref::new([0])\n  r.set(a)\n  let _ = a.push(3)\n  r.get().length\n}\n\nconsole.log(count())\n",
  );
  assert_eq!(run_node("set-clone", &code).trim(), "2", "{code}");
}

#[test]
fn ref_get_clones_collection_result() {
  // Mutating a collection read out of the cell never mutates the
  // cell's own contents.
  let code = emit(
    "fn count() -> Int {\n  let r = Ref::new([1])\n  let mut b = r.get()\n  let _ = b.push(2)\n  r.get().length\n}\n\nconsole.log(count())\n",
  );
  assert_eq!(run_node("get-clone", &code).trim(), "1", "{code}");
}

#[test]
fn ref_update_evaluates_receiver_once() {
  // `make().update(f)` must call `make` exactly once.
  let code = emit(
    "fn probe() -> Int {\n  let calls = Ref::new(0)\n  let make = () => {\n    calls.update((n) => n + 1)\n    Ref::new(41)\n  }\n  make().update((n) => n + 1)\n  calls.get()\n}\n\nconsole.log(probe())\n",
  );
  assert_eq!(run_node("update-once", &code).trim(), "1", "{code}");
}

#[test]
fn pure_number_coercions_run_under_node() {
  let code = emit(
    "fn total(s: String) -> Number = parseInt(s, 10) + parseFloat('0.5') + Number('1')\n\nconsole.log(total('41'))\n",
  );
  assert_eq!(run_node("number", &code).trim(), "42.5");
}
