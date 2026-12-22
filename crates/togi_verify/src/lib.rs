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

mod discharge;
mod receipt;
mod verify;

#[cfg(test)]
mod tests;

pub use ir::{
  AxiomEntry,
  VClause,
  VContract,
  VExpr,
  VFunction,
  VLoopInvariant,
  VRefinement,
  VType,
};
pub use lean::OpenGoal;
pub use receipt::{
  ContractObligation,
  SolverIdentity,
  VerificationDiagnostic,
  VerificationReceipt,
  json_string,
};
pub use smt::{FixedSolver, FnSolver, Solver, SolverResult, Z3Solver};
pub use verify::{verify_package, verify_package_with_solver};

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
