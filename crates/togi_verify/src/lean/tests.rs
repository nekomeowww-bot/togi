use std::collections::BTreeSet;

use togi_db::{Database, Package, SourceFile};
use togi_syntax::FileKind;

use super::{emit_lean_module, open_goal_for};
use crate::{VerificationReceipt, ir::lower_function};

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
