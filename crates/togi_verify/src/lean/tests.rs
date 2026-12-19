use std::collections::BTreeSet;

use togi_db::{Database, Package, SourceFile};
use togi_syntax::FileKind;

use super::{emit_lean_module, emit_lean_prop, emit_lean_term, open_goal_for};
use crate::{
  VerificationReceipt,
  ir::{VBinaryOp, VExpr, lower_function},
};

fn lower(source: &str, function: &str) -> (crate::ir::VFunction, Vec<crate::ir::AxiomEntry>) {
  let db = Database::default();
  let file = SourceFile::new(&db, "main.tg".to_owned(), source.to_owned(), FileKind::Tg);
  let _package = Package::new(&db, String::new(), vec![file]);
  let tree = togi_hir::module_item_tree(&db, file);
  let mut axioms = Vec::new();
  for item in &tree.items {
    if let togi_hir::Item::Function(item) = item
      && item.name == function
    {
      let with = togi_hir::function_body_with_source_map(&db, file, item.id);
      let lowered = lower_function(
        "main.tg",
        &item.name,
        &with.body,
        &BTreeSet::new(),
        &mut axioms,
      );
      return (lowered, axioms);
    }
  }
  panic!("function {function} not found");
}

#[test]
fn lean_export_def_theorem_and_open_goal() {
  let source = "#[requires(valid: x > 0)]\n\
                #[ensures(hit: result > x)]\n\
                fn inc(x: Int) -> Int = x + 1\n";
  let (function, _axioms) = lower(source, "inc");
  let receipt = VerificationReceipt::default();
  let lean = emit_lean_module(&receipt, std::slice::from_ref(&function));
  assert!(
    lean.contains("def inc (x : Int) : Int := (x + 1)"),
    "{lean}"
  );
  assert!(lean.contains("theorem inc_hit"), "{lean}");
  assert!(lean.contains("(h_valid : (x > 0))"), "{lean}");
  assert!(lean.contains(":= by sorry"), "{lean}");

  let clause = &function.ensures[0];
  let goal = open_goal_for(
    &function,
    "ensures",
    clause.name.as_deref(),
    0,
    clause.expr.as_ref().unwrap(),
  );
  assert_eq!(goal.goal_name, "inc_hit");
  assert_eq!(goal.hypotheses.len(), 1);
  assert!(goal.target.contains("(x + 1)"), "{}", goal.target);
  assert!(
    goal.lean_skeleton.contains("theorem inc_hit"),
    "{}",
    goal.lean_skeleton
  );
}

fn bin(op: VBinaryOp, left: VExpr, right: VExpr) -> VExpr {
  VExpr::Binary(op, Box::new(left), Box::new(right))
}

#[test]
fn lean_prop_vs_term_operators() {
  let expr = bin(
    VBinaryOp::And,
    bin(VBinaryOp::Ge, VExpr::Var("x".to_owned()), VExpr::IntLit(0)),
    bin(VBinaryOp::Le, VExpr::Var("x".to_owned()), VExpr::IntLit(10)),
  );
  let prop = emit_lean_prop(&expr);
  assert_eq!(prop, "((x ≥ 0) ∧ (x ≤ 10))", "{prop}");
  assert!(!prop.contains("&&"), "{prop}");
  let term = emit_lean_term(&expr);
  assert_eq!(term, "((decide (x ≥ 0)) && (decide (x ≤ 10)))", "{term}");
  assert!(!term.contains('∧'), "{term}");

  let eq = bin(VBinaryOp::Eq, VExpr::Var("x".to_owned()), VExpr::IntLit(1));
  assert_eq!(emit_lean_prop(&eq), "(x = 1)");
  assert_eq!(emit_lean_term(&eq), "(decide (x = 1))");
  let ne = bin(VBinaryOp::Ne, VExpr::Var("x".to_owned()), VExpr::IntLit(1));
  assert_eq!(emit_lean_prop(&ne), "(x ≠ 1)");
  assert_eq!(emit_lean_term(&ne), "(decide (x ≠ 1))");

  let not = VExpr::Unary(crate::ir::VUnaryOp::Not, Box::new(eq));
  assert_eq!(emit_lean_prop(&not), "(¬ (x = 1))");
  assert_eq!(emit_lean_term(&not), "(!(decide (x = 1)))");
}

#[test]
fn lean_bool_returning_def_and_prop_theorem() {
  let source = "#[requires(lo <= x && x <= hi)]\n\
                #[ensures(hit: result)]\n\
                fn in_range(x: Int, lo: Int, hi: Int) -> Bool = x >= lo && x <= hi\n";
  let (function, _axioms) = lower(source, "in_range");
  let receipt = VerificationReceipt::default();
  let lean = emit_lean_module(&receipt, std::slice::from_ref(&function));
  assert!(
    lean.contains(
      "def in_range (x : Int) (lo : Int) (hi : Int) : Bool := \
       ((decide (x ≥ lo)) && (decide (x ≤ hi)))"
    ),
    "{lean}"
  );
  assert!(lean.contains("(h_req_0 : ((lo ≤ x) ∧ (x ≤ hi)))"), "{lean}");
  assert!(lean.contains("theorem in_range_hit"), "{lean}");
  // `result` is substituted by the body, which in Prop context is
  // the conjunction of its comparisons.
  assert!(
    lean.contains(": ((x ≥ lo) ∧ (x ≤ hi)) := by sorry"),
    "{lean}"
  );
}

#[test]
fn extern_calls_become_axioms() {
  let source = "fn f(x: Int) -> Int = external(x)\n";
  let (_function, axioms) = lower(source, "f");
  assert_eq!(axioms.len(), 1, "{axioms:?}");
  assert_eq!(axioms[0].callee, "external");
  assert_eq!(axioms[0].function, "f");
  let json = super::axioms_json(&axioms);
  assert!(json.contains("\"callee\":\"external\""), "{json}");
}
