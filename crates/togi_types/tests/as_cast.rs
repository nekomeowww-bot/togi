//! `as` casts (ADR-0004): allowed inside `unsafe { … }` and as a
//! direct argument of an extern (JS) call; reported as
//! `togi/habit-as-cast` everywhere else. The parser lets a cast in
//! call arguments through (it cannot tell extern callees from togi
//! ones), so the gate lives in inference.

use togi_db::{Database, Diagnostic, Package, SourceFile};
use togi_syntax::FileKind;

fn diagnostics(source: &str) -> Vec<Diagnostic> {
  let db = Database::default();
  let file = SourceFile::new(&db, "main.tg".to_owned(), source.to_owned(), FileKind::Tg);
  let package = Package::new(&db, String::new(), vec![file]);
  togi_types::module_diagnostics(&db, package, file)
    .into_iter()
    .filter(|diagnostic| !diagnostic.is_warning())
    .collect()
}

fn habit_casts(source: &str) -> Vec<Diagnostic> {
  diagnostics(source)
    .into_iter()
    .filter(|diagnostic| diagnostic.code() == "togi/habit-as-cast")
    .collect()
}

#[test]
fn cast_as_direct_extern_argument_is_allowed() {
  // `take` is imported from a JavaScript dependency: its binding has
  // no togi signature, so it is an extern callee (ADR-0019).
  let source = "import { take } from 'libpkg'\n\
                export fn f(u: Unknown) -> Int with Js {\n  take(u as String)\n}\n";
  let found = habit_casts(source);
  assert!(
    found.is_empty(),
    "extern-argument cast must pass: {found:?}"
  );
}

#[test]
fn cast_nested_inside_extern_argument_is_rejected() {
  // Only the cast itself as the argument is allowed, not a cast
  // nested inside an argument expression.
  let source = "import { take } from 'libpkg'\n\
                export fn f(u: Unknown) -> Int with Js {\n  take([u as String][0])\n}\n";
  let found = habit_casts(source);
  assert_eq!(
    found.len(),
    1,
    "nested cast must be reported once: {found:?}"
  );
}

#[test]
fn cast_in_local_call_argument_is_rejected() {
  let source = "fn local(s: String) -> Int = 1\n\
                export fn g(u: Unknown) -> Int = local(u as String)\n";
  let found = habit_casts(source);
  assert_eq!(
    found.len(),
    1,
    "local call cast must be reported: {found:?}"
  );
}

#[test]
fn cast_in_generic_receiver_member_call_is_rejected() {
  // `member_result` defaults a member of a generic (`T`) receiver to
  // the `Extern` hole, but that is not a genuine extern callee: the
  // cast is not a direct argument of an extern (JS) call.
  let source = "export fn f<T>(g: T, u: Unknown) -> Int with Js {\n  g.take(u as String)\n}\n";
  let found = habit_casts(source);
  assert_eq!(
    found.len(),
    1,
    "generic-receiver member cast must be reported: {found:?}"
  );
}

#[test]
fn cast_in_unknown_receiver_member_call_is_rejected() {
  let source = "export fn f(g: Unknown, u: Unknown) -> Int with Js {\n  g.take(u as String)\n}\n";
  let found = habit_casts(source);
  assert_eq!(
    found.len(),
    1,
    "unknown-receiver member cast must be reported: {found:?}"
  );
}

#[test]
fn cast_in_genuinely_extern_member_call_is_allowed() {
  // A member of a JavaScript dependency namespace is an `Extern`
  // receiver: genuinely extern, unlike the generic receiver above.
  let source = "import * as ns from 'libpkg'\n\
                export fn f(u: Unknown) -> Int with Js {\n  ns.take(u as String)\n}\n";
  let found = habit_casts(source);
  assert!(
    found.is_empty(),
    "extern-receiver member cast must pass: {found:?}"
  );
}

#[test]
fn cast_as_new_extern_class_argument_is_allowed() {
  let source = "import { Foo } from 'libpkg'\n\
                export fn f(u: Unknown) -> Int with Js {\n  new Foo(u as String)\n}\n";
  let found = habit_casts(source);
  assert!(
    found.is_empty(),
    "new on an extern class must allow the cast: {found:?}"
  );
}

#[test]
fn habit_cast_diagnostic_spans_the_cast_and_carries_the_hint() {
  let source = "fn local(s: String) -> Int = 1\n\
                export fn g(u: Unknown) -> Int = local(u as String)\n";
  let found = habit_casts(source);
  assert_eq!(found.len(), 1, "cast must be reported once: {found:?}");
  let range = found[0].range().expect("diagnostic carries a range");
  let text = &source[u32::from(range.start()) as usize .. u32::from(range.end()) as usize];
  assert_eq!(text, "u as String", "span must cover the whole cast");
  let hint = found[0].hint().expect("diagnostic carries the hint");
  assert!(
    hint.contains("convert the value explicitly"),
    "hint must match the parser habit: {hint}"
  );
}

#[test]
fn cast_inside_unsafe_is_allowed() {
  let source = "export fn g(u: Unknown) -> String = unsafe { u as String }\n";
  let found = habit_casts(source);
  assert!(found.is_empty(), "unsafe cast must pass: {found:?}");
}
