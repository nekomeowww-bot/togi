//! ADR-0017 `Int` refinement: `Int::from`, the `Number` rounding
//! methods, precision-losing `Int` literals, and `Decode`'s
//! safe-integer check.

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

const SOURCE: &str = "\
export fn fromThree() -> Option<Int> = Int::from(3.0)\n\
export fn fromFraction() -> Option<Int> = Int::from(3.5)\n\
export fn fromBig() -> Option<Int> = Int::from(9007199254740992.0)\n\
export fn fromValue(n: Number) -> Option<Int> = Int::from(n)\n\
export fn fromInt(n: Int) -> Option<Int> = Int::from(n)\n\
export fn floored() -> Int = (3.7).floor()\n\
export fn truncated() -> Int = (3.7).trunc()\n\
export fn rounded() -> Int = (3.7).round()\n\
export fn ceiled(n: Number) -> Int = n.ceil()\n\
export fn flooredInt(n: Int) -> Int = n.floor()\n\
";

#[test]
fn int_from_and_rounding_lower_and_run() {
  let code = emit(SOURCE);
  assert!(
    code.contains("Number.isSafeInteger"),
    "Int::from must lower to a safe-integer check:\n{code}"
  );
  for needle in ["Math.floor", "Math.trunc", "Math.round", "Math.ceil"] {
    assert!(code.contains(needle), "missing {needle}:\n{code}");
  }
  if !has_node() {
    eprintln!("skipping node int-refinement test: no node on PATH");
    return;
  }
  let stdout = run_node(
    "int-refinement",
    &code,
    "import * as m from './m.js';\n\
     console.log(m.fromThree(), m.fromFraction(), m.fromBig());\n\
     let calls = 0;\n\
     const next = () => { calls += 1; return 4.5; };\n\
     console.log(m.fromValue(next()), calls);\n\
     console.log(m.fromInt(7));\n\
     console.log(m.floored(), m.truncated(), m.rounded(), m.ceiled(3.2), m.flooredInt(9));\n",
  );
  assert_eq!(
    stdout, "3 undefined undefined\nundefined 1\n7\n3 3 4 4 9\n",
    "int refinement results:\n{stdout}\n{code}"
  );
}

#[test]
fn decode_rejects_unsafe_integer() {
  let source = "\
#[derive(Decode)]\nexport struct User { id: Int, name: String }\n";
  let code = emit(source);
  assert!(
    code.contains("Number.isSafeInteger(raw.id)"),
    "decode must use isSafeInteger:\n{code}"
  );
  assert!(
    !code.contains("Number.isInteger(raw.id)"),
    "decode must not use isInteger:\n{code}"
  );
  if !has_node() {
    eprintln!("skipping node decode test: no node on PATH");
    return;
  }
  let stdout = run_node(
    "int-decode",
    &code,
    "import * as m from './m.js';\n\
     console.log(JSON.stringify(m.User$decode({ id: 9007199254740992, name: 'Ada' })));\n\
     console.log(JSON.stringify(m.User$decode({ id: 7, name: 'Ada' })));\n",
  );
  let lines: Vec<&str> = stdout.lines().collect();
  assert_eq!(lines.len(), 2, "decode results:\n{stdout}");
  assert!(
    lines[0].contains("\"ok\":false"),
    "unsafe integer must be rejected:\n{stdout}"
  );
  assert!(
    lines[1].contains("\"ok\":true"),
    "safe integer must decode:\n{stdout}"
  );
}

#[test]
fn unsafe_int_literal_fails_typecheck() {
  let source = "\
export fn big() -> Int {\n\
  let value: Int = 9007199254740993\n\
  value\n\
}\n";
  let (db, package, file) = module(source);
  let rendered: String = togi_types::module_diagnostics(&db, package, file)
    .iter()
    .map(|d| d.render("m.tg", source))
    .collect();
  assert!(
    rendered.contains("togi/int-expected")
      && rendered.contains("9007199254740993")
      && rendered.contains("safe integer"),
    "expected an int-expected safe-range diagnostic, got:\n{rendered}"
  );
  // The boundary itself is fine.
  let ok_source = "\
export fn big() -> Int {\n\
  let value: Int = 9007199254740991\n\
  value\n\
}\n";
  let (db, package, file) = module(ok_source);
  let diagnostics = togi_types::module_diagnostics(&db, package, file);
  assert!(
    diagnostics.is_empty(),
    "MAX_SAFE_INTEGER must be accepted, got:\n{}",
    diagnostics
      .iter()
      .map(|d| d.render("m.tg", ok_source))
      .collect::<String>()
  );
}

