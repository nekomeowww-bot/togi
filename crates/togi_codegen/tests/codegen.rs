//! End-to-end fixture harness: every `fixtures/run/*.tg` must compile with
//! no diagnostics, its JavaScript is snapshotted, then run with `node` and
//! its stdout/stderr/exit code join the same snapshot. Every
//! `fixtures/err/*.tg` must produce diagnostics and no code; the rendered
//! diagnostics are snapshotted. Adding a test is adding a file.

use std::{
  env,
  fmt::Write as _,
  fs,
  path::{Path, PathBuf},
  process::Command,
};

use togi_db::{Database, SourceFile};
use togi_syntax::FileKind;

fn node_path() -> PathBuf {
  if let Some(paths) = env::var_os("PATH") {
    for dir in env::split_paths(&paths) {
      let candidate = dir.join("node");
      if candidate.is_file() {
        return candidate;
      }
    }
  }
  panic!(
    "node is not on PATH: this harness runs emitted JavaScript with node; \
     install Node.js or run the tests through the nix dev shell (`nix develop`)"
  );
}

fn source_file(path: &Path, source: &str) -> (Database, SourceFile) {
  let db = Database::default();
  let name = path.file_name().unwrap().to_string_lossy().into_owned();
  let kind = path
    .extension()
    .and_then(|ext| ext.to_str())
    .and_then(FileKind::from_extension)
    .expect("fixtures are .tg files");
  let file = SourceFile::new(&db, name, source.to_owned(), kind);
  (db, file)
}

fn rendered(diagnostics: &[togi_db::Diagnostic], name: &str, source: &str) -> String {
  diagnostics
    .iter()
    .map(|diagnostic| diagnostic.render(name, source))
    .collect()
}

#[test]
fn run_fixtures() {
  let node = node_path();
  insta::glob!("fixtures/run/*.tg", |path| {
    let source = fs::read_to_string(path).unwrap();
    let (db, file) = source_file(path, &source);
    let name = path.file_name().unwrap().to_string_lossy();
    let diagnostics = togi_hir::module_diagnostics(&db, file);
    assert!(
      diagnostics.is_empty(),
      "{} must compile cleanly, got:\n{}",
      path.display(),
      rendered(&diagnostics, &name, &source)
    );
    let emitted = togi_codegen::emit_js(&db, file);
    let code = emitted.code.expect("a clean module emits code");
    assert!(
      emitted.source_map.is_some(),
      "emission includes a source map"
    );

    let stem = path.file_stem().unwrap().to_string_lossy();
    let dir = env::temp_dir().join(format!(
      "togi-codegen-fixture-{}-{stem}",
      std::process::id()
    ));
    fs::create_dir_all(&dir).unwrap();
    let js_path = dir.join("main.js");
    fs::write(&js_path, &code).unwrap();
    let output = Command::new(&node).arg(&js_path).output().unwrap();
    // Keep snapshots machine-independent (ADR-0033): no temp paths.
    let dir_text = dir.display().to_string();
    let stdout = String::from_utf8_lossy(&output.stdout).replace(&dir_text, "<tmp>");
    let stderr = String::from_utf8_lossy(&output.stderr).replace(&dir_text, "<tmp>");
    let status = output.status.code().unwrap_or(-1);

    let mut snapshot = String::from("## JavaScript\n\n");
    snapshot.push_str(&code);
    if !code.ends_with('\n') {
      snapshot.push('\n');
    }
    let _ = write!(
      snapshot,
      "\n## Node\n\nexit code: {status}\n\nstdout:\n```\n{stdout}```\n\nstderr:\n```\n{stderr}```\n"
    );
    insta::with_settings!({ description => source.as_str(), omit_expression => true }, {
      insta::assert_snapshot!(snapshot);
    });
  });
}

#[test]
fn err_fixtures() {
  insta::glob!("fixtures/err/*.tg", |path| {
    let source = fs::read_to_string(path).unwrap();
    let (db, file) = source_file(path, &source);
    let name = path.file_name().unwrap().to_string_lossy();
    let diagnostics = togi_hir::module_diagnostics(&db, file);
    assert!(
      !diagnostics.is_empty(),
      "{} must produce at least one diagnostic",
      path.display()
    );
    let emitted = togi_codegen::emit_js(&db, file);
    assert!(
      emitted.code.is_none(),
      "{} must not emit code while it has diagnostics",
      path.display()
    );
    let snapshot = rendered(&diagnostics, &name, &source);
    insta::with_settings!({ description => source.as_str(), omit_expression => true }, {
      insta::assert_snapshot!(snapshot);
    });
  });
}
