//! ADR-0004 (`Unknown` soundness) and ADR-0032 (`#[test]`
//! hermeticity): an undecoded `Unknown` value must be rejected where
//! a concrete type is used, while `Extern` keeps passing through
//! the interim JavaScript hole unchanged; and a `#[test]` function
//! must declare the effects it performs, even when private.

use togi_db::{Database, Diagnostic, Package, SourceFile};
use togi_syntax::FileKind;

fn diagnostics(source: &str) -> Vec<Diagnostic> {
  let db = Database::default();
  let file = SourceFile::new(&db, "main.tg".to_owned(), source.to_owned(), FileKind::Tg);
  let package = Package::new(&db, String::new(), vec![file]);
  togi_types::module_diagnostics(&db, package, file)
    .into_iter()
    .filter(|diagnostic| !diagnostic.is_warning())
    .collect()
}

fn rendered(source: &str) -> String {
  diagnostics(source)
    .iter()
    .map(|diagnostic| diagnostic.render("main.tg", source))
    .collect()
}

fn assert_has_code(source: &str, code: &str) {
  let found = diagnostics(source);
  assert!(
    found.iter().any(|d| d.code() == code),
    "expected a {code} diagnostic for {source:?}, got:\n{}",
    rendered(source)
  );
}

fn assert_clean(source: &str) {
  let found = diagnostics(source);
  assert!(
    found.is_empty(),
    "expected no diagnostics for {source:?}, got:\n{}",
    rendered(source)
  );
}

#[test]
fn unknown_arithmetic_is_rejected() {
  // ADR-0004: `u + 1` on an undecoded `Unknown` is a type error,
  // whichever side the `Unknown` is on.
  assert_has_code("fn f(u: Unknown) -> Int = u + 1\n", "togi/type-mismatch");
  assert_has_code("fn f(u: Unknown) -> Int = 1 + u\n", "togi/type-mismatch");
  assert_has_code("fn f(u: Unknown) -> Int = u * 2\n", "togi/type-mismatch");
  // The `Extern` hole is unchanged: arithmetic on an `Extern`
  // value (here, a JavaScript call result) still passes.
  assert_clean("fn f() -> Int = JSON.parse('1') + 1\n");
}

#[test]
fn unknown_call_is_rejected() {
  // ADR-0004: calling an undecoded `Unknown` is a type error.
  let source = "fn f(u: Unknown) -> Int = u()\n";
  assert_has_code(source, "togi/type-mismatch");
  assert!(
    rendered(source).contains("expected a function, found Unknown"),
    "{source:?}:\n{}",
    rendered(source)
  );
  // The `Extern` hole is unchanged: calling an `Extern` value
  // still passes.
  assert_clean("fn f() -> Int = JSON.parse('1')()\n");
}

#[test]
fn unknown_member_access_is_rejected() {
  // ADR-0004: member access on an undecoded `Unknown` is a type
  // error, both for a plain field and for an Option/Result method.
  let method = "fn f(u: Unknown) -> Int = u.unwrap()\n";
  assert_has_code(method, "togi/type-mismatch");
  assert!(
    rendered(method).contains("Unknown"),
    "{method:?}:\n{}",
    rendered(method)
  );
  let plain = "fn f(u: Unknown) -> Int = u.foo\n";
  assert_has_code(plain, "togi/type-mismatch");
  // The `Extern` hole is unchanged: member access on an `Extern`
  // value still passes.
  assert_clean("fn f() -> Int = JSON.parse('1').foo\n");
  assert_clean("fn f() -> Int = JSON.parse('1').unwrap()\n");
}

#[test]
fn unknown_index_is_rejected() {
  // ADR-0004: an undecoded `Unknown` cannot index an array — an
  // index must be an `Int`.
  assert_has_code(
    "fn f(arr: Array<Int>, u: Unknown) -> Int = arr[u]\n",
    "togi/int-expected",
  );
  // The `Extern` hole is unchanged: an `Extern` index still passes.
  assert_clean("fn f(arr: Array<Int>) -> Int = arr[JSON.parse('1')]\n");
  assert_clean("fn f(arr: Array<Int>) -> Int = arr[0]\n");
}

#[test]
fn test_function_performing_js_without_declaring_it_is_rejected() {
  // ADR-0032: a private `#[test]` is hermetic by default; touching
  // `Js` without `with Js` is a missing-effects error.
  let source = "#[test]\nfn touches_js() {\n  console.log('hi')\n}\n";
  assert_has_code(source, "togi/missing-effects");
}

#[test]
fn test_function_declaring_js_is_accepted() {
  // ADR-0032: saying `with Js` makes the same body legal.
  assert_clean("#[test]\nfn touches_js() with Js {\n  console.log('hi')\n}\n");
  // A pure `#[test]` needs no declaration.
  assert_clean("#[test]\nfn pure() {\n  inspect(1 + 1, '2')\n}\n");
}

#[test]
fn unsafe_int_literal_without_int_expectation_is_rejected() {
  // R1-1: inferred-as-`Int` literals are range-checked everywhere,
  // even with no `Int` expectation.
  for source in [
    "fn f() -> Int {\n  let x = 9007199254740993\n  x\n}\n",
    "fn f() -> Int = +9007199254740993\n",
    "fn f() -> Array<Int> = 0..9007199254740993\n",
    "fn f(x: Int) -> Int = match x {\n  9007199254740993 => 1\n  _ => 0\n}\n",
  ] {
    assert_has_code(source, "togi/int-expected");
  }
  assert_clean("fn f() -> Int {\n  let x = 9007199254740991\n  x\n}\n");
}

#[test]
fn unknown_does_not_leak_through_operators_index_or_iteration() {
  // R1-4: an undecoded `Unknown` is rejected in every concrete use.
  for source in [
    "fn f(u: Unknown) -> Int = -u\n",
    "fn f(u: Unknown) -> Int = +u\n",
    "fn f(u: Unknown) -> Bool = !u\n",
    "fn f(u: Unknown) -> Int {\n  if u { 1 } else { 2 }\n}\n",
    "fn f(u: Unknown) -> Bool = u < 1\n",
    "fn f(u: Unknown) -> Int = u[0]\n",
    "fn f(u: Unknown) -> Int {\n  let mut s = 0\n  for x in u {\n    s += 1\n  }\n  s\n}\n",
    "fn f(u: Unknown) -> Int {\n  let mut x = 1\n  x += u\n  x\n}\n",
  ] {
    assert_has_code(source, "togi/type-mismatch");
  }
  // The `Extern` hole is unchanged in the same positions.
  assert_clean("fn f() -> Int = -JSON.parse('1')\n");
  assert_clean("fn f() -> Int {\n  if JSON.parse('true') { 1 } else { 2 }\n}\n");
}

#[test]
fn ieee_equals_and_rounding_arity_are_checked() {
  // R1-3 / ADR-0025: pure `ieeeEquals(other: Number) -> Bool` on
  // `Number` and `Int`; rounding methods take no arguments.
  assert_clean("fn f(n: Number) -> Bool = n.ieeeEquals(1.5)\n");
  assert_clean("fn f(n: Int) -> Bool = n.ieeeEquals(2)\n");
  assert_clean("fn f(n: Number) -> Int = n.floor()\n");
  assert_has_code("fn f() -> Int = (3.7).floor(1)\n", "togi/type-mismatch");
  assert_has_code(
    "fn f(n: Number) -> Bool = n.ieeeEquals()\n",
    "togi/type-mismatch",
  );
  assert_has_code(
    "fn f(n: Number) -> Bool = n.ieeeEquals(1, 2)\n",
    "togi/type-mismatch",
  );
}
