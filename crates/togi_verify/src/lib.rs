//! Verification of lowering, types, and generated output.
//!
//! `verify_package` (ADR-0029) runs the normal parse/HIR/type/contract
//! diagnostics for every file of a package, lowers each pure
//! function's `#[requires]` / `#[ensures]` clauses and refinements
//! into the Core Verification IR, discharges the resulting proof
//! obligations with SMT-LIB 2 / Z3, checks for specification slop
//! (unsatisfiable `requires`; `ensures` clauses that never constrain
//! `result`), and records extern/effectful calls as axioms with
//! structured Lean open goals for whatever remains unproven. A
//! clause with no solver verdict is `runtime-guarded` (codegen emits
//! a runtime assertion for it); a clause overlapping an error
//! diagnostic is an `error`.

pub mod ir;
pub mod lean;
pub mod smt;

use std::collections::BTreeSet;

pub use ir::{AxiomEntry, VClause, VExpr, VFunction, VRefinement, VType};
pub use lean::OpenGoal;
pub use smt::{FixedSolver, FnSolver, Solver, SolverResult, Z3Solver};
use togi_db::Diagnostic;

/// Crate name.
pub const NAME: &str = "togi_verify";

/// Returns the crate name.
#[must_use]
pub const fn name() -> &'static str {
  NAME
}

/// Returns the name of the `togi_hir` dependency.
#[must_use]
pub const fn togi_hir_name() -> &'static str {
  togi_hir::name()
}

/// Returns the name of the `togi_types` dependency.
#[must_use]
pub const fn togi_types_name() -> &'static str {
  togi_types::name()
}

/// Escapes a string for inclusion in JSON output.
#[must_use]
#[allow(clippy::format_push_string, reason = "one formatted append per escape")]
pub fn json_string(text: &str) -> String {
  let mut out = String::with_capacity(text.len());
  for ch in text.chars() {
    match ch {
      '"' => out.push_str("\\\""),
      '\\' => out.push_str("\\\\"),
      '\n' => out.push_str("\\n"),
      '\r' => out.push_str("\\r"),
      '\t' => out.push_str("\\t"),
      ch if (ch as u32) < 0x20 => {
        out.push_str(&format!("\\u{:04x}", ch as u32));
      },
      ch => out.push(ch),
    }
  }
  format!("\"{out}\"")
}

/// One `#[requires(...)]` / `#[ensures(...)]` clause of a function.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ContractObligation {
  /// Package-relative path of the file declaring the function.
  pub file: String,
  /// The owning function's name (`Type::name` for a method).
  pub function: String,
  /// `"requires"` or `"ensures"`.
  pub kind: String,
  /// The clause label, when written (`#[requires(valid: …)]`).
  pub name: Option<String>,
  /// `"proven"`, `"counterexample"`, `"runtime-guarded"`, or `"error"`.
  pub status: String,
  /// The counterexample model text, when the solver found one.
  pub counterexample: Option<String>,
  /// The solver verdict word (`unsat`, `sat`, `unknown`,
  /// `unavailable`, `unsupported`), when a solver was consulted.
  pub solver_status: Option<String>,
  /// Why the clause could not be lowered into the pure fragment.
  pub unsupported_reason: Option<String>,
}

/// One compiler diagnostic found while verifying a package.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct VerificationDiagnostic {
  /// Package-relative path of the file the diagnostic belongs to.
  pub file: String,
  /// The stable diagnostic code (`togi/…`).
  pub code: String,
  /// The diagnostic message.
  pub message: String,
  /// `"error"` or `"warning"`.
  pub severity: String,
  /// Byte range of the problem in `file` (0..0 when there is none).
  pub start: u32,
  /// Byte range of the problem in `file` (0..0 when there is none).
  pub end: u32,
}

/// The verification receipt for one package (ADR-0029).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct VerificationReceipt {
  /// Every contract clause found, after the `only_prefix` filter.
  pub obligations: Vec<ContractObligation>,
  /// Every diagnostic found in the package.
  pub diagnostics: Vec<VerificationDiagnostic>,
  /// How many obligations are `runtime-guarded`.
  pub runtime_guarded: usize,
  /// How many obligations have status `error`.
  pub errors: usize,
  /// How many obligations are `proven` by the solver.
  pub proven: usize,
  /// How many obligations have a counterexample.
  pub counterexamples: usize,
  /// Every extern/effectful call assumed as an axiom.
  pub axioms: Vec<AxiomEntry>,
  /// Structured open goals for unproven ensures obligations.
  pub open_goals: Vec<OpenGoal>,
  /// Specification-slop warnings (`togi/spec-slop`).
  pub spec_slop: Vec<VerificationDiagnostic>,
  /// Every lowered pure function, after the `only_prefix` filter.
  pub functions: Vec<VFunction>,
}

