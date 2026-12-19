use std::sync::atomic::{AtomicU32, Ordering};

use togi_db::{Database, Package, SourceFile};
use togi_syntax::FileKind;

use super::{EXTERN_TYPE_ERROR_CODE, check_module_externs};

/// Runs the extern shadow check over a one-file module in a fresh
/// temporary project root (bundled TS libs only).
fn check(source: &str) -> Vec<togi_db::Diagnostic> {
  static COUNTER: AtomicU32 = AtomicU32::new(0);
  let unique = COUNTER.fetch_add(1, Ordering::Relaxed);
  let root = std::env::temp_dir().join(format!(
    "togi-dts-extern-test-{}-{unique}",
    std::process::id()
  ));
  let _ = std::fs::remove_dir_all(&root);
  std::fs::create_dir_all(&root).expect("create temp project root");
  let db = Database::default();
  let file = SourceFile::new(&db, "main.tg".to_owned(), source.to_owned(), FileKind::Tg);
  let package = Package::new(&db, String::new(), vec![file]);
  let diagnostics = check_module_externs(&db, package, file, &root);
  let _ = std::fs::remove_dir_all(&root);
  diagnostics
}

#[test]
fn promise_then_callback_param_is_contextually_typed() {
  // `x` is inferred `number` from `Promise<number>.then`, so
  // `x.toUpperCase()` is a TS2339 extern-type-error, mapped once.
  let diagnostics = check("Promise.resolve(1).then(x => x.toUpperCase())\n");
  assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
  let diagnostic = &diagnostics[0];
  assert_eq!(diagnostic.code(), EXTERN_TYPE_ERROR_CODE);
  assert!(
    diagnostic.message().contains("TS2339"),
    "expected TS2339, got {}",
    diagnostic.message()
  );
  assert!(
    diagnostic.message().contains("toUpperCase"),
    "expected the member name in the message, got {}",
    diagnostic.message()
  );

  // The same body over `Promise<string>` checks cleanly.
  let diagnostics = check("Promise.resolve('hi').then(x => x.toUpperCase())\n");
  assert!(
    diagnostics.is_empty(),
    "string callback must pass, got {diagnostics:?}"
  );
}

#[test]
fn set_timeout_callback_body_is_checked() {
  let diagnostics = check("setTimeout(() => console.log(1), 100)\n");
  assert!(
    diagnostics.is_empty(),
    "setTimeout callback must pass, got {diagnostics:?}"
  );
}
