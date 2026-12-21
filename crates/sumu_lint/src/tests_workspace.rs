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
fn dead_code_built_output_entries_fall_back_to_conventional_source() {
  // `exports`/`bin` naming built output (`dist/index.js`) resolve
  // to no package source file: the conventional source entry
  // (`src/index.tg`) stands in as the root, so its export is the
  // public surface (clean) even though only a test also roots the
  // graph. A genuinely unreachable export still warns.
  let results = lint_package(
    "builtoutput",
    Some(
      "{\"name\":\"pkg\",\"exports\":{\".\":\"./dist/index.js\"},\
       \"bin\":\"./dist/cli.js\"}",
    ),
    &[
      ("src/index.tg", "export fn used() -> Int = 1\n"),
      ("src/dead.tg", "export fn unreachable() -> Int = 2\n"),
      (
        "test/index_test.tg",
        "export fn checks() -> Int = 0\n#[test]\nfn itWorks() -> Int = checks()\n",
      ),
    ],
  );
  assert_eq!(
    with_code(&results, "src/index.tg", DEAD_CODE_CODE),
    Vec::<&super::LintDiagnostic>::new(),
    "conventional source entry must be a root: {results:?}"
  );
  let dead = with_code(&results, "src/dead.tg", DEAD_CODE_CODE);
  assert_eq!(dead.len(), 1, "{results:?}");
}

#[test]
fn dead_code_main_field_source_equivalent_falls_back() {
  // Declared entries name built output and no `src/index.tg` /
  // `src/main.tg` exists, but `main`'s source equivalent
  // (`./dist/tool.js` -> `src/tool.tg`) does: it is the root.
  let results = lint_package(
    "mainfallback",
    Some(
      "{\"name\":\"pkg\",\"exports\":{\".\":\"./dist/index.js\"},\
       \"main\":\"./dist/tool.js\"}",
    ),
    &[
      ("src/tool.tg", "export fn used() -> Int = 1\n"),
      ("src/dead.tg", "export fn unreachable() -> Int = 2\n"),
    ],
  );
  assert_eq!(
    with_code(&results, "src/tool.tg", DEAD_CODE_CODE),
    Vec::<&super::LintDiagnostic>::new(),
    "`main` source equivalent must be a root: {results:?}"
  );
  let dead = with_code(&results, "src/dead.tg", DEAD_CODE_CODE);
  assert_eq!(dead.len(), 1, "{results:?}");
}

#[test]
fn dead_code_declared_entries_without_source_fallback_stay_silent() {
  // `exports` is declared but resolves nowhere and no
  // conventional source entry exists either: the rule stays
  // silent instead of letting the test file become the sole
  // root and condemning every other export as dead.
  let results = lint_package(
    "nofallback",
    Some("{\"name\":\"pkg\",\"exports\":{\".\":\"./dist/index.js\"}}"),
    &[
      ("src/other.tg", "export fn used() -> Int = 1\n"),
      ("src/dead.tg", "export fn unreachable() -> Int = 2\n"),
      (
        "test/other_test.tg",
        "import { used } from '../src/other.tg'\n\
         export fn checks() -> Int = used()\n\
         #[test]\nfn itWorks() -> Int = checks()\n",
      ),
    ],
  );
  assert!(
    results
      .iter()
      .all(|(_, diags)| diags.iter().all(|d| d.code != DEAD_CODE_CODE)),
    "declared-but-unresolvable entries must stay silent: {results:?}"
  );
}