impl VerificationReceipt {
  /// How many obligations the receipt lists.
  #[must_use]
  pub const fn obligation_count(&self) -> usize {
    self.obligations.len()
  }

  /// How many diagnostics the receipt lists.
  #[must_use]
  pub const fn diagnostic_count(&self) -> usize {
    self.diagnostics.len()
  }

  /// Whether every obligation is proven and there are no error
  /// diagnostics (the `--strict` success condition).
  #[must_use]
  pub fn is_strictly_proven(&self) -> bool {
    self.proven == self.obligations.len()
      && self
        .diagnostics
        .iter()
        .all(|diagnostic| diagnostic.severity != "error")
  }
}

fn range_of(diagnostic: &Diagnostic) -> (u32, u32) {
  diagnostic.range().map_or((0, 0), |range| {
    (u32::from(range.start()), u32::from(range.end()))
  })
}

const fn overlaps(start: u32, end: u32, other_start: u32, other_end: u32) -> bool {
  start < other_end && other_start < end
}

fn spec_slop(file: &str, message: &str, start: u32, end: u32) -> VerificationDiagnostic {
  VerificationDiagnostic {
    file: file.to_owned(),
    code: "togi/spec-slop".to_owned(),
    message: message.to_owned(),
    severity: "warning".to_owned(),
    start,
    end,
  }
}

struct PendingFunction {
  file: String,
  display_name: String,
  plain_name: String,
  file_index: usize,
}