#[test]
fn int_from_as_value_pipe_and_ieee_equals_lower_and_run() {
  // R1-2 / ADR-0025: `Int::from` as a value and in a pipe lowers to
  // the safe-integer ternary; `ieeeEquals` lowers to `===`.
  let source = "\
export fn viaValue() -> Option<Int> {\n\
  let f = Int::from\n\
  f(3.0)\n\
}\n\
export fn viaPipe() -> Option<Int> = 3.0 |> Int::from\n\
export fn eq(a: Number, b: Number) -> Bool = a.ieeeEquals(b)\n\
export fn eqInt(n: Int) -> Bool = n.ieeeEquals(2)\n";
  let code = emit(source);
  assert!(
    code.contains("Number.isSafeInteger"),
    "Int::from value/pipe must lower to a safe-integer check:\n{code}"
  );
  assert!(
    !code.contains("ieeeEquals"),
    "ieeeEquals must lower away:\n{code}"
  );
  assert!(
    !code.contains("null("),
    "Int::from must not fall through to a null call:\n{code}"
  );
  if !has_node() {
    eprintln!("skipping node int-from value test: no node on PATH");
    return;
  }
  let stdout = run_node(
    "int-from-value",
    &code,
    "import * as m from './m.js';\n\
     console.log(m.viaValue(), m.viaPipe());\n\
     console.log(m.eq(NaN, NaN), m.eq(1, 1), m.eqInt(2), m.eqInt(3));\n",
  );
  assert_eq!(stdout, "3 3\nfalse true true false\n", "{stdout}\n{code}");
}

#[test]
fn int_div_and_both_int_eq_lower_and_run() {
  // ADR-0017/0025: `Int.div` lowers to guarded `Math.trunc(a / b)` and
  // both-`Int` `==` emits plain `===` with no NaN fallback.
  let source = "\
export fn idiv(a: Int, b: Int) -> Int = a.div(b)\n\
export fn eqInt(a: Int, b: Int) -> Bool = a == b\n";
  let code = emit(source);
  assert!(
    code.contains("Math.trunc(") && code.contains("=== 0"),
    "Int.div must lower to guarded truncating division:\n{code}"
  );
  assert!(
    code.contains("a === b") && !code.contains("a !== a"),
    "both-Int == must emit plain ===:\n{code}"
  );
  assert!(!code.contains(".div("), "div must lower away:\n{code}");
  if !has_node() {
    eprintln!("skipping node int-div test: no node on PATH");
    return;
  }
  let stdout = run_node(
    "int-div",
    &code,
    "import * as m from './m.js';\n\
     console.log(m.idiv(7, 2), m.idiv(-7, 2), m.eqInt(2, 2), m.eqInt(2, 3));\n",
  );
  assert_eq!(stdout, "3 -3 true false\n", "{stdout}\n{code}");
}

#[test]
fn int_div_by_zero_throws_and_pipe_form_agrees() {
  // LOW-1 regression: `7.div(0)` must throw at runtime (an unchecked
  // `Math.trunc(7 / 0)` is `Infinity` typed `Int`), in both the method
  // and pipe spellings; nonzero divisors keep truncating semantics,
  // including negative and zero dividends.
  let source = "\
export fn idiv(a: Int, b: Int) -> Int = a.div(b)\n\
export fn divZero() -> Int = 7.div(0)\n\
export fn piped(a: Int, b: Int) -> Int = b |> a.div\n\
export fn pipedZero() -> Int = 0 |> 7.div\n";
  let code = emit(source);
  assert!(
    code.contains("division by zero"),
    "div emission must carry the zero-divisor guard:\n{code}"
  );
  assert!(!code.contains(".div("), "div must lower away:\n{code}");
  if !has_node() {
    eprintln!("skipping node int-div-by-zero test: no node on PATH");
    return;
  }
  let stdout = run_node(
    "int-div-zero",
    &code,
    "import * as m from './m.js';\n\
     const attempt = f => { try { return 'value ' + f(); } catch (error) { return 'threw ' + error.message; } };\n\
     console.log(attempt(() => m.divZero()));\n\
     console.log(attempt(() => m.idiv(7, 0)));\n\
     console.log(attempt(() => m.idiv(-7, 0)));\n\
     console.log(attempt(() => m.idiv(0, 0)));\n\
     console.log(attempt(() => m.pipedZero()));\n\
     console.log(attempt(() => m.piped(7, 0)));\n\
     console.log(m.idiv(7, 2), m.idiv(-7, 2), m.idiv(0, 5), m.idiv(7, -2), m.piped(7, 2), m.piped(-7, 2));\n",
  );
  assert_eq!(
    stdout,
    "threw Int.div: division by zero\n\
     threw Int.div: division by zero\n\
     threw Int.div: division by zero\n\
     threw Int.div: division by zero\n\
     threw Int.div: division by zero\n\
     threw Int.div: division by zero\n\
     3 -3 0 -3 3 -3\n",
    "div-by-zero results:\n{stdout}\n{code}"
  );
}

