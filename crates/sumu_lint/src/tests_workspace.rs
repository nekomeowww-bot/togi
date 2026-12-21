//! Workspace rules (`sumu/dead-code`, `sumu/barrel-reexport`,
//! ADR-0031): package-level tests over a real on-disk
//! `package.json`, since the roots are read from the package root.

use togi_syntax::FileKind;

use super::{BARREL_REEXPORT_CODE, DEAD_CODE_CODE, LintConfig};

/// Builds a lint package rooted at a fresh temp directory holding
/// `package_json`, with `files` as its (path, source) members.
/// Returns the database and the per-file lint results. The temp
/// directory is removed before returning.
fn lint_package(
  name: &str,
  package_json: Option<&str>,
  files: &[(&str, &str)],
) -> Vec<(String, Vec<super::LintDiagnostic>)> {
  let dir = std::env::temp_dir().join(format!(
    "sumu-lint-workspace-{}-{}",
    name,
    std::process::id()
  ));
  let _ = std::fs::remove_dir_all(&dir);
  std::fs::create_dir_all(&dir).unwrap();
  if let Some(package_json) = package_json {
    std::fs::write(dir.join("package.json"), package_json).unwrap();
  }
  let db = togi_db::Database::default();
  let source_files: Vec<_> = files
    .iter()
    .map(|(path, source)| {
      togi_db::SourceFile::new(&db, (*path).to_owned(), (*source).to_owned(), FileKind::Tg)
    })
    .collect();
  let package = togi_db::Package::new(
    &db,
    dir.to_string_lossy().into_owned(),
    source_files.clone(),
  );
  let results = super::lint_files(&db, package, &source_files, &LintConfig::default())
    .into_iter()
    .map(|(file, diags)| (file.path(&db).to_owned(), diags))
    .collect();
  let _ = std::fs::remove_dir_all(&dir);
  results
}

fn with_code<'a>(
  results: &'a [(String, Vec<super::LintDiagnostic>)],
  path: &str,
  code: &str,
) -> Vec<&'a super::LintDiagnostic> {
  results
    .iter()
    .filter(|(file, _)| file == path)
    .flat_map(|(_, diags)| diags.iter())
    .filter(|diag| diag.code == code)
    .collect()
}

#[test]
fn dead_code_flags_export_unreachable_from_roots() {
  let results = lint_package(
    "dead",
    Some(
      "{\"name\":\"pkg\",\"exports\":{\".\":\"./src/index.tg\"},\
       \"bin\":\"./src/index.tg\"}",
    ),
    &[
      ("src/index.tg", "export fn used() -> Int = 1\n"),
      ("src/dead.tg", "export fn unreachable() -> Int = 2\n"),
    ],
  );
  let dead = with_code(&results, "src/dead.tg", DEAD_CODE_CODE);
  assert_eq!(dead.len(), 1, "{results:?}");
  assert!(dead[0].message.contains("unreachable"), "{dead:?}");
  // The root module's own export is the public surface: clean.
  assert_eq!(
    with_code(&results, "src/index.tg", DEAD_CODE_CODE),
    Vec::<&super::LintDiagnostic>::new()
  );
}

#[test]
fn dead_code_reachable_import_is_clean() {
  let results = lint_package(
    "reachable",
    Some("{\"name\":\"pkg\",\"exports\":{\".\":\"./src/index.tg\"}}"),
    &[
      (
        "src/index.tg",
        "import { helper } from './helper.tg'\nexport fn main() -> Int = helper()\n",
      ),
      ("src/helper.tg", "export fn helper() -> Int = 1\n"),
    ],
  );
  assert!(
    results
      .iter()
      .all(|(_, diags)| diags.iter().all(|d| d.code != DEAD_CODE_CODE)),
    "{results:?}"
  );
}

#[test]
fn dead_code_test_files_are_roots() {
  // ADR-0031: tests are roots alongside `exports`/`bin`. A helper
  // used only by a `test/` file (and that file's own export) is
  // clean, as is an export in a file containing a `#[test]` item;
  // a genuinely unreachable export still warns.
  let results = lint_package(
    "testroots",
    Some("{\"name\":\"pkg\",\"exports\":{\".\":\"./src/index.tg\"}}"),
    &[
      ("src/index.tg", "export fn used() -> Int = 1\n"),
      ("src/helper.tg", "export fn helper() -> Int = 2\n"),
      (
        "test/helper_test.tg",
        "import { helper } from '../src/helper.tg'\n\
         export fn helperTest() -> Int = helper()\n\
         #[test]\nfn itWorks() -> Int = helperTest()\n",
      ),
      (
        "src/unit.tg",
        "export fn unit() -> Int = 3\n#[test]\nfn checksUnit() -> Int = unit()\n",
      ),
      ("src/dead.tg", "export fn unreachable() -> Int = 4\n"),
    ],
  );
  for clean in ["test/helper_test.tg", "src/helper.tg", "src/unit.tg"] {
    assert_eq!(
      with_code(&results, clean, DEAD_CODE_CODE),
      Vec::<&super::LintDiagnostic>::new(),
      "{clean} must be clean: {results:?}"
    );
  }
  let dead = with_code(&results, "src/dead.tg", DEAD_CODE_CODE);
  assert_eq!(dead.len(), 1, "{results:?}");
}

#[test]
fn dead_code_silent_without_readable_roots() {
  // No package.json at the root: no roots, no verdict.
  let results = lint_package("noroots", None, &[
    ("src/index.tg", "export fn used() -> Int = 1\n"),
    ("src/dead.tg", "export fn unreachable() -> Int = 2\n"),
  ]);
  assert!(
    results
      .iter()
      .all(|(_, diags)| diags.iter().all(|d| d.code != DEAD_CODE_CODE)),
    "{results:?}"
  );
}

#[test]
fn barrel_warns_when_target_imported_directly() {
  let results = lint_package(
    "barrel",
    Some("{\"name\":\"pkg\",\"exports\":{\".\":\"./src/index.tg\"}}"),
    &[
      ("src/index.tg", "export * from './a.tg'\n"),
      ("src/a.tg", "export fn aFn() -> Int = 1\n"),
      (
        "src/main.tg",
        "import { aFn } from './a.tg'\nexport fn use() -> Int = aFn()\n",
      ),
    ],
  );
  let barrel = with_code(&results, "src/index.tg", BARREL_REEXPORT_CODE);
  assert_eq!(barrel.len(), 1, "{results:?}");
  assert!(barrel[0].message.contains("barrel"), "{barrel:?}");
  // `a.tg` is reachable through the barrel: no dead-code on it.
  assert_eq!(
    with_code(&results, "src/a.tg", DEAD_CODE_CODE),
    Vec::<&super::LintDiagnostic>::new()
  );
}

#[test]
fn barrel_clean_when_target_only_reached_through_barrel() {
  let results = lint_package(
    "barrelclean",
    Some("{\"name\":\"pkg\",\"exports\":{\".\":\"./src/index.tg\"}}"),
    &[
      ("src/index.tg", "export * from './a.tg'\n"),
      ("src/a.tg", "export fn aFn() -> Int = 1\n"),
      (
        "src/main.tg",
        "import { aFn } from './index.tg'\nexport fn use() -> Int = aFn()\n",
      ),
    ],
  );
  assert!(
    results
      .iter()
      .all(|(_, diags)| diags.iter().all(|d| d.code != BARREL_REEXPORT_CODE)),
    "{results:?}"
  );
}
