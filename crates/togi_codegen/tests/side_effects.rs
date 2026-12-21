//! ADR-0016: a module is effectful-at-import only when its
//! top-level statements (or `export default`) perform effects;
//! declarations and merely-defined closures do not count.

use togi_db::{Database, Package, SourceFile};
use togi_syntax::FileKind;

fn effectful(source: &str) -> bool {
  let db = Database::default();
  let file = SourceFile::new(&db, "m.tg".to_owned(), source.to_owned(), FileKind::Tg);
  let package = Package::new(&db, String::new(), vec![file]);
  let diagnostics = togi_types::module_diagnostics(&db, package, file);
  assert!(
    diagnostics.is_empty(),
    "source must compile cleanly, got:\n{}",
    diagnostics
      .iter()
      .map(|d| d.render("m.tg", source))
      .collect::<String>()
  );
  togi_codegen::module_has_effectful_top_level(&db, package, file)
}

#[test]
fn declarations_and_pure_top_level_are_not_effectful() {
  assert!(!effectful("export fn pure(x: Int) -> Int = x + 1\n"));
  assert!(!effectful("let answer: Int = 42\n"));
  assert!(!effectful(
    "fn touch() -> Int with Js = 1\n\
     export fn pure(x: Int) -> Int = x + 1\n"
  ));
  // A closure defined at top level performs nothing until called.
  assert!(!effectful(
    "let greet = () => console.log('hi')\n\nexport fn pure(x: Int) -> Int = x + 1\n"
  ));
}

#[test]
fn effectful_top_level_code_counts() {
  assert!(effectful("console.log('hi')\n"));
  assert!(effectful("let answer: Int = 42\nconsole.log(answer)\n"));
  // Calling an effectful helper at top level runs its effects.
  assert!(effectful("fn touch() -> Int with Js = 1\n\ntouch()\n"));
}
