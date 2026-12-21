use std::sync::atomic::{AtomicUsize, Ordering};

use togi_db::{Database, Package, SourceFile};
use togi_syntax::FileKind;

use super::{super::module_diagnostics, check};

/// Diagnostics of `main` in a package rooted at a temp directory
/// holding `lib.d.ts` with `lib` (the `.d.ts` extern-import seam).
fn check_with_lib_dts(lib: &str, main: &str) -> Vec<String> {
  static COUNTER: AtomicUsize = AtomicUsize::new(0);
  let dir = std::env::temp_dir().join(format!(
    "togi-s9a-{}-{}",
    std::process::id(),
    COUNTER.fetch_add(1, Ordering::Relaxed)
  ));
  std::fs::create_dir_all(&dir).expect("temp dir");
  std::fs::write(dir.join("lib.d.ts"), lib).expect("lib.d.ts");
  let db = Database::default();
  let file = SourceFile::new(&db, "main.tg".to_owned(), main.to_owned(), FileKind::Tg);
  let package = Package::new(&db, dir.to_string_lossy().into_owned(), vec![file]);
  let diagnostics = module_diagnostics(&db, package, file)
    .iter()
    .map(|diagnostic| format!("{}: {}", diagnostic.code(), diagnostic.message()))
    .collect();
  let _ = std::fs::remove_dir_all(&dir);
  diagnostics
}

#[test]
fn propagate_in_a_plain_function_says_how_to_handle_it() {
  let diagnostics =
    check("fn load(result: Result<Int, String>) -> Int {\n  let value = result?\n  value\n}\n");
  assert!(
    diagnostics.iter().any(|d| d.contains("togi/type-mismatch")
      && d.contains("must return a Result")
      && d.contains("handle the error here")),
    "{diagnostics:?}"
  );
  let diagnostics = check("fn load(opt: Option<Int>) -> Int {\n  let value = opt?\n  value\n}\n");
  assert!(
    diagnostics.iter().any(|d| d.contains("togi/type-mismatch")
      && d.contains("must return an Option")
      && d.contains("handle the absent case here")),
    "{diagnostics:?}"
  );
}

#[test]
fn ctl_closure_handed_to_javascript_is_rejected() {
  // ADR-0016: a closure still performing a `ctl` effect cannot be
  // handed to JavaScript (it would emit a `function*` JavaScript
  // never drives). Handling the effect inside the callback is the
  // valid counterpart.
  let diagnostics = check(
    "effect Abort { ctl abort() -> Never }\n\
     export fn bad() -> () with Js + Abort {\n  setTimeout(() => abort(), 0)\n}\n",
  );
  assert!(
    diagnostics
      .iter()
      .any(|d| d.contains("togi/effect-mismatch")
        && d.contains("ctl effect Abort")
        && d.contains("handle the effect inside the callback")),
    "{diagnostics:?}"
  );
  let diagnostics = check(
    "effect Abort { ctl abort(reason: String) -> Never }\n\
     fn attempt() -> Int with Abort = Abort::abort('x')\n\
     export fn good() -> () with Js {\n\
       setTimeout(() => {\n\
         let _ = handle attempt() { abort(r) => 1 }\n\
       }, 0)\n\
     }\n",
  );
  assert!(diagnostics.is_empty(), "{diagnostics:?}");
}