#[test]
fn int_div_is_not_evaluated_when_guarded_out() {
  // HIGH regression: the zero-divisor guard and operand bindings
  // must not hoist out of the enclosing short-circuit/branch —
  // `d != 0 && 10.div(d) > 1` with `d == 0` and the else branch of
  // `if n > 0 { 10.div(n) } else { 7 }` with `n == 0` must not throw.
  // The pipe spelling shares the lowering and is guarded out too.
  let source = "\
export fn guardedAnd(d: Int) -> Bool = d != 0 && 10.div(d) > 1\n\
export fn guardedPipe(d: Int) -> Bool = d != 0 && (d |> 10.div) > 1\n\
export fn branchDiv(n: Int) -> Int = if n > 0 { 10.div(n) } else { 7 }\n\
export fn unguarded(a: Int, b: Int) -> Int = a.div(b)\n";
  let code = emit(source);
  assert!(
    code.contains("Int.div: division by zero"),
    "div emission must carry the zero-divisor guard:\n{code}"
  );
  assert!(!code.contains(".div("), "div must lower away:\n{code}");
  if !has_node() {
    eprintln!("skipping node int-div-short-circuit test: no node on PATH");
    return;
  }
  let stdout = run_node(
    "int-div-short-circuit",
    &code,
    "import * as m from './m.js';\n\
     const attempt = f => { try { return 'value ' + f(); } catch (error) { return 'threw ' + error.message; } };\n\
     console.log(m.guardedAnd(0), m.guardedAnd(2), m.guardedAnd(20));\n\
     console.log(m.guardedPipe(0), m.guardedPipe(2), m.guardedPipe(20));\n\
     console.log(m.branchDiv(0), m.branchDiv(2), m.branchDiv(3));\n\
     console.log(attempt(() => m.unguarded(7, 0)));\n",
  );
  assert_eq!(
    stdout,
    "false true false\n\
     false true false\n\
     7 5 3\n\
     threw Int.div: division by zero\n",
    "guarded-out div results:\n{stdout}\n{code}"
  );
}

#[test]
fn int_div_propagates_through_question_operands() {
  // Regression: an operand whose lowering emits statements (`r?`
  // early-returns from the enclosing function) must not be moved
  // inside the div IIFE arrow — a `return` there would return from
  // the arrow, leaking the Err/None payload into the division.
  // Err/None propagate, Ok/Some divide (and zero still throws),
  // including through the pipe spelling and a statement-emitting
  // `match` operand.
  let source = "\
export fn resultPlus(r: Result<Int, String>) -> Result<Int, String> = Ok((r?).div(2) + 1)\n\
export fn resultDivisor(r: Result<Int, String>) -> Result<Int, String> = Ok(8.div(r?))\n\
export fn resultPipe(r: Result<Int, String>) -> Result<Int, String> = Ok(r? |> 8.div)\n\
export fn optionPlus(o: Option<Int>) -> Option<Int> = Some((o?).div(2) + 1)\n\
export fn optionDivisor(o: Option<Int>) -> Option<Int> = Some(8.div(o?))\n\
export fn branchDiv(flag: Bool, r: Result<Int, String>) -> Result<Int, String> = if flag { Ok((r?).div(2)) } else { Ok(7) }\n\
export fn matchDiv(o: Option<Int>) -> Int = (match o { Some(v) => v, None => 0 }).div(2)\n\
export fn plainDiv(a: Int, b: Int) -> Int = a.div(b)\n";
  let code = emit(source);
  assert!(
    code.contains("Int.div: division by zero"),
    "div emission must carry the zero-divisor guard:\n{code}"
  );
  assert!(!code.contains(".div("), "div must lower away:\n{code}");
  if !has_node() {
    eprintln!("skipping node int-div-propagate test: no node on PATH");
    return;
  }
  let stdout = run_node(
    "int-div-propagate",
    &code,
    "import * as m from './m.js';\n\
     const attempt = f => { try { return 'value ' + f(); } catch (error) { return 'threw ' + error.message; } };\n\
     const ok = v => ({ ok: true, value: v });\n\
     const err = e => ({ ok: false, error: e });\n\
     console.log(JSON.stringify(m.resultPlus(err('bad'))), JSON.stringify(m.resultPlus(ok(7))));\n\
     console.log(JSON.stringify(m.resultDivisor(err('bad'))), JSON.stringify(m.resultDivisor(ok(2))));\n\
     console.log(attempt(() => m.resultDivisor(ok(0))));\n\
     console.log(JSON.stringify(m.resultPipe(err('bad'))), JSON.stringify(m.resultPipe(ok(2))));\n\
     console.log(m.optionPlus(undefined), m.optionPlus(7));\n\
     console.log(m.optionDivisor(undefined), m.optionDivisor(2));\n\
     console.log(attempt(() => m.optionDivisor(0)));\n\
     console.log(JSON.stringify(m.branchDiv(false, err('bad'))), JSON.stringify(m.branchDiv(true, err('bad'))), JSON.stringify(m.branchDiv(true, ok(7))));\n\
     console.log(m.matchDiv(undefined), m.matchDiv(7));\n\
     console.log(m.plainDiv(7, 2), attempt(() => m.plainDiv(7, 0)));\n",
  );
  assert_eq!(
    stdout,
    "{\"ok\":false,\"error\":\"bad\"} {\"ok\":true,\"value\":4}\n\
     {\"ok\":false,\"error\":\"bad\"} {\"ok\":true,\"value\":4}\n\
     threw Int.div: division by zero\n\
     {\"ok\":false,\"error\":\"bad\"} {\"ok\":true,\"value\":4}\n\
     undefined 4\n\
     undefined 4\n\
     threw Int.div: division by zero\n\
     {\"ok\":true,\"value\":7} {\"ok\":false,\"error\":\"bad\"} {\"ok\":true,\"value\":3}\n\
     0 3\n\
     3 threw Int.div: division by zero\n",
    "div propagate results:\n{stdout}\n{code}"
  );
}

