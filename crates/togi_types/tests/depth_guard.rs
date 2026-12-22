//! Depth guards fail closed (audit #48): an expression nested past
//! the inference limit (256) or the resolution limit (512) is
//! reported as `togi/depth-exceeded` instead of silently falling
//! back to the unchecked `Extern` type / unclassified names.

use togi_db::{Database, Diagnostic, Package, SourceFile};
use togi_syntax::FileKind;

const DEPTH_CODE: &str = "togi/depth-exceeded";

fn diagnostics(source: &str) -> Vec<Diagnostic> {
  let db = Database::default();
  let file = SourceFile::new(&db, "main.tg".to_owned(), source.to_owned(), FileKind::Tg);
  let package = Package::new(&db, String::new(), vec![file]);
  togi_types::module_diagnostics(&db, package, file)
    .into_iter()
    .filter(|diagnostic| !diagnostic.is_warning())
    .collect()
}

fn hir_diagnostics(source: &str) -> Vec<Diagnostic> {
  let db = Database::default();
  let file = SourceFile::new(&db, "main.tg".to_owned(), source.to_owned(), FileKind::Tg);
  let package = Package::new(&db, String::new(), vec![file]);
  togi_hir::module_diagnostics(&db, package, file)
}

fn chain(terms: usize) -> String {
  format!("fn f() -> Int = 1{}\n", " + 1".repeat(terms))
}

fn assert_depth_code(found: &[Diagnostic], what: &str) {
  assert!(
    found.iter().any(|d| d.code() == DEPTH_CODE),
    "expected a {DEPTH_CODE} diagnostic for {what}, got: {:?}",
    found
      .iter()
      .map(|d| (d.code(), d.message()))
      .collect::<Vec<_>>()
  );
}

#[test]
fn inference_depth_boundary() {
  // 256 nested additions still check clean; the 257th trips the
  // guard (calibrated against `infer`'s depth counter).
  assert!(
    diagnostics(&chain(256)).is_empty(),
    "256 terms must stay clean"
  );
  let found = diagnostics(&chain(257));
  assert_depth_code(&found, "257-term chain");
  assert_eq!(
    found.iter().filter(|d| d.code() == DEPTH_CODE).count(),
    1,
    "one depth report per body, got: {:?}",
    found.iter().map(Diagnostic::code).collect::<Vec<_>>()
  );
}

#[test]
fn long_chain_with_wrong_leaf_type_is_rejected() {
  // The audit shape: a String leaf under 300 `+ 1`s was typed `Int`
  // through the silent `Extern` fallback and printed `hello111…`.
  let source = format!("fn f() -> Int = 'hello'{}\n", " + 1".repeat(300));
  assert_depth_code(&diagnostics(&source), "300-term chain");
}

#[test]
fn resolution_depth_boundary() {
  // HIR resolution alone (no types): 512 nested additions resolve
  // cleanly, the 513th reports depth-exceeded.
  assert!(
    hir_diagnostics(&chain(512)).is_empty(),
    "512 terms must stay clean in resolution"
  );
  let found = hir_diagnostics(&chain(513));
  assert_depth_code(&found, "513-term chain");
  assert_eq!(
    found.iter().filter(|d| d.code() == DEPTH_CODE).count(),
    1,
    "one depth report per body, got: {:?}",
    found.iter().map(Diagnostic::code).collect::<Vec<_>>()
  );
}

#[test]
fn deeply_nested_unresolved_name_reports_depth() {
  // The audit shape: `nope` sits below both guards, so neither
  // stage reported anything. Resolution must name the depth.
  let source = format!("fn f() -> Int {{\n  nope{}\n}}\n", " + 1".repeat(600));
  assert_depth_code(&hir_diagnostics(&source), "600-term chain");
  assert_depth_code(&diagnostics(&source), "600-term chain");
}

#[test]
fn deeply_nested_pattern_reports_depth() {
  let source = format!(
    "fn f(x: Int) -> Int {{\n  match x {{\n    {}y{} => 1\n    _ => 0\n  }}\n}}\n",
    "Some(".repeat(300),
    ")".repeat(300)
  );
  assert_depth_code(&diagnostics(&source), "300-deep pattern");
}
