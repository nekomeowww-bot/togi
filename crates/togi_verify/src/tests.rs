use togi_db::{Database, Package, SourceFile};
use togi_syntax::FileKind;

use super::{FixedSolver, SolverResult, name, verify_package_with_solver};

fn run_receipt(
  source: &str,
  only: Option<&str>,
  solver: &dyn super::Solver,
) -> super::VerificationReceipt {
  let db = Database::default();
  let file = SourceFile::new(&db, "main.tg".to_owned(), source.to_owned(), FileKind::Tg);
  let package = Package::new(&db, String::new(), vec![file]);
  verify_package_with_solver(&db, package, only, solver)
}

fn unavailable() -> FixedSolver {
  FixedSolver(SolverResult::Unavailable("no solver".to_owned()))
}

#[test]
fn name_is_stable() {
  assert_eq!(name(), "togi_verify");
}

#[test]
fn clean_contracts_are_runtime_guarded_without_solver() {
  let source = "#[requires(valid: x > 0)]\n\
                #[ensures(hit: result > x)]\n\
                fn bump(x: Int) -> Int = x + 1\n";
  let receipt = run_receipt(source, None, &unavailable());
  assert_eq!(receipt.obligation_count(), 2, "{receipt:?}");
  assert_eq!(receipt.runtime_guarded, 2, "{receipt:?}");
  assert_eq!(receipt.proven, 0, "{receipt:?}");
  assert_eq!(receipt.errors, 0, "{receipt:?}");
  assert!(receipt.diagnostics.is_empty(), "{receipt:?}");
  assert!(receipt.spec_slop.is_empty(), "{receipt:?}");
  assert_eq!(receipt.obligations[0].kind, "requires");
  assert_eq!(receipt.obligations[0].name.as_deref(), Some("valid"));
  assert_eq!(receipt.obligations[0].function, "bump");
  assert_eq!(receipt.obligations[1].kind, "ensures");
  assert_eq!(receipt.obligations[1].status, "runtime-guarded");
  assert_eq!(
    receipt.obligations[1].solver_status.as_deref(),
    Some("unavailable")
  );
  assert_eq!(receipt.open_goals.len(), 1, "{receipt:?}");
  assert_eq!(receipt.open_goals[0].goal_name, "bump_hit");
}

#[test]
fn broken_contract_is_an_error_obligation() {
  let source = "#[requires(x)]\nfn f(x: Int) -> Int = x\n";
  let receipt = run_receipt(source, None, &unavailable());
  assert_eq!(receipt.obligation_count(), 1, "{receipt:?}");
  assert_eq!(receipt.obligations[0].status, "error", "{receipt:?}");
  assert_eq!(receipt.errors, 1, "{receipt:?}");
  assert!(!receipt.diagnostics.is_empty(), "{receipt:?}");
}

#[test]
fn only_prefix_filters_obligations_by_function_name() {
  let source = "#[requires(x > 0)]\nfn bump(x: Int) -> Int = x\n\
                #[requires(x > 0)]\nfn drop(x: Int) -> Int = x\n";
  let receipt = run_receipt(source, Some("bum"), &unavailable());
  assert_eq!(receipt.obligation_count(), 1, "{receipt:?}");
  assert_eq!(receipt.obligations[0].function, "bump", "{receipt:?}");
  let none = run_receipt(source, Some("nomatch"), &unavailable());
  assert_eq!(none.obligation_count(), 0, "{none:?}");
}

#[test]
fn struct_invariant_is_a_runtime_guarded_obligation() {
  let source = "#[invariant(self.count >= 0)]\n\
                #[invariant(self.count <= 100)]\n\
                export struct Positive { count: Int }\n";
  let receipt = run_receipt(source, None, &unavailable());
  assert_eq!(receipt.obligation_count(), 2, "{receipt:?}");
  assert_eq!(receipt.runtime_guarded, 2, "{receipt:?}");
  assert!(!receipt.is_strictly_proven(), "{receipt:?}");
  assert_eq!(receipt.obligations[0].kind, "invariant");
  assert_eq!(receipt.obligations[0].function, "Positive::invariant_0");
  assert_eq!(receipt.obligations[0].status, "runtime-guarded");
  assert_eq!(
    receipt.obligations[0].name.as_deref(),
    Some("self.count >= 0")
  );
  assert_eq!(receipt.obligations[1].function, "Positive::invariant_1");
  assert_eq!(
    receipt.obligations[1].name.as_deref(),
    Some("self.count <= 100")
  );
  let filtered = run_receipt(source, Some("Positive"), &unavailable());
  assert_eq!(filtered.obligation_count(), 2, "{filtered:?}");
  let none = run_receipt(source, Some("nomatch"), &unavailable());
  assert_eq!(none.obligation_count(), 0, "{none:?}");
}

#[test]
fn unsat_solver_proves_ensures() {
  let source = "#[requires(x > 0)]\n#[ensures(result > x)]\nfn inc(x: Int) -> Int = x + 1\n";
  let solver = super::FnSolver {
    check_fn: |smt: &str| {
      if smt.contains("(not ") {
        SolverResult::Unsat
      } else {
        SolverResult::Sat(String::new())
      }
    },
  };
  let receipt = run_receipt(source, None, &solver);
  assert_eq!(receipt.proven, 2, "{receipt:?}");
  assert_eq!(receipt.obligations[1].status, "proven", "{receipt:?}");
  assert!(receipt.open_goals.is_empty(), "{receipt:?}");
  assert!(receipt.spec_slop.is_empty(), "{receipt:?}");
}

#[test]
fn sat_solver_yields_counterexample() {
  let source = "#[requires(x > 0)]\n#[ensures(result > x)]\nfn inc(x: Int) -> Int = x + 1\n";
  let solver = super::FnSolver {
    check_fn: |smt: &str| {
      if smt.contains("(not ") {
        SolverResult::Sat("(model (define-fun x () Int 0))".to_owned())
      } else {
        SolverResult::Sat(String::new())
      }
    },
  };
  let receipt = run_receipt(source, None, &solver);
  assert_eq!(receipt.counterexamples, 1, "{receipt:?}");
  assert_eq!(
    receipt.obligations[1].status, "counterexample",
    "{receipt:?}"
  );
  assert!(
    receipt.obligations[1]
      .counterexample
      .as_deref()
      .is_some_and(|model| model.contains("define-fun x")),
    "{receipt:?}"
  );
}

#[test]
fn unsatisfiable_requires_is_spec_slop() {
  let source =
    "#[requires(x > 0 && x < 0)]\n#[ensures(result > x)]\nfn inc(x: Int) -> Int = x + 1\n";
  let solver = super::FnSolver {
    check_fn: |_smt: &str| SolverResult::Unsat,
  };
  let receipt = run_receipt(source, None, &solver);
  assert!(
    receipt
      .spec_slop
      .iter()
      .any(|d| d.code == "togi/spec-slop" && d.message.contains("unsatisfiable requires")),
    "{receipt:?}"
  );
}

#[test]
fn ensures_without_result_is_spec_slop_even_without_solver() {
  let source = "#[ensures(x > 0)]\nfn f(x: Int) -> Int = x\n";
  let receipt = run_receipt(source, None, &unavailable());
  assert!(
    receipt
      .spec_slop
      .iter()
      .any(|d| { d.code == "togi/spec-slop" && d.message.contains("does not constrain result") }),
    "{receipt:?}"
  );
}
