//! Round 3 scenario 10 (ADR-0009 `#[derive(Default, Hash)]`,
//! ADR-0029 `#[invariant]` / `#[decreases]` / `#[total]` extremal):
//! derived `Type$default` / `Type$hash` emission, their `.d.ts`
//! declarations, and acceptance of the new contract attributes.

use std::{env, fs, process::Command};

use togi_db::{Database, Package, SourceFile};
use togi_syntax::FileKind;

fn module(source: &str) -> (Database, Package, SourceFile) {
  let db = Database::default();
  let file = SourceFile::new(&db, "m.tg".to_owned(), source.to_owned(), FileKind::Tg);
  let package = Package::new(&db, String::new(), vec![file]);
  (db, package, file)
}

fn emit(source: &str) -> String {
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
  togi_codegen::emit_js(&db, package, file)
    .code
    .expect("emission must produce code")
}

fn has_node() -> bool {
  Command::new("node")
    .arg("--version")
    .output()
    .is_ok_and(|output| output.status.success())
}

fn run_node(name: &str, code: &str, script: &str) -> String {
  assert!(has_node(), "node is on PATH");
  let dir = env::temp_dir().join(format!("togi-{name}-{}", std::process::id()));
  let _ = fs::remove_dir_all(&dir);
  fs::create_dir_all(&dir).unwrap();
  fs::write(dir.join("package.json"), "{ \"type\": \"module\" }\n").unwrap();
  fs::write(dir.join("m.js"), code).unwrap();
  fs::write(dir.join("run.mjs"), script).unwrap();
  let output = Command::new("node")
    .arg(dir.join("run.mjs"))
    .output()
    .unwrap();
  let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
  let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
  assert!(
    output.status.success(),
    "node {name} test failed: {stdout}\n{stderr}"
  );
  stdout
}

const POINT: &str = "\
#[derive(Default, Hash)]\nexport struct Point { x: Int, y: Int }\n";

#[test]
fn derive_default_and_hash_emit_and_run() {
  let code = emit(POINT);
  assert!(
    code.contains("function Point$default()") && code.contains("function Point$hash(value)"),
    "derived functions missing:\n{code}"
  );
  let stdout = run_node(
    "derive-default-hash",
    &code,
    "import * as m from './m.js';\n\
     const d = m.Point$default();\n\
     console.log(JSON.stringify(d));\n\
     const h1 = m.Point$hash({ x: 1, y: 2 });\n\
     const h2 = m.Point$hash({ x: 1, y: 2 });\n\
     const h3 = m.Point$hash({ x: 2, y: 1 });\n\
     console.log(Number.isInteger(h1), h1 === h2, h1 !== h3, Math.abs(h1) < 2147483648);\n",
  );
  let lines: Vec<&str> = stdout.lines().collect();
  assert_eq!(
    lines,
    ["{\"x\":0,\"y\":0}", "true true true true"],
    "{stdout}"
  );
}

#[test]
fn derive_default_hash_dts_declared() {
  let (db, package, file) = module(POINT);
  let dts = togi_dts::emit_dts(&db, package, file).expect("dts emitted");
  assert!(
    dts.contains("export function Point$default(): Point;"),
    "dts default missing:\n{dts}"
  );
  assert!(
    dts.contains("export function Point$hash(value: Point): number;"),
    "dts hash missing:\n{dts}"
  );
}

#[test]
fn derive_default_field_kinds() {
  let source = "\
#[derive(Default, Hash)]\n\
export struct Inner { n: Int }\n\
\n\
#[derive(Default, Hash)]\n\
export struct Outer { i: Int, f: Number, s: String, b: Bool, xs: Array<Int>, maybe: Option<Int>, inner: Inner }\n";
  let code = emit(source);
  let stdout = run_node(
    "derive-default-kinds",
    &code,
    "import * as m from './m.js';\n\
     const o = m.Outer$default();\n\
     console.log(o.i, o.f, JSON.stringify(o.s), o.b, JSON.stringify(o.xs), o.maybe === undefined, JSON.stringify(o.inner));\n\
     console.log(m.Outer$hash(o) === m.Outer$hash(m.Outer$default()));\n",
  );
  let lines: Vec<&str> = stdout.lines().collect();
  assert_eq!(
    lines,
    ["0 0 \"\" false [] true {\"n\":0}", "true"],
    "{stdout}\n{code}"
  );
}

#[test]
fn total_decreases_compiles_and_runs() {
  let source = "\
#[total]\n\
#[decreases(n)]\n\
export fn sumTo(n: Int) -> Int {\n\
  if n <= 0 { 0 } else { n + sumTo(n - 1) }\n\
}\n";
  let code = emit(source);
  let stdout = run_node(
    "total-decreases",
    &code,
    "import * as m from './m.js';\nconsole.log(m.sumTo(5), m.sumTo(0));\n",
  );
  assert_eq!(stdout.trim(), "15 0", "{stdout}\n{code}");
}

#[test]
fn point_default_and_hash_from_togi_source() {
  let source = "\
#[derive(Default, Hash)]\nexport struct Point { x: Int, y: Int }\n\
export fn origin() -> Point = Point::default()\n\
export fn pointHash(p: Point) -> Int = Point::hash(p)\n";
  let code = emit(source);
  let stdout = run_node(
    "derive-point-from-togi",
    &code,
    "import * as m from './m.js';\n\
     console.log(JSON.stringify(m.origin()));\n\
     console.log(m.pointHash({ x: 1, y: 2 }) === m.pointHash({ x: 1, y: 2 }));\n",
  );
  assert_eq!(
    stdout.lines().collect::<Vec<_>>(),
    ["{\"x\":0,\"y\":0}", "true"],
    "{stdout}\n{code}"
  );
}

