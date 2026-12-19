use crate::{
  ir::{VExpr, VFunction},
  lean::{self, OpenGoal},
  receipt::{ContractObligation, VerificationReceipt},
  smt::{self, Solver, SolverResult},
};

const fn overlaps(start: u32, end: u32, other_start: u32, other_end: u32) -> bool {
  start < other_end && other_start < end
}

pub struct Discharge<'a> {
  pub file: &'a str,
  pub function_name: &'a str,
  pub function: &'a VFunction,
  pub error_ranges: &'a [(u32, u32)],
  pub requires_satisfied: bool,
  pub solver: &'a dyn Solver,
}

impl Discharge<'_> {
  pub fn push(
    &self,
    receipt: &mut VerificationReceipt,
    kind: &str,
    name: Option<String>,
    range: Option<(u32, u32)>,
    unsupported_reason: Option<String>,
    clause_expr: Option<&VExpr>,
  ) {
    let is_error = range.is_some_and(|(start, end)| {
      self
        .error_ranges
        .iter()
        .any(|&(other_start, other_end)| overlaps(start, end, other_start, other_end))
    });
    let mut obligation = ContractObligation {
      file: self.file.to_owned(),
      function: self.function_name.to_owned(),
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
    if !is_error && kind == "requires" && self.requires_satisfied {
      "proven".clone_into(&mut obligation.status);
      obligation.solver_status = Some("sat".to_owned());
    }
    if !is_error
      && kind == "ensures"
      && let Some(expr) = clause_expr
      && let Some(script) = smt::emit_proof_obligation(self.function, expr)
    {
      match self.solver.check(&script) {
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
          lean_fallback(&mut obligation, self.function, expr);
        },
        SolverResult::Unavailable(_) => {
          obligation.solver_status = Some("unavailable".to_owned());
          lean_fallback(&mut obligation, self.function, expr);
        },
      }
    }
    receipt.obligations.push(obligation);
  }

  pub fn clauses(&self, receipt: &mut VerificationReceipt, with: &togi_hir::BodyWithSourceMap) {
    for (clause_index, clause) in self.function.requires.iter().enumerate() {
      let range = with
        .source_map
        .requires_ranges
        .get(clause_index)
        .map(|range| (u32::from(range.start()), u32::from(range.end())));
      self.push(
        receipt,
        "requires",
        clause.name.clone(),
        range,
        clause.unsupported_reason.clone(),
        clause.expr.as_ref(),
      );
    }
    for (clause_index, clause) in self.function.ensures.iter().enumerate() {
      let range = with
        .source_map
        .ensures_ranges
        .get(clause_index)
        .map(|range| (u32::from(range.start()), u32::from(range.end())));
      self.push(
        receipt,
        "ensures",
        clause.name.clone(),
        range,
        clause.unsupported_reason.clone(),
        clause.expr.as_ref(),
      );
    }
    for guard in &self.function.refinements {
      if guard.is_return {
        self.push(
          receipt,
          "ensures",
          Some("return".to_owned()),
          None,
          guard.unsupported_reason.clone(),
          guard.expr.as_ref(),
        );
      }
    }
  }
}

/// Lean fallback for an `ensures` obligation Z3 could not decide
/// (`Unknown`/`Unavailable` — never attempted after a `Sat`
/// counterexample, which is a real refutation). Only a `Proven`
/// Lean verdict changes the obligation; `HasSorry`, `Failed`, and
/// `Unavailable` keep the status/solver status Z3 produced.
///
/// The ambient fallback is opt-in via a non-empty `TOGI_LEAN_BIN`:
/// `verify_package_with_solver` also drives fake/unavailable test
/// solvers whose asserted `runtime-guarded` outcomes must stay
/// deterministic regardless of a `lean` binary on `PATH`. The
/// explicit `sumu verify --check-lean` path is itself the opt-in
/// and always uses PATH discovery. (`Discharge` sees only its own
/// function, so the script carries that function's `def` plus the
/// theorem; cross-function helpers are not in scope here.)
fn lean_fallback(obligation: &mut ContractObligation, function: &VFunction, expr: &VExpr) {
  if std::env::var_os("TOGI_LEAN_BIN").is_none_or(|value| value.is_empty()) {
    return;
  }
  let goal = lean::goal_name(&function.function, "ensures", obligation.name.as_deref(), 0);
  let checker = lean::LocalLeanChecker::default();
  if lean::try_prove_obligation(
    &checker,
    std::slice::from_ref(function),
    function,
    &goal,
    expr,
  ) == lean::LeanCheckResult::Proven
  {
    "proven".clone_into(&mut obligation.status);
    obligation.solver_status = Some("lean-proven".to_owned());
  }
}

pub fn resolve_open_goal(
  function: &VFunction,
  obligation: &ContractObligation,
) -> Option<OpenGoal> {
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

pub fn count_status(receipt: &VerificationReceipt, status: &str) -> usize {
  receipt
    .obligations
    .iter()
    .filter(|obligation| obligation.status == status)
    .count()
}
