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
