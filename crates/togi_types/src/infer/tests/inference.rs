use togi_db::{Database, Package, SourceFile};
use togi_syntax::FileKind;

use super::super::dump_types;

#[test]
fn generic_call_infers_the_argument_type() {
  let source = "fn id<T>(x: T) -> T = x\n\nlet picked = id('a')\n";
  let db = Database::default();
  let file = SourceFile::new(&db, "m.tg".to_owned(), source.to_owned(), FileKind::Tg);
  let package = Package::new(&db, String::new(), vec![file]);
  let dump = dump_types(&db, package, file);
  assert!(dump.contains("let picked: String"), "{dump}");
}

/// S20 N20: one generic function instantiated twice in one body
/// (`id(1)` and `id('a')`) gets a fresh instantiation per use.
#[test]
fn diverging_if_branch_unifies_with_sibling() {
  use super::check;

  // #16: a branch that diverges (`return`/panic-shaped) has type
  // `Never` and unifies with the sibling branch's type, in either
  // position, without a spurious `expected (), found Int`.
  for source in [
    "fn f(flag: Bool) -> Int {\n  let x = if flag { return 99 } else { 42 }\n  x\n}\n",
    "fn f(flag: Bool) -> Int {\n  let x = if flag { 42 } else { return 99 }\n  x\n}\n",
    "fn f(flag: Bool) -> Int {\n  let x = if flag { panic('no') } else { 42 }\n  x\n}\n",
    "fn f(flag: Bool) -> Int {\n  let x: Int = if flag { return 99 } else { 42 }\n  x\n}\n",
    "fn f(o: Option<Int>) -> Int {\n  let x = match o { Some(v) => v, None => return 0 }\n  x\n}\n",
  ] {
    let diagnostics = check(source);
    assert!(diagnostics.is_empty(), "{source}: {diagnostics:?}");
  }
  // A genuine branch disagreement still mismatches.
  let diagnostics =
    check("fn f(flag: Bool) -> Int {\n  let x = if flag { 's' } else { 42 }\n  x\n}\n");
  assert!(
    diagnostics.iter().any(|d| d.contains("togi/type-mismatch")),
    "{diagnostics:?}"
  );
}

#[test]
fn js_global_classes_are_usable_as_type_annotations() {
  use super::check;

  // #7: Web/DOM/JS global classes resolve in type positions (extern
  // types), not only as constructor values.
  for source in [
    "fn f(r: Request) -> Int = 0\n",
    "fn f(r: Response, h: Headers) -> Int = 0\n",
    "fn f(u: URL, c: AbortController, e: Error) -> Int = 0\n",
    "fn f(re: RegExp, d: Date, el: HTMLElement) -> Int = 0\n",
    "fn f(s: ReadableStream, w: WritableStream, t: TransformStream) -> Int = 0\n",
    "fn f(r: Request) -> Request = r\n",
    "struct Box { req: Request }\nfn f(b: Box) -> Int = 0\n",
    "type H = Headers\nfn f(h: H) -> Int = 0\n",
  ] {
    let diagnostics = check(source);
    assert!(
      !diagnostics
        .iter()
        .any(|d| d.contains("togi/unresolved-type")),
      "{source}: {diagnostics:?}"
    );
  }
}

#[test]
fn generic_fn_instantiates_twice_in_one_body() {
  use super::check;

  let diagnostics = check("fn id<T>(x: T) -> T = x\nfn use() -> Int = id(1) + id('a').length\n");
  assert!(diagnostics.is_empty(), "{diagnostics:?}");
}

#[test]
fn dump_shows_inferred_types() {
  let source = "fn double(x: Int) = x * 2\n\nlet y: Int = double(21)\n";
  let db = Database::default();
  let file = SourceFile::new(&db, "m.tg".to_owned(), source.to_owned(), FileKind::Tg);
  let package = Package::new(&db, String::new(), vec![file]);
  let dump = dump_types(&db, package, file);
  assert!(dump.contains("fn double(x: Int) -> Int"), "{dump}");
  assert!(dump.contains("let y: Int"), "{dump}");
}

#[test]
fn let_mut_reassignment_widens_by_join() {
  // ADR-0017: an inferred `let mut` takes the join of its
  // assignments (`Int` then `Number` widens to `Number`, in both
  // orders, also across a branch); a written annotation is the
  // contract and never widens, and an incompatible assignment
  // still mismatches.
  use super::check;

  let diagnostics = check("fn g() -> Number {\n  let mut x = 1\n  x = 2.5\n  x\n}\n");
  assert!(diagnostics.is_empty(), "{diagnostics:?}");
  let diagnostics = check("fn g() -> Number {\n  let mut x = 1.5\n  x = 2\n  x\n}\n");
  assert!(diagnostics.is_empty(), "{diagnostics:?}");
  let diagnostics =
    check("fn g(b: Bool) -> Number {\n  let mut x = 1\n  if b { x = 2.5 }\n  x\n}\n");
  assert!(diagnostics.is_empty(), "{diagnostics:?}");
  let diagnostics = check("fn g() -> Number {\n  let mut x: Int = 1\n  x = 2.5\n  x\n}\n");
  assert!(
    diagnostics
      .iter()
      .any(|d| d.contains("togi/type-mismatch") && d.contains("expected Int, found Number")),
    "{diagnostics:?}"
  );
  let diagnostics = check("fn g() -> Number {\n  let mut x: Number = 1\n  x = 's'\n  x\n}\n");
  assert!(
    diagnostics
      .iter()
      .any(|d| d.contains("togi/type-mismatch") && d.contains("expected Number, found String")),
    "{diagnostics:?}"
  );
  let diagnostics = check("fn g() -> String {\n  let mut x = 1\n  x = 's'\n  x\n}\n");
  assert!(
    diagnostics
      .iter()
      .any(|d| d.contains("togi/type-mismatch") && d.contains("expected Int, found String")),
    "{diagnostics:?}"
  );
}