/// Runs the whole-compiler diagnostics for every file of `package`
/// and discharges its contract obligations with `solver`.
///
/// Collects their contract clauses into a receipt. When `only_prefix`
/// is given, only obligations whose file path or function name starts
/// with it are listed (diagnostics are always package-wide).
#[must_use]
#[allow(
  clippy::too_many_lines,
  reason = "one linear pipeline: diagnose, lower, discharge, collect"
)]
pub fn verify_package_with_solver(
  db: &dyn togi_db::Db,
  package: togi_db::Package,
  only_prefix: Option<&str>,
  solver: &dyn Solver,
) -> VerificationReceipt {
  let mut receipt = VerificationReceipt::default();
  // First pass: diagnostics, error ranges, and every function body.
  let mut pending: Vec<PendingFunction> = Vec::new();
  let mut bodies: Vec<togi_hir::BodyWithSourceMap> = Vec::new();
  let mut error_ranges_by_file: Vec<Vec<(u32, u32)>> = Vec::new();

  for (file_index, file) in package.files(db).iter().copied().enumerate() {
    let file_path = file.path(db).to_owned();
    let diagnostics = togi_types::module_diagnostics(db, package, file);
    let mut error_ranges: Vec<(u32, u32)> = Vec::new();
    for diagnostic in &diagnostics {
      let (start, end) = range_of(diagnostic);
      if !diagnostic.is_warning() {
        error_ranges.push((start, end));
      }
      receipt.diagnostics.push(VerificationDiagnostic {
        file: file_path.clone(),
        code: diagnostic.code().to_owned(),
        message: diagnostic.message().to_owned(),
        severity: if diagnostic.is_warning() {
          "warning".to_owned()
        } else {
          "error".to_owned()
        },
        start,
        end,
      });
    }
    error_ranges_by_file.push(error_ranges);
    let tree = togi_hir::module_item_tree(db, file);
    for item in &tree.items {
      let togi_hir::Item::Function(item) = item else {
        continue;
      };
      let function = item.receiver.as_ref().map_or_else(
        || item.name.clone(),
        |receiver| {
          format!(
            "{}::{}",
            receiver.names.last().map_or("", String::as_str),
            item.name
          )
        },
      );
      pending.push(PendingFunction {
        file: file_path.clone(),
        display_name: function,
        plain_name: item.name.clone(),
        file_index,
      });
      bodies.push(togi_hir::function_body_with_source_map(db, file, item.id));
    }
  }

  // Pure callees: effect-free functions anywhere in the package.
  let mut pure_callees: BTreeSet<String> = BTreeSet::new();
  for (entry, with) in pending.iter().zip(&bodies) {
    let has_effects = with
      .body
      .effects
      .as_ref()
      .is_some_and(|effects| !effects.is_empty());
    if !has_effects {
      pure_callees.insert(entry.plain_name.clone());
      pure_callees.insert(entry.display_name.clone());
    }
  }
  // The `result` binding is always in scope in ensures clauses.
  pure_callees.remove("result");

  let mut axioms: Vec<AxiomEntry> = Vec::new();
  let mut functions: Vec<VFunction> = Vec::new();
  for (entry, with) in pending.iter().zip(&bodies) {
    functions.push(ir::lower_function(
      &entry.file,
      &entry.display_name,
      &with.body,
      &pure_callees,
      &mut axioms,
    ));
  }
  axioms.sort();
  receipt.axioms = axioms;

  // Per-function bookkeeping parallel to `functions`.
  let matches_only = |file: &str, function: &str| -> bool {
    only_prefix.is_none_or(|prefix| file.starts_with(prefix) || function.starts_with(prefix))
  };

  for (index, (entry, with)) in pending.iter().zip(&bodies).enumerate() {
    let function = &functions[index];
    let error_ranges = &error_ranges_by_file[entry.file_index];
    // Syntactic spec-slop: an ensures clause that never names
    // `result` does not constrain the return value (ADR-0029).
    for (clause_index, clause) in with.body.ensures.iter().enumerate() {
      if !ir::hir_references(&with.body, clause.expr, "result") {
        let (start, end) = with
          .source_map
          .ensures_ranges
          .get(clause_index)
          .map_or((0, 0), |range| {
            (u32::from(range.start()), u32::from(range.end()))
          });
        receipt.spec_slop.push(spec_slop(
          &entry.file,
          "ensures clause does not constrain result",
          start,
          end,
        ));
      }
    }
    // Unsatisfiable requires (via the solver; needs a lowered body
    // is not required — only the hypotheses must lower). A `sat`
    // verdict discharges the requires clauses themselves (they are
    // satisfiable, hence not slop); `unsat` is spec-slop.
    let requires_satisfied = match smt::emit_requires_satisfiability(function) {
      Some(script) => match solver.check(&script) {
        SolverResult::Sat(_) => true,
        SolverResult::Unsat => {
          receipt
            .spec_slop
            .push(spec_slop(&entry.file, "unsatisfiable requires", 0, 0));
          false
        },
        SolverResult::Unknown(_) | SolverResult::Unavailable(_) => false,
      },
      None => false,
    };

    if !matches_only(&entry.file, &entry.display_name) {
      continue;
    }

    let push_obligation = |receipt: &mut VerificationReceipt,
                           kind: &str,
                           name: Option<String>,
                           range: Option<(u32, u32)>,
                           unsupported_reason: Option<String>,
                           clause_expr: Option<&VExpr>| {
      let is_error = range.is_some_and(|(start, end)| {
        error_ranges
          .iter()
          .any(|&(other_start, other_end)| overlaps(start, end, other_start, other_end))
      });
      let mut obligation = ContractObligation {
        file: entry.file.clone(),
        function: entry.display_name.clone(),
        kind: kind.to_owned(),
        name,
        status: if is_error {
          "error".to_owned()
        } else {
          "runtime-guarded".to_owned()
        },
        counterexample: None,
        solver_status: unsupported_reason
          .as_ref()
          .map(|_| "unsupported".to_owned()),
        unsupported_reason,
      };
      // A satisfiable requires clause is discharged.
      if !is_error && kind == "requires" && requires_satisfied {
        "proven".clone_into(&mut obligation.status);
        obligation.solver_status = Some("sat".to_owned());
      }
      // Discharge ensures obligations with the solver.
      if !is_error
        && kind == "ensures"
        && let Some(expr) = clause_expr
        && let Some(script) = smt::emit_proof_obligation(function, expr)
      {
        match solver.check(&script) {
          SolverResult::Unsat => {
            "proven".clone_into(&mut obligation.status);
            obligation.solver_status = Some("unsat".to_owned());
          },
          SolverResult::Sat(model) => {
            "counterexample".clone_into(&mut obligation.status);
            obligation.solver_status = Some("sat".to_owned());
            obligation.counterexample = Some(model);
          },
          SolverResult::Unknown(_) => {
            obligation.solver_status = Some("unknown".to_owned());
          },
          SolverResult::Unavailable(_) => {
            obligation.solver_status = Some("unavailable".to_owned());
          },
        }
      }
      receipt.obligations.push(obligation);
    };

    for (clause_index, clause) in function.requires.iter().enumerate() {
      let range = with
        .source_map
        .requires_ranges
        .get(clause_index)
        .map(|range| (u32::from(range.start()), u32::from(range.end())));
      push_obligation(
        &mut receipt,
        "requires",
        clause.name.clone(),
        range,
        clause.unsupported_reason.clone(),
        clause.expr.as_ref(),
      );
    }
    for (clause_index, clause) in function.ensures.iter().enumerate() {
      let range = with
        .source_map
        .ensures_ranges
        .get(clause_index)
        .map(|range| (u32::from(range.start()), u32::from(range.end())));
      push_obligation(
        &mut receipt,
        "ensures",
        clause.name.clone(),
        range,
        clause.unsupported_reason.clone(),
        clause.expr.as_ref(),
      );
    }
    // Return refinements are ensures obligations.
    for guard in &function.refinements {
      if !guard.is_return {
        continue;
      }
      push_obligation(
        &mut receipt,
        "ensures",
        Some("return".to_owned()),
        None,
        guard.unsupported_reason.clone(),
        guard.expr.as_ref(),
      );
    }
  }

  // Open goals for every listed-but-unproven ensures obligation.
  for obligation in &receipt.obligations {
    if obligation.kind != "ensures" || obligation.status == "proven" {
      continue;
    }
    let Some(function) = functions.iter().find(|function| {
      function.file == obligation.file && function.function == obligation.function
    }) else {
      continue;
    };
    let goal = resolve_open_goal(function, obligation);
    if let Some(goal) = goal {
      receipt.open_goals.push(goal);
    }
  }

  receipt.functions = functions
    .iter()
    .filter(|function| matches_only(&function.file, &function.function))
    .cloned()
    .collect();

  receipt.runtime_guarded = receipt
    .obligations
    .iter()
    .filter(|obligation| obligation.status == "runtime-guarded")
    .count();
  receipt.proven = receipt
    .obligations
    .iter()
    .filter(|obligation| obligation.status == "proven")
    .count();
  receipt.counterexamples = receipt
    .obligations
    .iter()
    .filter(|obligation| obligation.status == "counterexample")
    .count();
  receipt.errors = receipt
    .obligations
    .iter()
    .filter(|obligation| obligation.status == "error")
    .count();
  receipt
}

