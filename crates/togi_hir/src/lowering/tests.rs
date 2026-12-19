use std::sync::{Arc, Mutex};

use togi_db::{Package, SourceFile};
use togi_syntax::FileKind;

use super::{decode_string_literal, function_body, module_exports};
use crate::ItemId;

/// A database that records salsa events, for the backdating test.
#[salsa::db]
#[derive(Clone)]
struct EventDatabase {
  storage: salsa::Storage<Self>,
  log: Arc<Mutex<Vec<String>>>,
}

impl Default for EventDatabase {
  fn default() -> Self {
    let log = Arc::new(Mutex::new(Vec::new()));
    Self {
      storage: salsa::Storage::new(Some(Box::new({
        let log = log.clone();
        move |event| {
          log
            .lock()
            .expect("log lock")
            .push(format!("{:?}", event.kind));
        }
      }))),
      log,
    }
  }
}

#[salsa::db]
impl togi_db::Db for EventDatabase {}

#[salsa::db]
impl salsa::Database for EventDatabase {}

impl EventDatabase {
  fn clear_log(&self) {
    self.log.lock().expect("log lock").clear();
  }

  fn will_execute(&self) -> Vec<String> {
    self
      .log
      .lock()
      .expect("log lock")
      .iter()
      .filter(|entry| entry.contains("WillExecute"))
      .cloned()
      .collect()
  }
}

/// A consumer of the plain (position-free) `function_body` only: if the
/// plain body backdates, this never re-executes.
#[salsa::tracked(returns(clone))]
fn param_names(db: &dyn togi_db::Db, file: SourceFile, item: ItemId) -> Vec<String> {
  function_body(db, file, item)
    .params
    .iter()
    .map(|param| param.name.clone())
    .collect()
}

#[test]
fn comment_only_edit_backdates_plain_queries() {
  use salsa::Setter as _;

  let mut db = EventDatabase::default();
  let file = SourceFile::new(
    &db,
    "m.tg".to_owned(),
    "export fn greet(name) = name\ngreet('x')\n".to_owned(),
    FileKind::Tg,
  );
  let package = Package::new(&db, String::new(), vec![file]);
  let tree = crate::module_item_tree(&db, file);
  let item = tree.items[0].id();
  assert_eq!(param_names(&db, file, item), ["name"]);
  assert_eq!(module_exports(&db, package, file).names, ["greet"]);

  db.clear_log();
  // A comment above the function shifts every CST range below it but
  // changes no position-free HIR.
  file
    .set_text(&mut db)
    .to("// just a comment\nexport fn greet(name) = name\ngreet('x')\n".to_owned());

  assert_eq!(param_names(&db, file, item), ["name"]);
  assert_eq!(module_exports(&db, package, file).names, ["greet"]);
  let executed = db.will_execute();
  assert!(
    !executed.iter().any(|entry| entry.contains("param_names")),
    "param_names re-executed past the backdated plain body: {executed:?}"
  );
  assert!(
    !executed
      .iter()
      .any(|entry| entry.contains("module_exports")),
    "module_exports re-executed past the backdated plain tree: {executed:?}"
  );
  assert!(
    executed
      .iter()
      .any(|entry| entry.contains("module_item_tree_with_source_map")
        || entry.contains("function_body_with_source_map")),
    "the source-map queries should have re-checked after the edit: {executed:?}"
  );
}

/// Ticket 06 / ADR-0035: editing one module's function body must not
/// re-execute `module_exports` — neither the edited module's own (its
/// item tree is position-free and backdates) nor an importer's that
/// re-exports from it (its expansion reads only that backdated tree).
#[test]
fn body_edit_does_not_reexecute_module_exports() {
  use salsa::Setter as _;

  let mut db = EventDatabase::default();
  let exporter = SourceFile::new(
    &db,
    "a.tg".to_owned(),
    "export fn greet(name) = 'hello ' + name\n".to_owned(),
    FileKind::Tg,
  );
  let importer = SourceFile::new(
    &db,
    "b.tg".to_owned(),
    "export { greet } from './a.tg'\nexport fn wrap() = greet('x')\n".to_owned(),
    FileKind::Tg,
  );
  let package = Package::new(&db, String::new(), vec![exporter, importer]);
  assert_eq!(module_exports(&db, package, exporter).names, ["greet"]);
  assert_eq!(module_exports(&db, package, importer).names, [
    "greet", "wrap"
  ]);

  db.clear_log();
  exporter
    .set_text(&mut db)
    .to("export fn greet(name) = 'hi ' + name\n".to_owned());

  assert_eq!(module_exports(&db, package, exporter).names, ["greet"]);
  assert_eq!(module_exports(&db, package, importer).names, [
    "greet", "wrap"
  ]);
  let executed = db.will_execute();
  assert!(
    !executed
      .iter()
      .any(|entry| entry.contains("module_exports")),
    "module_exports re-executed after a body-only edit: {executed:?}"
  );
  assert!(
    executed
      .iter()
      .any(|entry| entry.contains("module_item_tree_with_source_map")),
    "the edited module's tree should still have re-checked: {executed:?}"
  );
}

#[test]
fn decodes_plain_strings() {
  assert_eq!(decode_string_literal("'plain'"), "plain");
  assert_eq!(decode_string_literal("'it\\'s'"), "it's");
  assert_eq!(
    decode_string_literal("'escaped \\{brace}'"),
    "escaped {brace}"
  );
  assert_eq!(decode_string_literal("''"), "");
  assert_eq!(decode_string_literal(r"'a\nb\t\\'"), "a\nb\t\\");
  assert_eq!(decode_string_literal(r"'Aé'"), "Aé");
  assert_eq!(decode_string_literal(r#"'\r\0\"\}'"#), "\r\0\"}");
}

#[test]
fn decodes_raw_and_multiline_strings() {
  // Raw strings keep their text exactly: no escapes, no interpolation.
  assert_eq!(decode_string_literal(r"r'a\n{x}'"), r"a\n{x}");
  assert_eq!(decode_string_literal(r"r#'it's'#"), "it's");
  assert_eq!(decode_string_literal(r"r##'a '# b'##"), "a '# b");
  // Multi-line strings lose the opening line break and the closing
  // indentation (blank lines are emptied, extra indentation stays).
  assert_eq!(decode_string_literal("'''\n  a\n  b\n  '''"), "a\nb");
  assert_eq!(
    decode_string_literal("'''\n  a\n\n    b\n  '''"),
    "a\n\n  b"
  );
  assert_eq!(decode_string_literal("r'''\n  a\\b\n  '''"), "a\\b");
  assert_eq!(decode_string_literal("'''\n  '''"), "");
  // Under-indented lines keep their text (and are reported in lowering).
  assert_eq!(decode_string_literal("'''\n  a\nbad\n  '''"), "a\nbad");
}