#[test]
fn derive_default_rejects_result_field() {
  let source = "#[derive(Default)]\nexport struct Res { r: Result<Int, String> }\n";
  let (db, package, file) = module(source);
  let diagnostics = togi_types::module_diagnostics(&db, package, file);
  assert!(
    diagnostics
      .iter()
      .any(|d| d.message().contains("`Default`") && d.message().contains("Result")),
    "expected a compile diagnostic for the Result field, got:\n{}",
    diagnostics
      .iter()
      .map(|d| d.render("m.tg", source))
      .collect::<String>()
  );
}

#[test]
fn derive_default_rejects_recursive_struct() {
  let source = "#[derive(Default)]\nexport struct Node { next: Node }\n";
  let (db, package, file) = module(source);
  let diagnostics = togi_types::module_diagnostics(&db, package, file);
  assert!(
    diagnostics
      .iter()
      .any(|d| d.message().contains("recursive")),
    "expected a compile diagnostic for the recursive Default, got:\n{}",
    diagnostics
      .iter()
      .map(|d| d.render("m.tg", source))
      .collect::<String>()
  );
}

#[test]
fn bag_hash_is_insertion_order_independent() {
  let source = "#[derive(Eq, Hash)]\nexport struct Bag { s: Set<Int>, m: Map<String, Int> }\n";
  let code = emit(source);
  let stdout = run_node(
    "derive-bag-hash-order",
    &code,
    "import * as m from './m.js';\n\
     const a = { s: new Set([1, 2, 3]), m: new Map([['a', 1], ['b', 2]]) };\n\
     const b = { s: new Set([3, 2, 1]), m: new Map([['b', 2], ['a', 1]]) };\n\
     console.log(m.Bag$hash(a) === m.Bag$hash(b));\n",
  );
  assert_eq!(stdout.trim(), "true", "{stdout}\n{code}");
}

#[test]
fn invariant_on_struct_compiles() {
  let source = "\
#[invariant(self.x >= 0)]\n\
export struct Counter { x: Int }\n\
\nexport fn get(c: Counter) -> Int = c.x\n";
  let code = emit(source);
  assert!(code.contains("function get"), "emission missing:\n{code}");
}

#[test]
fn invariant_on_struct_guards_at_runtime() {
  let source = "\
#[invariant(self.count >= 0)]\n\
export struct Positive { count: Int }\n\
\nexport fn make(n: Int) -> Positive = Positive { count: n }\n";
  let code = emit(source);
  assert!(
    code.contains("invariant"),
    "expected invariant check in:\n{code}"
  );
  let out = run_node(
    "invariant_guard",
    &code,
    "import * as m from './m.js';\n\
     const ok = m.make(5);\n\
     let threw = false;\n\
     try { m.make(-5); } catch (e) { threw = String(e.message).includes('invariant'); }\n\
     console.log(JSON.stringify({ count: ok.count, threw }));\n",
  );
  assert_eq!(out.trim(), r#"{"count":5,"threw":true}"#);
}

#[test]
fn invariant_guards_first_class_constructor_value() {
  // `let mk = Positive; mk(-5)` builds through the constructor
  // arrow, which must run the same invariant guard as a direct
  // construction.
  let source = "\
#[invariant(self.count >= 0)]\n\
export struct Positive { count: Int }\n\
\nexport fn makeViaValue(n: Int) -> Positive {\n  let mk = Positive\n  mk(n)\n}\n";
  let code = emit(source);
  assert!(
    code.contains("invariant"),
    "expected invariant check in:\n{code}"
  );
  let out = run_node(
    "invariant_ctor_value",
    &code,
    "import * as m from './m.js';\n\
     const ok = m.makeViaValue(5);\n\
     let threw = false;\n\
     try { m.makeViaValue(-5); } catch (e) { threw = String(e.message).includes('invariant'); }\n\
     console.log(JSON.stringify({ count: ok.count, threw }));\n",
  );
  assert_eq!(out.trim(), r#"{"count":5,"threw":true}"#, "{code}");
}

#[test]
fn derive_decode_enforces_invariants() {
  let source = "\
#[derive(Decode)]\n\
#[invariant(self.age >= 0)]\n\
export struct Person { name: String, age: Int }\n";
  let code = emit(source);
  let out = run_node(
    "derive-decode-invariant",
    &code,
    "import * as m from './m.js';\n\
     const ok = m.Person$decode(JSON.parse('{\"name\":\"Alice\",\"age\":30}'));\n\
     const bad = m.Person$decode(JSON.parse('{\"name\":\"Alice\",\"age\":-42}'));\n\
     console.log(ok.ok, JSON.stringify(ok.value));\n\
     console.log(bad.ok, String(bad.error).includes('invariant'));\n",
  );
  assert_eq!(
    out.lines().collect::<Vec<_>>(),
    ["true {\"name\":\"Alice\",\"age\":30}", "false true"],
    "{out}\n{code}"
  );
}

#[test]
fn derive_default_enforces_invariants() {
  let source = "\
#[derive(Default)]\n\
#[invariant(self.n > 0)]\n\
export struct PositiveDefault { n: Int }\n\
\n\
#[derive(Default)]\n\
#[invariant(self.x >= 0)]\n\
export struct Counter { x: Int }\n";
  let code = emit(source);
  let out = run_node(
    "derive-default-invariant",
    &code,
    "import * as m from './m.js';\n\
     let threw = false;\n\
     try { m.PositiveDefault$default(); } catch (e) { threw = String(e.message).includes('invariant'); }\n\
     console.log(threw);\n\
     console.log(JSON.stringify(m.Counter$default()));\n",
  );
  assert_eq!(
    out.lines().collect::<Vec<_>>(),
    ["true", "{\"x\":0}"],
    "{out}\n{code}"
  );
}
