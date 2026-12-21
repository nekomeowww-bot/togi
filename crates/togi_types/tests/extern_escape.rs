//! ADR-0016 escape-to-JS: a `ctl`/`Async` function stored into a
//! member of an extern-typed object, or handed to a member call on a
//! named-import object, escapes to JavaScript exactly like a direct
//! extern-call argument does — both spellings must be rejected (when
//! the declared member type does not accept a `Promise` for `Async`),
//! while handled/pure/Promise-accepting counterparts stay clean.

use std::sync::atomic::{AtomicUsize, Ordering};

use togi_db::{Database, Package, SourceFile};
use togi_syntax::FileKind;

/// Diagnostics of `main` in a package rooted at a temp directory
/// holding `lib.d.ts` with `lib` (the `.d.ts` extern-import seam).
fn check_with_lib_dts(lib: &str, main: &str) -> Vec<String> {
  static COUNTER: AtomicUsize = AtomicUsize::new(0);
  let dir = std::env::temp_dir().join(format!(
    "togi-escape-{}-{}",
    std::process::id(),
    COUNTER.fetch_add(1, Ordering::Relaxed)
  ));
  std::fs::create_dir_all(&dir).expect("temp dir");
  std::fs::write(dir.join("lib.d.ts"), lib).expect("lib.d.ts");
  let db = Database::default();
  let file = SourceFile::new(&db, "main.tg".to_owned(), main.to_owned(), FileKind::Tg);
  let package = Package::new(&db, dir.to_string_lossy().into_owned(), vec![file]);
  let diagnostics = togi_types::module_diagnostics(&db, package, file)
    .iter()
    .map(|diagnostic| format!("{}: {}", diagnostic.code(), diagnostic.message()))
    .collect();
  let _ = std::fs::remove_dir_all(&dir);
  diagnostics
}

#[test]
fn ctl_function_assigned_to_extern_member_is_rejected() {
  let lib = "export declare const el: { onclick: () => void };\n";
  let diagnostics = check_with_lib_dts(
    lib,
    "effect Abort { ctl abort(reason: String) -> Never }\n\
     import { el } from './lib.d.ts'\n\
     export fn go() -> () with Js + Abort {\n\
       el.onclick = () => Abort::abort('x')\n\
     }\n",
  );
  assert!(
    diagnostics
      .iter()
      .any(|d| d.contains("togi/effect-mismatch") && d.contains("ctl effect Abort")),
    "{diagnostics:?}"
  );
  // Handled inside the callback: clean.
  let diagnostics = check_with_lib_dts(
    lib,
    "effect Abort { ctl abort(reason: String) -> Never }\n\
     fn attempt() -> Int with Abort = Abort::abort('x')\n\
     import { el } from './lib.d.ts'\n\
     export fn go() -> () with Js {\n\
       el.onclick = () => {\n\
         let _ = handle attempt() { abort(r) => 1 }\n\
       }\n\
     }\n",
  );
  assert!(diagnostics.is_empty(), "{diagnostics:?}");
  // Pure callback: clean.
  let diagnostics = check_with_lib_dts(
    lib,
    "import { el } from './lib.d.ts'\n\
     export fn go() -> () with Js {\n\
       el.onclick = () => {\n\
         let _ = 1\n\
       }\n\
     }\n",
  );
  assert!(diagnostics.is_empty(), "{diagnostics:?}");
}

#[test]
fn async_function_assigned_to_extern_member_is_rejected_unless_promise() {
  let main = "import { el } from './lib.d.ts'\n\
     fn later() -> Int with Async = 1\n\
     export fn go() -> () with Js {\n\
       el.onclick = () => later().await\n\
     }\n";
  let diagnostics = check_with_lib_dts("export declare const el: { onclick: () => void };\n", main);
  assert!(
    diagnostics
      .iter()
      .any(|d| d.contains("togi/effect-mismatch") && d.contains("`Async`")),
    "{diagnostics:?}"
  );
  // A member whose declared return accepts a `Promise`: clean.
  let diagnostics = check_with_lib_dts(
    "export declare const el: { onclick: () => Promise<void> };\n",
    main,
  );
  assert!(diagnostics.is_empty(), "{diagnostics:?}");
  // A named interface behind the const: also rejected.
  let diagnostics = check_with_lib_dts(
    "export interface El {\n  onclick: () => void;\n}\n\
     export declare const el: El;\n",
    main,
  );
  assert!(
    diagnostics
      .iter()
      .any(|d| d.contains("togi/effect-mismatch") && d.contains("`Async`")),
    "{diagnostics:?}"
  );
}

#[test]
fn async_function_to_named_import_member_call_is_rejected_unless_promise() {
  let main = "import { api } from './lib.d.ts'\n\
     fn later() -> Int with Async = 1\n\
     export fn go() -> () with Js = api.register(() => later().await)\n";
  let diagnostics = check_with_lib_dts(
    "export declare const api: { register: (h: () => void) => void };\n",
    main,
  );
  assert!(
    diagnostics
      .iter()
      .any(|d| d.contains("togi/effect-mismatch") && d.contains("`Async`")),
    "{diagnostics:?}"
  );
  // Method-syntax member declaration: also rejected.
  let diagnostics = check_with_lib_dts(
    "export declare const api: {\n  register(h: () => void): void;\n};\n",
    main,
  );
  assert!(
    diagnostics
      .iter()
      .any(|d| d.contains("togi/effect-mismatch") && d.contains("`Async`")),
    "{diagnostics:?}"
  );
  // A named interface behind the const: also rejected.
  let diagnostics = check_with_lib_dts(
    "export interface Api {\n  register(h: () => void): void;\n}\n\
     export declare const api: Api;\n",
    main,
  );
  assert!(
    diagnostics
      .iter()
      .any(|d| d.contains("togi/effect-mismatch") && d.contains("`Async`")),
    "{diagnostics:?}"
  );
  // A member whose parameter accepts a `Promise`: clean.
  let diagnostics = check_with_lib_dts(
    "export declare const api: { register: (h: () => Promise<void>) => void };\n",
    main,
  );
  assert!(diagnostics.is_empty(), "{diagnostics:?}");
  // Pure callback to a void member: clean.
  let diagnostics = check_with_lib_dts(
    "export declare const api: { register: (h: () => void) => void };\n",
    "import { api } from './lib.d.ts'\n\
     export fn go() -> () with Js = api.register(() => {\n\
       let _ = 1\n\
     })\n",
  );
  assert!(diagnostics.is_empty(), "{diagnostics:?}");
  // ctl callback to a named-import member: rejected outright.
  let diagnostics = check_with_lib_dts(
    "export declare const api: { register: (h: () => void) => void };\n",
    "effect Abort { ctl abort(reason: String) -> Never }\n\
     import { api } from './lib.d.ts'\n\
     export fn go() -> () with Js + Abort = api.register(() => Abort::abort('x'))\n",
  );
  assert!(
    diagnostics
      .iter()
      .any(|d| d.contains("togi/effect-mismatch") && d.contains("ctl effect Abort")),
    "{diagnostics:?}"
  );
}
