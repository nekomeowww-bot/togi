//! SMT-LIB 2 emitter and Z3 process driver (ADR-0029).
//!
//! For each `#[ensures]` clause (and each return refinement) of a
//! lowered pure function, the emitter produces a proof obligation:
//! parameters and `result` are declared, `result` is tied to the
//! lowered body, every `#[requires]` and parameter refinement is
//! asserted, and the negation of the clause — strengthened with
//! safe-integer range conjuncts for executed `Int` arithmetic
//! nodes and their variable operands (S25: exact SMT integers vs.
//! rounding double arithmetic; comparison-only variables are not
//! bounded) — is asserted. `unsat` proves the clause; `sat` yields a
//! counterexample model. When no solver is available the
//! obligation stays `runtime-guarded`.
mod emit;
mod obligation;
mod solver;

#[cfg(test)]
mod tests;

pub use emit::{
  contains_div_or_mod,
  emit_loop_invariant_obligation,
  emit_proof_obligation,
  emit_requires_satisfiability,
  emit_smt_expr,
  sanitize_smt_name,
};
pub use obligation::{
  SmtObligation,
  clause_label,
  emit_obligations,
  ensures_expr,
  obligation_filename,
  sanitize_file_component,
};
pub use solver::{
  FixedSolver,
  FnSolver,
  Solver,
  SolverResult,
  Z3Solver,
  parse_solver_output,
  z3_timeout_arg,
};
