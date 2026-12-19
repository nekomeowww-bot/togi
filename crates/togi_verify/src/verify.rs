use std::collections::BTreeSet;

use togi_db::Diagnostic;

use crate::{
  discharge::{Discharge, count_status, resolve_open_goal},
  ir::{AxiomEntry, VFunction},
  receipt::{VerificationDiagnostic, VerificationReceipt},
  smt::{self, Solver, SolverResult, Z3Solver},
};

fn range_of(diagnostic: &Diagnostic) -> (u32, u32) {
  diagnostic.range().map_or((0, 0), |range| {
    (u32::from(range.start()), u32::from(range.end()))
  })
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

struct Collected {
  pending: Vec<PendingFunction>,
  bodies: Vec<togi_hir::BodyWithSourceMap>,
  error_ranges_by_file: Vec<Vec<(u32, u32)>>,
}

fn collect(
  db: &dyn togi_db::Db,
  package: togi_db::Package,
  only_prefix: Option<&str>,
  receipt: &mut VerificationReceipt,
) -> Collected {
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
      // Struct invariants (ADR-0029) are runtime-guarded at
      // construction; list each one explicitly so `sumu verify`
      // never silently omits it.
      if let togi_hir::Item::Struct(item) = item {
        for (index, text) in item.invariants.iter().enumerate() {
          let function = format!("{}::invariant_{index}", item.name);
          if !matches_only(only_prefix, &file_path, &function) {
            continue;
          }
          receipt
            .obligations
            .push(crate::receipt::ContractObligation {
              file: file_path.clone(),
              function,
              kind: "invariant".to_owned(),
              name: Some(text.clone()),
              status: "runtime-guarded".to_owned(),
              counterexample: None,
              solver_status: None,
              unsupported_reason: None,
            });
        }
        continue;
      }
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
  Collected {
    pending,
    bodies,
    error_ranges_by_file,
  }
}

fn pure_callees(
  pending: &[PendingFunction],
  bodies: &[togi_hir::BodyWithSourceMap],
) -> BTreeSet<String> {
  let mut pure_callees: BTreeSet<String> = BTreeSet::new();
  for (entry, with) in pending.iter().zip(bodies) {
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
  pure_callees.remove("result");
  pure_callees
}

fn lower_all(
  pending: &[PendingFunction],
  bodies: &[togi_hir::BodyWithSourceMap],
  pure_callees: &BTreeSet<String>,
  receipt: &mut VerificationReceipt,
) -> Vec<VFunction> {
  let mut axioms: Vec<AxiomEntry> = Vec::new();
  let mut functions: Vec<VFunction> = Vec::new();
  for (entry, with) in pending.iter().zip(bodies) {
    functions.push(crate::ir::lower_function(
      &entry.file,
      &entry.display_name,
      &with.body,
      pure_callees,
      &mut axioms,
    ));
  }
  axioms.sort();
  receipt.axioms = axioms;
  functions
}

fn check_result_slop(
  entry: &PendingFunction,
  with: &togi_hir::BodyWithSourceMap,
  receipt: &mut VerificationReceipt,
) {
  for (clause_index, clause) in with.body.ensures.iter().enumerate() {
    if !crate::ir::hir_references(&with.body, clause.expr, "result") {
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
}

fn check_requires(
  function: &VFunction,
  solver: &dyn Solver,
  file: &str,
  receipt: &mut VerificationReceipt,
) -> bool {
  match smt::emit_requires_satisfiability(function) {
    Some(script) => match solver.check(&script) {
      SolverResult::Sat(_) => true,
      SolverResult::Unsat => {
        receipt
          .spec_slop
          .push(spec_slop(file, "unsatisfiable requires", 0, 0));
        false
      },
      SolverResult::Unknown(_) | SolverResult::Unavailable(_) => false,
    },
    None => false,
  }
}

fn matches_only(only_prefix: Option<&str>, file: &str, function: &str) -> bool {
  only_prefix.is_none_or(|prefix| file.starts_with(prefix) || function.starts_with(prefix))
}

/// Runs the whole-compiler diagnostics for every file of `package`
/// and discharges its contract obligations with `solver`.
///
/// Collects their contract clauses into a receipt. When `only_prefix`
/// is given, only obligations whose file path or function name starts
/// with it are listed (diagnostics are always package-wide).
#[must_use]
pub fn verify_package_with_solver(
  db: &dyn togi_db::Db,
  package: togi_db::Package,
  only_prefix: Option<&str>,
  solver: &dyn Solver,
) -> VerificationReceipt {
  let mut receipt = VerificationReceipt::default();
  let collected = collect(db, package, only_prefix, &mut receipt);
  let pure = pure_callees(&collected.pending, &collected.bodies);
  let functions = lower_all(&collected.pending, &collected.bodies, &pure, &mut receipt);

  for (index, (entry, with)) in collected.pending.iter().zip(&collected.bodies).enumerate() {
    let function = &functions[index];
    check_result_slop(entry, with, &mut receipt);
    let requires_satisfied = check_requires(function, solver, &entry.file, &mut receipt);
    if !matches_only(only_prefix, &entry.file, &entry.display_name) {
      continue;
    }
    Discharge {
      file: &entry.file,
      function_name: &entry.display_name,
      function,
      error_ranges: &collected.error_ranges_by_file[entry.file_index],
      requires_satisfied,
      solver,
    }
    .clauses(&mut receipt, with);
  }

  for obligation in &receipt.obligations {
    if obligation.kind != "ensures" || obligation.status == "proven" {
      continue;
    }
    let Some(function) = functions.iter().find(|function| {
      function.file == obligation.file && function.function == obligation.function
    }) else {
      continue;
    };
    if let Some(goal) = resolve_open_goal(function, obligation) {
      receipt.open_goals.push(goal);
    }
  }

  receipt.functions = functions
    .iter()
    .filter(|function| matches_only(only_prefix, &function.file, &function.function))
    .cloned()
    .collect();
  receipt.runtime_guarded = count_status(&receipt, "runtime-guarded");
  receipt.proven = count_status(&receipt, "proven");
  receipt.counterexamples = count_status(&receipt, "counterexample");
  receipt.errors = count_status(&receipt, "error");
  receipt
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
