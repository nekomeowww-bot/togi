use std::collections::BTreeSet;

use togi_db::{Database, Package, SourceFile};
use togi_syntax::FileKind;

use super::{FixedSolver, Solver, SolverResult, emit_obligations, emit_requires_satisfiability};
use crate::ir::lower_function;

fn lower(source: &str, function: &str) -> crate::ir::VFunction {
  let db = Database::default();
  let file = SourceFile::new(&db, "main.tg".to_owned(), source.to_owned(), FileKind::Tg);
  let package = Package::new(&db, String::new(), vec![file]);
  let _ = package;
  let tree = togi_hir::module_item_tree(&db, file);
  let mut axioms = Vec::new();
  for item in &tree.items {
    if let togi_hir::Item::Function(item) = item
      && item.name == function
    {
      let with = togi_hir::function_body_with_source_map(&db, file, item.id);
      return lower_function(
        "main.tg",
        &item.name,
        &with.body,
        &BTreeSet::new(),
        &mut axioms,
      );
    }
  }
  panic!("function {function} not found");
}

#[test]
fn emits_proof_obligation_for_inc() {
  let source = "#[requires(x > 0)]\n#[ensures(result > x)]\nfn inc(x: Int) -> Int = x + 1\n";
  let function = lower(source, "inc");
  let obligations = emit_obligations(&function);
  assert_eq!(obligations.len(), 1, "{obligations:?}");
  let content = &obligations[0].content;
  assert!(content.contains("(set-logic ALL)"), "{content}");
  assert!(content.contains("(declare-const x Int)"), "{content}");
  assert!(content.contains("(declare-const result Int)"), "{content}");
  assert!(content.contains("(assert (= result (+ x 1)))"), "{content}");
  assert!(content.contains("(assert (> x 0))"), "{content}");
  assert!(content.contains("(assert (not (> result x)))"), "{content}");
  assert!(content.contains("(check-sat)"), "{content}");
  assert!(content.contains("(get-model)"), "{content}");
}

#[test]
fn emits_if_else_for_clamp() {
  let source = "#[ensures(result >= 0)]\n\
                fn clamp(x: Int) -> Int = if x < 0 { 0 } else { x }\n";
  let function = lower(source, "clamp");
  let obligations = emit_obligations(&function);
  assert_eq!(obligations.len(), 1, "{function:?}");
  let content = &obligations[0].content;
  assert!(content.contains("(ite (< x 0) 0 x)"), "{content}");
}

#[test]
fn requires_satisfiability_script_and_mock_verdicts() {
  let source = "#[requires(x > 0)]\n#[ensures(result > x)]\nfn inc(x: Int) -> Int = x + 1\n";
  let function = lower(source, "inc");
  let script = emit_requires_satisfiability(&function).unwrap();
  assert!(script.contains("(assert (> x 0))"), "{script}");
  assert!(script.contains("(check-sat)"), "{script}");

  let unsat = FixedSolver(SolverResult::Unsat);
  assert_eq!(unsat.check(&script), SolverResult::Unsat);
  let sat = FixedSolver(SolverResult::Sat(
    "(model (define-fun x () Int 0))".to_owned(),
  ));
  assert!(matches!(sat.check(&script), SolverResult::Sat(_)));
  let unavailable = FixedSolver(SolverResult::Unavailable("no z3".to_owned()));
  assert!(matches!(
    unavailable.check(&script),
    SolverResult::Unavailable(_)
  ));
}
