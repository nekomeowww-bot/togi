//! `#[requires(...)]` / `#[ensures(...)]` type checking (ADR-0029):
//! clauses must be pure `Bool` expressions in the parameter scope,
//! with `result` bound in `ensures`.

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

fn rendered(source: &str) -> String {
  diagnostics(source)
    .iter()
    .map(|diagnostic| diagnostic.render("main.tg", source))
    .collect()
}

#[test]
fn named_and_unnamed_contracts_type_check() {
  let named = "#[requires(valid: x > 0)]\n\
               #[ensures(hit: result > x)]\n\
               fn bump(x: Int) -> Int = x + 1\n";
  assert!(diagnostics(named).is_empty(), "{}", rendered(named));

  let unnamed = "#[requires(x > 0)]\n\
                 #[ensures(result > 0)]\n\
                 fn positive(x: Int) -> Int = x\n";
  assert!(diagnostics(unnamed).is_empty(), "{}", rendered(unnamed));
}

#[test]
fn non_bool_contract_is_a_type_error() {
  let source = "#[requires(x)]\nfn f(x: Int) -> Int = x\n";
  let found = diagnostics(source);
  assert!(
    found.iter().any(|d| d.code() == "togi/type-mismatch"),
    "expected a type mismatch, got:\n{}",
    rendered(source)
  );
}

#[test]
fn effectful_contract_is_rejected() {
  let source = "fn fetch(x: Int) -> Bool with Async = true\n\
                #[requires(fetch(x))]\n\
                fn f(x: Int) -> Int = x\n";
  let found = diagnostics(source);
  assert!(
    found.iter().any(|d| d.code() == "togi/contract-effect"),
    "expected a contract-effect diagnostic, got:\n{}",
    rendered(source)
  );
}

#[test]
fn undefined_name_in_contract_is_unresolved() {
  let source = "#[requires(y > 0)]\nfn f(x: Int) -> Int = x\n";
  let found = diagnostics(source);
  assert!(
    found.iter().any(|d| d.code() == "togi/unresolved-name"),
    "expected an unresolved-name diagnostic, got:\n{}",
    rendered(source)
  );
}

#[test]
fn result_shadows_a_parameter_named_result_in_ensures() {
  // `result` in `ensures` is the return value even when a parameter
  // shares the name; the body still sees the parameter.
  let source = "#[ensures(result > 0)]\nfn f(result: Int) -> Int = result + 1\n";
  assert!(diagnostics(source).is_empty(), "{}", rendered(source));
}

#[test]
fn refinement_predicates_type_check_with_self_bound_to_the_base_type() {
  let direct = "fn f(x: Int where 0 <= self) -> Int where 0 <= self = x\n";
  assert!(diagnostics(direct).is_empty(), "{}", rendered(direct));

  let alias = "type Count = Int where 0 <= self\nfn f(c: Count) -> Count = c\n";
  assert!(diagnostics(alias).is_empty(), "{}", rendered(alias));
}

#[test]
fn non_bool_refinement_predicate_is_rejected() {
  let direct = "fn f(x: Int where self) -> Int = x\n";
  assert!(
    diagnostics(direct)
      .iter()
      .any(|d| d.code() == "togi/invalid-refinement"),
    "expected an invalid-refinement diagnostic, got:\n{}",
    rendered(direct)
  );

  let alias = "type Bad = Int where self\nfn f(x: Bad) -> Int = x\n";
  assert!(
    diagnostics(alias)
      .iter()
      .any(|d| d.code() == "togi/invalid-refinement"),
    "expected an invalid-refinement diagnostic, got:\n{}",
    rendered(alias)
  );

  let impure = "fn g(x: Int) -> Bool with Async = true\n\
                fn f(x: Int where g(self)) -> Int = x\n";
  assert!(
    diagnostics(impure)
      .iter()
      .any(|d| d.code() == "togi/invalid-refinement"),
    "expected an invalid-refinement diagnostic, got:\n{}",
    rendered(impure)
  );
}

#[test]
fn decreases_rejects_a_recursive_call_that_does_not_decrease() {
  let bad = "#[total]\n#[decreases(n)]\n\
             export fn f(n: Int) -> Int { if n <= 0 { 0 } else { f(n + 1) } }\n";
  assert!(
    diagnostics(bad)
      .iter()
      .any(|d| d.code() == "togi/termination" && d.message().contains("decreases")),
    "expected a termination diagnostic, got:\n{}",
    rendered(bad)
  );

  let unchanged = "#[decreases(n)]\n\
                   export fn f(n: Int) -> Int { if n <= 0 { 0 } else { f(n) } }\n";
  assert!(
    diagnostics(unchanged)
      .iter()
      .any(|d| d.code() == "togi/termination"),
    "expected a termination diagnostic for f(n), got:\n{}",
    rendered(unchanged)
  );

  let good = "#[total]\n#[decreases(n)]\n\
              export fn f(n: Int) -> Int { if n <= 0 { 0 } else { f(n - 1) } }\n";
  assert!(diagnostics(good).is_empty(), "{}", rendered(good));
}

#[test]
fn total_recursive_call_without_decreases_is_rejected() {
  let spin = "#[total]\nexport fn spin(n: Int) -> Int = spin(n)\n";
  assert!(
    diagnostics(spin)
      .iter()
      .any(|d| d.code() == "togi/termination" && d.message().contains("total")),
    "expected a termination diagnostic, got:\n{}",
    rendered(spin)
  );

  let plain = "#[total]\nexport fn inc(n: Int) -> Int = n + 1\n";
  assert!(diagnostics(plain).is_empty(), "{}", rendered(plain));
}

#[test]
fn decreases_must_name_a_parameter() {
  let source = "#[decreases(m)]\n\
                export fn f(n: Int) -> Int { if n <= 0 { 0 } else { f(n - 1) } }\n";
  assert!(
    diagnostics(source)
      .iter()
      .any(|d| d.code() == "togi/termination"),
    "expected a termination diagnostic, got:\n{}",
    rendered(source)
  );
}

#[test]
fn empty_and_multi_argument_contracts_are_diagnosed_not_panicked() {
  let empty = "#[requires()]\nfn f(x: Int) -> Int = x\n";
  assert!(
    diagnostics(empty)
      .iter()
      .any(|d| d.code() == "togi/invalid-contract"),
    "expected an invalid-contract diagnostic, got:\n{}",
    rendered(empty)
  );
  let multi = "#[requires(x > 0, x < 10)]\nfn f(x: Int) -> Int = x\n";
  assert!(
    diagnostics(multi)
      .iter()
      .any(|d| d.code() == "togi/invalid-contract"),
    "expected an invalid-contract diagnostic, got:\n{}",
    rendered(multi)
  );
}
