//! The `--types` dump, snapshotted per fixture: every signature and
//! `let` binding type is visible in review (`togi check --types`).

use std::{fs, path::Path};

use togi_db::{Database, Package, SourceFile};
use togi_syntax::FileKind;

fn module(path: &Path, source: &str) -> (Database, Package, SourceFile) {
  let db = Database::default();
  let name = path.file_name().unwrap().to_string_lossy().into_owned();
  let file = SourceFile::new(&db, name, source.to_owned(), FileKind::Tg);
  let package = Package::new(&db, String::new(), vec![file]);
  (db, package, file)
}

#[test]
fn types_dump_fixtures() {
  insta::glob!("fixtures/types/*.tg", |path| {
    let source = fs::read_to_string(path).unwrap();
    let (db, package, file) = module(path, &source);
    let diagnostics = togi_types::module_diagnostics(&db, package, file);
    assert!(
      diagnostics.is_empty(),
      "{} must type-check cleanly, got:\n{}",
      path.display(),
      diagnostics
        .iter()
        .map(|diagnostic| diagnostic.render("types.tg", &source))
        .collect::<String>()
    );
    let dump = togi_types::dump_types(&db, package, file);
    insta::with_settings!({ description => source.as_str(), omit_expression => true }, {
      insta::assert_snapshot!(dump);
    });
  });
}