#[test]
fn int_from_spread_argument_is_rejected() {
  // Finding #6: `Int::from(...xs)` must not silently lower the
  // spread collection as the single `Number` argument.
  let source = "export fn f(xs: Array<Number>) -> Option<Int> = Int::from(...xs)\n";
  let (db, package, file) = module(source);
  let rendered: String = togi_types::module_diagnostics(&db, package, file)
    .iter()
    .map(|d| d.render("m.tg", source))
    .collect();
  assert!(
    rendered.contains("togi/type-mismatch") && rendered.contains("spread"),
    "expected a spread-argument diagnostic, got:\n{rendered}"
  );
}

#[test]
fn unsafe_int_literals_in_negative_and_nested_patterns_fail() {
  // Finding #5: signed and nested pattern literals are checked too.
  for source in [
    "export fn f(x: Int) -> Int = match x {\n  -9007199254740993 => 1\n  _ => 0\n}\n",
    "export fn f(xs: Array<Int>) -> Int = match xs {\n  [9007199254740993] => 1\n  _ => 0\n}\n",
    "export fn f(o: Option<Int>) -> Int = match o {\n  Some(9007199254740993) => 1\n  _ => 0\n}\n",
    "export fn f() -> Int = -9007199254740993\n",
  ] {
    let (db, package, file) = module(source);
    let rendered: String = togi_types::module_diagnostics(&db, package, file)
      .iter()
      .map(|d| d.render("m.tg", source))
      .collect();
    assert!(
      rendered.contains("togi/int-expected"),
      "expected an int-expected diagnostic for {source:?}, got:\n{rendered}"
    );
  }
  // The boundary inside a nested pattern is fine.
  let ok_source =
    "export fn f(o: Option<Int>) -> Int = match o {\n  Some(9007199254740991) => 1\n  _ => 0\n}\n";
  let (db, package, file) = module(ok_source);
  let diagnostics = togi_types::module_diagnostics(&db, package, file);
  assert!(
    diagnostics.is_empty(),
    "MAX_SAFE_INTEGER in a nested pattern must be accepted, got:\n{}",
    diagnostics
      .iter()
      .map(|d| d.render("m.tg", ok_source))
      .collect::<String>()
  );
}

#[test]
fn rounding_method_with_extra_argument_fails_typecheck() {
  let source = "export fn f() -> Int = (3.7).floor(1)\n";
  let (db, package, file) = module(source);
  let rendered: String = togi_types::module_diagnostics(&db, package, file)
    .iter()
    .map(|d| d.render("m.tg", source))
    .collect();
  assert!(
    rendered.contains("togi/type-mismatch") && rendered.contains("expected 0 arguments"),
    "expected an arity diagnostic, got:\n{rendered}"
  );
}
