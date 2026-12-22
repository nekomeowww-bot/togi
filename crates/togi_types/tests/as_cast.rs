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

fn habit_casts_in_package(files: &[(&str, &str)], main: &str) -> Vec<Diagnostic> {
  let db = Database::default();
  let sources: Vec<SourceFile> = files
    .iter()
    .map(|(path, source)| {
      SourceFile::new(&db, (*path).to_owned(), (*source).to_owned(), FileKind::Tg)
    })
    .collect();
  let main_file = sources
    .iter()
    .copied()
    .find(|file| file.path(&db) == main)
    .expect("main file in package");
  let package = Package::new(&db, String::new(), sources);
  togi_types::module_diagnostics(&db, package, main_file)
    .into_iter()
    .filter(|diagnostic| !diagnostic.is_warning() && diagnostic.code() == "togi/habit-as-cast")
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
fn cast_in_nested_generic_member_call_is_rejected() {
  // The receiver chain walks to its root binding: `g` is a
  // generic parameter, so the member-of-member default `Extern`
  // is not a genuine extern root.
  let source =
    "export fn f<T>(g: T, u: Unknown) -> Int with Js {\n  g.inner.take(u as String)\n}\n";
  let found = habit_casts(source);
  assert_eq!(
    found.len(),
    1,
    "nested generic-receiver member cast must be reported: {found:?}"
  );
}

#[test]
fn cast_through_extracted_member_value_is_rejected() {
  // Extracting the member into a `let` cannot launder the
  // allowance: the binding keeps its non-genuine provenance.
  let source =
    "export fn f<T>(g: T, u: Unknown) -> Int with Js {\n  let h = g.take\n  h(u as String)\n}\n";
  let found = habit_casts(source);
  assert_eq!(
    found.len(),
    1,
    "extracted member cast must be reported: {found:?}"
  );
}

#[test]
fn cast_through_genuinely_extracted_member_value_is_allowed() {
  let source = "import * as ns from 'libpkg'\n\
                export fn f(u: Unknown) -> Int with Js {\n  let h = ns.take\n  h(u as String)\n}\n";
  let found = habit_casts(source);
  assert!(
    found.is_empty(),
    "genuinely extracted extern member cast must pass: {found:?}"
  );
}

#[test]
fn cast_in_local_module_namespace_member_call_is_rejected() {
  // A local `.tg` namespace import is a togi module, not a JS
  // dependency, even though its members type as `Extern`.
  let found = habit_casts_in_package(
    &[
      ("util.tg", "export fn other(x: Int) -> Int = x\n"),
      (
        "main.tg",
        "import * as util from './util.tg'\n\
         export fn f(u: Unknown) -> Int with Js {\n  util.take(u as String)\n}\n",
      ),
    ],
    "main.tg",
  );
  assert_eq!(
    found.len(),
    1,
    "local-module namespace member cast must be reported: {found:?}"
  );
}

#[test]
fn cast_in_js_dep_namespace_new_is_allowed() {
  let source = "import * as dep from 'libpkg'\n\
                export fn f(u: Unknown) -> Int with Js {\n  new dep.Foo(u as String)\n}\n";
  let found = habit_casts(source);
  assert!(
    found.is_empty(),
    "new on a JS-dependency namespace member must allow the cast: {found:?}"
  );
}

#[test]
fn cast_in_generic_receiver_new_is_rejected() {
  let source = "export fn f<T>(g: T, u: Unknown) -> Int with Js {\n  new g.Foo(u as String)\n}\n";
  let found = habit_casts(source);
  assert_eq!(
    found.len(),
    1,
    "generic-receiver new cast must be reported: {found:?}"
  );
}

#[test]
fn nested_cast_diagnostic_spans_the_outermost_cast() {
  let source = "fn local(s: String) -> Int = 1\n\
                export fn g(u: Unknown) -> Int = local(u as String as String)\n";
  let found = habit_casts(source);
  assert_eq!(found.len(), 1, "cast must be reported once: {found:?}");
  let range = found[0].range().expect("diagnostic carries a range");
  let text = &source[u32::from(range.start()) as usize .. u32::from(range.end()) as usize];
  assert_eq!(
    text, "u as String as String",
    "span must cover the outer cast"
  );
}

#[test]
fn cast_through_unsafe_or_conditional_laundering_is_rejected() {
  // HIGH-6: no positive evidence ⇒ not genuine. An `unsafe`
  // wrapper or an `if` around a non-genuine member extraction
  // cannot launder the allowance, at the let or at the call.
  for source in [
    "export fn f<T>(g: T, u: Unknown) -> Int with Js {\n  let h = unsafe { g.take }\n  h(u as String)\n}\n",
    "export fn f<T>(g: T, u: Unknown) -> Int with Js {\n  let h = if true { g.take } else { g.take }\n  h(u as String)\n}\n",
    "export fn f<T>(g: T, u: Unknown) -> Int with Js {\n  (unsafe { g.take })(u as String)\n}\n",
    "export fn f<T>(g: T, u: Unknown) -> Int with Js {\n  let h = g.take\n  let h = unsafe { h }\n  h(u as String)\n}\n",
    "import * as ns from 'libpkg'\nexport fn f<T>(g: T, u: Unknown) -> Int with Js {\n  let mut h = ns.take\n  h = g.take\n  h(u as String)\n}\n",
  ] {
    let found = habit_casts(source);
    assert_eq!(
      found.len(),
      1,
      "laundered cast must be reported: {source:?} {found:?}"
    );
  }
  // Documented decisions: `unsafe`-wrapped genuine access
  // counts genuine when the inner root is genuine, and an
  // `if` counts genuine when every branch is genuine.
  for source in [
    "import * as ns from 'libpkg'\nexport fn f(u: Unknown) -> Int with Js {\n  let h = unsafe { ns.take }\n  h(u as String)\n}\n",
    "import * as ns from 'libpkg'\nexport fn f(u: Unknown) -> Int with Js {\n  let h = if true { ns.take } else { ns.take }\n  h(u as String)\n}\n",
  ] {
    let found = habit_casts(source);
    assert!(
      found.is_empty(),
      "genuine wrapped cast must pass: {source:?} {found:?}"
    );
  }
}

#[test]
fn cast_inside_unsafe_is_allowed() {
  let source = "export fn g(u: Unknown) -> String = unsafe { u as String }\n";
  let found = habit_casts(source);
  assert!(found.is_empty(), "unsafe cast must pass: {found:?}");
}

#[test]
fn cast_through_genuine_assigned_in_one_branch_only_is_rejected() {
  // U1 (provenance-unification): genuineness is a must-fact. The
  // outer binding starts non-genuine (`g.take` on a generic) and
  // only the `then` branch assigns a genuine value, so after the
  // `if` the binding's genuineness was decided on one path only:
  // must-agree-or-drop merges it to no-evidence, which for a
  // locally bound name means not genuine — the cast must be
  // reported, not laundered through the branch assignment.
  let source = "import * as ns from 'libpkg'\n\
                export fn f<T>(g: T, u: Unknown, c: Bool) -> Int with Js {\n\
                  let mut h = g.take\n\
                  if c { h = ns.take }\n\
                  h(u as String)\n\
                }\n";
  let found = habit_casts(source);
  assert_eq!(
    found.len(),
    1,
    "branch-only genuine assignment must not launder the cast: {found:?}"
  );
}

#[test]
fn cast_through_handler_clause_param_keeps_genuine_evidence() {
  // U5 (a): a plain handler-clause parameter receives the
  // unified facts transfer from the values it can receive, so a
  // genuinely extern member handed to a clause keeps its cast
  // allowance inside the clause (and a non-genuine one does not
  // gain it).
  let source = "import * as ns from 'libpkg'\n\
                 export fn f(u: Unknown) -> Int with Js {\n\
                 let _ = handle ns.take { return(h) => h(u as String) }\n\
                 1\n\
                 }\n";
  let found = habit_casts(source);
  assert!(
    found.is_empty(),
    "genuine return-clause param cast must pass: {found:?}"
  );
  let source = "export fn f<T>(g: T, u: Unknown) -> Int with Js {\n\
                 let _ = handle g.take { return(h) => h(u as String) }\n\
                 1\n\
                 }\n";
  let found = habit_casts(source);
  assert_eq!(
    found.len(),
    1,
    "non-genuine return-clause param cast must be reported: {found:?}"
  );
}
