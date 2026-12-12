//! Parser spec tests: every file under `fixtures/ok` must parse without
//! diagnostics and every file under `fixtures/err` with at least one. Each
//! fixture's tree and diagnostics are snapshotted, and every tree must print back
//! to its input byte for byte. Adding a test means adding a file.

use std::{fmt::Write, fs, path::Path};

use togi_syntax::{FileKind, parse};

fn file_kind(path: &Path) -> FileKind {
  path
    .extension()
    .and_then(|it| it.to_str())
    .and_then(FileKind::from_extension)
    .expect("fixtures are .tg or .tgx files")
}

#[test]
fn fixtures() {
  insta::glob!("fixtures/{ok,err}/*.{tg,tgx}", |path| {
    let source = fs::read_to_string(path).unwrap();
    let parse = parse(&source, file_kind(path));

    assert_eq!(
      parse.syntax().to_string(),
      source,
      "the tree must keep every byte"
    );
    let expect_errors = path.parent().is_some_and(|dir| dir.ends_with("err"));
    assert_eq!(
      parse.has_errors(),
      expect_errors,
      "{}: {:#?}",
      path.display(),
      parse.diagnostics()
    );

    let name = path.file_name().unwrap().to_string_lossy();
    let mut snapshot = format!("{:#?}", parse.syntax());
    if parse.has_errors() {
      snapshot.push_str("\n## Diagnostics\n\n");
      for diagnostic in parse.diagnostics() {
        write!(snapshot, "{}", diagnostic.render(&name, &source)).unwrap();
        // Fixes travel beside the diagnostic rather than inside it, so the
        // snapshot spells them out after the rendered diagnostic.
        for fix in diagnostic.fixes() {
          write!(snapshot, "fix: {}\n", fix.message).unwrap();
          for edit in &fix.edits {
            let (start, end) = (
              usize::from(edit.range.start()),
              usize::from(edit.range.end()),
            );
            write!(
              snapshot,
              "  {:?}: {:?} -> {:?}\n",
              edit.range,
              &source[start .. end],
              edit.replacement
            )
            .unwrap();
          }
        }
      }
    }
    insta::with_settings!({ description => source.as_str(), omit_expression => true }, {
      insta::assert_snapshot!(snapshot);
    });
  });
}
