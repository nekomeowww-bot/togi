//! ADR-0016 emission consequence: exported functions whose effect
//! row is empty carry `/* @__NO_SIDE_EFFECTS__ */` in the emitted
//! JavaScript and `.d.ts`; effectful or private ones do not.

use togi_db::{Database, Package, SourceFile};
use togi_syntax::FileKind;

fn module(source: &str) -> (Database, Package, SourceFile) {
  let db = Database::default();
  let file = SourceFile::new(&db, "m.tg".to_owned(), source.to_owned(), FileKind::Tg);
  let package = Package::new(&db, String::new(), vec![file]);
  (db, package, file)
}

fn assert_clean(db: &Database, package: Package, file: SourceFile, source: &str) {
  let diagnostics = togi_types::module_diagnostics(db, package, file);
  assert!(
    diagnostics.is_empty(),
    "source must compile cleanly, got:\n{}",
    diagnostics
      .iter()
      .map(|d| d.render("m.tg", source))
      .collect::<String>()
  );
}

#[test]
fn js_free_export_is_annotated_in_js_and_dts() {
  let source = "export fn pure(x: Int) -> Int = x + 1\n\
    export fn impure(x: Int) -> Int with Js = x + 1\n\
    fn privatePure(x: Int) -> Int = x + 2\n";
  let (db, package, file) = module(source);
  assert_clean(&db, package, file, source);
  let code = togi_codegen::emit_js(&db, package, file)
    .code
    .expect("emission must produce code");
  assert_eq!(
    code.matches("@__NO_SIDE_EFFECTS__").count(),
    1,
    "only the Js-free export is annotated:\n{code}"
  );
  assert!(
    code.contains("/* @__NO_SIDE_EFFECTS__ */\nexport function pure("),
    "annotation sits on the pure export:\n{code}"
  );
  let dts = togi_dts::emit_dts(&db, package, file).expect("dts emitted");
  assert_eq!(
    dts.matches("@__NO_SIDE_EFFECTS__").count(),
    1,
    "only the Js-free export is annotated in the .d.ts:\n{dts}"
  );
  assert!(
    dts.contains("/* @__NO_SIDE_EFFECTS__ */\nexport function pure("),
    "annotation sits on the pure export declaration:\n{dts}"
  );
}

#[test]
fn extern_is_some_emits_loose_null_test_not_a_call() {
  // G3(c) / audit #6: `isSome()`/`isNone()` on an `Extern`
  // receiver are recorded intrinsics, so codegen emits the loose
  // `!= null` / `== null` tests (correct for a JavaScript `null`
  // absence and an `undefined` one) instead of a literal
  // `el.isSome()` member call.
  let source = "export fn f() -> String with Js {\n\
    \x20 let el = document.getElementById('root')\n\
    \x20 if el.isSome() { el.id } else { 'no' }\n\
    }\n\
    export fn g() -> String with Js {\n\
    \x20 let el = document.getElementById('root')\n\
    \x20 if el.isNone() { return 'no' }\n\
    \x20 el.id\n\
    }\n";
  let (db, package, file) = module(source);
  assert_clean(&db, package, file, source);
  let code = togi_codegen::emit_js(&db, package, file)
    .code
    .expect("emission must produce code");
  assert!(code.contains("!= null"), "isSome guard:\n{code}");
  assert!(code.contains("== null"), "isNone guard:\n{code}");
  assert!(
    !code.contains(".isSome()") && !code.contains(".isNone()"),
    "no literal predicate call may reach JavaScript:\n{code}"
  );
}

#[test]
fn extern_unwrap_or_emits_null_test_not_a_call() {
  // `unwrapOr` on an `Extern` receiver (`url.searchParams.get`
  // returns `string | null` in JavaScript) is recorded as an
  // intrinsic, so codegen emits the loose `== null` defaulting
  // conditional instead of a literal `.unwrapOr(…)` member call,
  // which JavaScript values do not have.
  let source = "export fn f() -> String with Js {\n\
    \x20 let url = new URL('http://example.com/?id=7')\n\
    \x20 url.searchParams.get('id').unwrapOr('t0')\n\
    }\n";
  let (db, package, file) = module(source);
  assert_clean(&db, package, file, source);
  let code = togi_codegen::emit_js(&db, package, file)
    .code
    .expect("emission must produce code");
  assert!(
    code.contains("== null"),
    "null-default conditional:\n{code}"
  );
  assert!(
    !code.contains(".unwrapOr("),
    "no literal unwrapOr call may reach JavaScript:\n{code}"
  );
}