#[test]
fn ctl_and_async_closures_handed_to_extern_imports_are_rejected() {
  // The `.d.ts` extern seam (ADR-0016): `ctl` never crosses;
  // `Async` crosses only where the declared return accepts a
  // `Promise`.
  let void_lib = "export declare function register(h: () => void): void;\n";
  let diagnostics = check_with_lib_dts(
    void_lib,
    "effect Abort { ctl abort(reason: String) -> Never }\n\
     import { register } from './lib.d.ts'\n\
     export fn go() -> () with Js + Abort = register(() => Abort::abort('x'))\n",
  );
  assert!(
    diagnostics
      .iter()
      .any(|d| d.contains("togi/effect-mismatch") && d.contains("ctl effect Abort")),
    "{diagnostics:?}"
  );
  let diagnostics = check_with_lib_dts(
    void_lib,
    "import { register } from './lib.d.ts'\n\
     fn later() -> Int with Async = 1\n\
     export fn go() -> () with Js = register(() => {\n\
       let p = later().await\n\
       p\n\
     })\n",
  );
  assert!(
    diagnostics
      .iter()
      .any(|d| d.contains("togi/effect-mismatch")
        && d.contains("`Async`")
        && d.contains("`Promise`")),
    "{diagnostics:?}"
  );
  // Valid counterparts: a `Promise`-returning extern parameter, a
  // pure callback, and a `fn`-effect callback (which binds its
  // handlers at hand-off) all cross.
  let promise_lib = "export declare function register(h: () => Promise<Int>): void;\n";
  let diagnostics = check_with_lib_dts(
    promise_lib,
    "import { register } from './lib.d.ts'\n\
     fn later() -> Int with Async = 1\n\
     export fn go() -> () with Js = register(() => {\n\
       let p = later().await\n\
       p\n\
     })\n",
  );
  assert!(diagnostics.is_empty(), "{diagnostics:?}");
  let diagnostics = check_with_lib_dts(
    void_lib,
    "effect Log { fn log(message: String) -> () }\n\
     import { register } from './lib.d.ts'\n\
     export fn go() -> () with Js + Log = register(() => Log::log('x'))\n",
  );
  assert!(diagnostics.is_empty(), "{diagnostics:?}");
  let diagnostics = check_with_lib_dts(
    void_lib,
    "import { register } from './lib.d.ts'\n\
     export fn go() -> () with Js = register(() => {\n\
       let _ = 1\n\
     })\n",
  );
  assert!(diagnostics.is_empty(), "{diagnostics:?}");
}

#[test]
fn async_closure_fits_a_promise_returning_parameter() {
  // ADR-0016 inside togi: an `Async` function fits a parameter
  // whose return accepts a `Promise` of its return (directly, as a
  // named function, and through a `let` annotation); a pure
  // function returning the inner type does not, and neither does
  // an `Async` function returning the wrong inner type.
  let diagnostics = check(
    "fn later() -> Int with Async = 1\n\
     fn wrap(f: fn() -> Promise<Int>) -> Promise<Int> = f()\n\
     export fn go() -> Promise<Int> = wrap(() => later().await)\n",
  );
  assert!(diagnostics.is_empty(), "{diagnostics:?}");
  let diagnostics = check(
    "fn later() -> Int with Async = 1\n\
     fn handler() -> Int with Async = later().await\n\
     fn wrap(f: fn() -> Promise<Int>) -> Promise<Int> = f()\n\
     export fn go() -> Promise<Int> = wrap(handler)\n",
  );
  assert!(diagnostics.is_empty(), "{diagnostics:?}");
  let diagnostics = check(
    "fn later() -> Int with Async = 1\n\
     export fn go() -> Promise<Int> {\n\
       let h: fn() -> Promise<Int> = () => later().await\n\
       h()\n\
     }\n",
  );
  assert!(diagnostics.is_empty(), "{diagnostics:?}");
  let diagnostics = check(
    "fn wrap(f: fn() -> Promise<Int>) -> Promise<Int> = f()\n\
     export fn go() -> Promise<Int> = wrap(() => 1)\n",
  );
  assert!(
    diagnostics
      .iter()
      .any(|d| d.contains("togi/type-mismatch") && d.contains("expected Promise<Int>, found Int")),
    "{diagnostics:?}"
  );
  let diagnostics = check(
    "fn later() -> String with Async = 's'\n\
     fn wrap(f: fn() -> Promise<Int>) -> Promise<Int> = f()\n\
     export fn go() -> Promise<Int> = wrap(() => later().await)\n",
  );
  assert!(
    diagnostics.iter().any(
      |d| d.contains("togi/type-mismatch") && d.contains("expected Promise<Int>, found String")
    ),
    "{diagnostics:?}"
  );
}