#[test]
fn dead_code_mixed_exports_built_and_source_entries_both_root() {
  // Mixed map: `.` names built output (no source resolves) while
  // `./sub` resolves to source. The conventional source entry
  // stands in for the built entry, unioned with the resolved
  // root: neither entry's export is dead, a helper reachable
  // from the entry stays clean, and a truly dead export warns.
  let results = lint_package(
    "mixedexports",
    Some(
      "{\"name\":\"pkg\",\"exports\":{\".\":\"./dist/index.js\",\
       \"./sub\":\"./src/sub.tg\"}}",
    ),
    &[
      (
        "src/index.tg",
        "import { helper } from './helper.tg'\nexport fn publicApi() -> Int = helper()\n",
      ),
      ("src/sub.tg", "export fn subApi() -> Int = 2\n"),
      ("src/helper.tg", "export fn helper() -> Int = 3\n"),
      ("src/dead.tg", "export fn unreachable() -> Int = 4\n"),
    ],
  );
  for clean in ["src/index.tg", "src/sub.tg", "src/helper.tg"] {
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
fn dead_code_main_only_built_output_entry_is_root() {
  // No `exports`/`bin`: `main` alone declares the entry, and it
  // names built output. The conventional source entry stands in
  // (unioned with the test root), so the entry is not flagged
  // dead merely because only the test rooted the graph.
  let results = lint_package(
    "mainonly",
    Some("{\"name\":\"pkg\",\"main\":\"./dist/index.js\"}"),
    &[
      ("src/index.tg", "export fn publicApi() -> Int = 1\n"),
      ("src/dead.tg", "export fn unreachable() -> Int = 2\n"),
      (
        "test/index_test.tg",
        "export fn checks() -> Int = 0\n#[test]\nfn itWorks() -> Int = checks()\n",
      ),
    ],
  );
  assert_eq!(
    with_code(&results, "src/index.tg", DEAD_CODE_CODE),
    Vec::<&super::LintDiagnostic>::new(),
    "`main`-only built-output entry must be a root: {results:?}"
  );
  let dead = with_code(&results, "src/dead.tg", DEAD_CODE_CODE);
  assert_eq!(dead.len(), 1, "{results:?}");
}

#[test]
fn dead_code_main_only_source_equivalent_stem_is_root() {
  // `main`-only, and no `src/index.tg`/`src/main.tg` exists:
  // `main`'s own source equivalent (`./dist/tool.js` ->
  // `src/tool.tg`, output directory swapped for `src`) is the root.
  let results = lint_package(
    "mainonlystem",
    Some("{\"name\":\"pkg\",\"main\":\"./dist/tool.js\"}"),
    &[
      ("src/tool.tg", "export fn publicApi() -> Int = 1\n"),
      ("src/dead.tg", "export fn unreachable() -> Int = 2\n"),
    ],
  );
  assert_eq!(
    with_code(&results, "src/tool.tg", DEAD_CODE_CODE),
    Vec::<&super::LintDiagnostic>::new(),
    "`main` source equivalent must be a root: {results:?}"
  );
  let dead = with_code(&results, "src/dead.tg", DEAD_CODE_CODE);
  assert_eq!(dead.len(), 1, "{results:?}");
}

#[test]
fn dead_code_asset_export_does_not_trigger_conventional_fallback() {
  // A `./package.json` export names an asset, not built code: it
  // must not root the conventional `src/index.tg`/`src/main.tg`
  // entries. The resolved `./sub` entry is the sole entry root, so
  // the unreachable conventional entries warn as dead.
  let results = lint_package(
    "assetexport",
    Some(
      "{\"name\":\"pkg\",\"exports\":{\".\\/sub\":\"./src/sub.tg\",\
       \".\\/package.json\":\"./package.json\"}}",
    ),
    &[
      ("src/sub.tg", "export fn subApi() -> Int = 1\n"),
      ("src/index.tg", "export fn indexApi() -> Int = 2\n"),
      ("src/main.tg", "export fn mainApi() -> Int = 3\n"),
    ],
  );
  assert_eq!(
    with_code(&results, "src/sub.tg", DEAD_CODE_CODE),
    Vec::<&super::LintDiagnostic>::new(),
    "resolved entry must be a root: {results:?}"
  );
  for dead_path in ["src/index.tg", "src/main.tg"] {
    let dead = with_code(&results, dead_path, DEAD_CODE_CODE);
    assert_eq!(dead.len(), 1, "{dead_path} must warn: {results:?}");
  }
}

#[test]
fn dead_code_asset_in_output_dir_does_not_trigger_fallback() {
  // A non-code extension wins over the output directory: a
  // `./dist/data.json` asset entry never triggers the conventional
  // fallback, even though it lives under `dist/`.
  let results = lint_package(
    "assetindist",
    Some(
      "{\"name\":\"pkg\",\"exports\":{\".\":\"./src/sub.tg\",\
       \"./data\":\"./dist/data.json\"}}",
    ),
    &[
      ("src/sub.tg", "export fn subApi() -> Int = 1\n"),
      ("src/index.tg", "export fn indexApi() -> Int = 2\n"),
    ],
  );
  let dead = with_code(&results, "src/index.tg", DEAD_CODE_CODE);
  assert_eq!(
    dead.len(),
    1,
    "asset entry must not root index: {results:?}"
  );
}

#[test]
fn dead_code_bin_wrapper_mjs_entry_triggers_conventional_fallback() {
  // Decision pinned here: a `.mjs` bin wrapper is built CODE output
  // (code-extension rule, same class as `.js`), so it triggers the
  // conventional fallback even outside `dist/`: `src/index.tg`
  // stands in as the root while a truly dead export still warns.
  let results = lint_package(
    "binwrapper",
    Some(
      "{\"name\":\"pkg\",\"exports\":{\".\":\"./src/sub.tg\"},\
       \"bin\":\"./bin/cli.mjs\"}",
    ),
    &[
      ("src/sub.tg", "export fn subApi() -> Int = 1\n"),
      ("src/index.tg", "export fn indexApi() -> Int = 2\n"),
      ("src/dead.tg", "export fn unreachable() -> Int = 3\n"),
    ],
  );
  assert_eq!(
    with_code(&results, "src/index.tg", DEAD_CODE_CODE),
    Vec::<&super::LintDiagnostic>::new(),
    "`.mjs` bin wrapper must trigger the conventional fallback: {results:?}"
  );
  let dead = with_code(&results, "src/dead.tg", DEAD_CODE_CODE);
  assert_eq!(dead.len(), 1, "{results:?}");
}

#[test]
fn dead_code_conventional_entry_roots_when_nothing_declared() {
  // A readable `package.json` declaring no entry at all roots on
  // the conventional source entry, so the entry stays clean
  // while a truly dead export still warns.
  let results = lint_package("nothingdeclared", Some("{\"name\":\"pkg\"}"), &[
    ("src/index.tg", "export fn publicApi() -> Int = 1\n"),
    ("src/dead.tg", "export fn unreachable() -> Int = 2\n"),
  ]);
  assert_eq!(
    with_code(&results, "src/index.tg", DEAD_CODE_CODE),
    Vec::<&super::LintDiagnostic>::new(),
    "conventional entry must be a root: {results:?}"
  );
  let dead = with_code(&results, "src/dead.tg", DEAD_CODE_CODE);
  assert_eq!(dead.len(), 1, "{results:?}");
}

#[test]
fn barrel_clean_when_only_tests_import_target_directly() {
  // Test files (a `test/` file and a `#[test]`-carrying module)
  // importing the barrel target directly are white-box tests,
  // not production bypasses: no barrel warning.
  let results = lint_package(
    "barreltests",
    Some("{\"name\":\"pkg\",\"exports\":{\".\":\"./src/index.tg\"}}"),
    &[
      ("src/index.tg", "export * from './a.tg'\n"),
      ("src/a.tg", "export fn aFn() -> Int = 1\n"),
      (
        "test/a_test.tg",
        "import { aFn } from '../src/a.tg'\n\
         export fn checksA() -> Int = aFn()\n\
         #[test]\nfn itWorks() -> Int = checksA()\n",
      ),
      (
        "src/unit.tg",
        "import { aFn } from './a.tg'\n\
         export fn checksUnit() -> Int = aFn()\n\
         #[test]\nfn checksIt() -> Int = checksUnit()\n",
      ),
    ],
  );
  assert!(
    results
      .iter()
      .all(|(_, diags)| diags.iter().all(|d| d.code != BARREL_REEXPORT_CODE)),
    "test-only direct importers must not warn: {results:?}"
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