fn resolve_open_goal(function: &VFunction, obligation: &ContractObligation) -> Option<OpenGoal> {
  for (index, clause) in function.ensures.iter().enumerate() {
    if clause.name == obligation.name {
      let expr = clause.expr.as_ref()?;
      return Some(lean::open_goal_for(
        function,
        "ensures",
        clause.name.as_deref(),
        index,
        expr,
      ));
    }
  }
  if obligation.name.as_deref() == Some("return") {
    for guard in &function.refinements {
      if guard.is_return {
        let expr = guard.expr.as_ref()?;
        return Some(lean::open_goal_for(
          function,
          "ensures",
          Some("return"),
          0,
          expr,
        ));
      }
    }
  }
  None
}

/// Runs the whole-compiler diagnostics for every file of `package`
/// and discharges its contracts with the default Z3 driver
/// (`TOGI_Z3_BIN` or `z3` on `PATH`).
///
/// Collects their contract clauses into a receipt. When `only_prefix`
/// is given, only obligations whose file path or function name starts
/// with it are listed (diagnostics are always package-wide).
#[must_use]
pub fn verify_package(
  db: &dyn togi_db::Db,
  package: togi_db::Package,
  only_prefix: Option<&str>,
) -> VerificationReceipt {
  verify_package_with_solver(db, package, only_prefix, &Z3Solver::new())
}

#[cfg(test)]
mod tests {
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
  fn unsat_solver_proves_ensures() {
    let source = "#[requires(x > 0)]\n#[ensures(result > x)]\nfn inc(x: Int) -> Int = x + 1\n";
    // A solver that answers `sat` to the requires-satisfiability
    // check (so no spec-slop) and `unsat` to the proof obligation.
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
    // Both the (satisfiable) requires and the proven ensures count.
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
}
