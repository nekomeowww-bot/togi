//! Lean 4 exporter and axioms manifest (ADR-0029).
//!
//! Effect-free functions from the Core Verification IR become Lean
//! `def`s, and each `#[ensures]` clause (plus each return refinement)
//! becomes a named theorem carrying the `#[requires]` hypotheses,
//! proved `by sorry` — the open goal an agent or human closes
//! incrementally. Every extern/effectful call is an axiom, listed in
//! the manifest (`axioms.json` under `--emit-lean`).

use crate::{
  VerificationReceipt,
  ir::{AxiomEntry, VBinaryOp, VExpr, VFunction, VUnaryOp},
  smt::clause_label,
};

/// One structured open goal (ADR-0029's agent-friendly loop): the
/// goal's name, the facts available, the target to prove, and a
/// pasteable Lean skeleton.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct OpenGoal {
  /// The source file declaring the function.
  pub file: String,
  /// The owning function's name.
  pub function: String,
  /// The goal name (`<fn>_<clause>`, Lean-identifier safe).
  pub goal_name: String,
  /// Hypothesis renderings (`h_valid : x > 0`), in order.
  pub hypotheses: Vec<String>,
  /// The target proposition, in Lean syntax.
  pub target: String,
  /// The pasteable theorem skeleton (`theorem … := by sorry`).
  pub lean_skeleton: String,
}

/// Renders an IR expression as Lean 4.
#[must_use]
pub fn emit_lean_expr(expr: &VExpr) -> String {
  match expr {
    VExpr::Var(name) => lean_ident(name),
    VExpr::IntLit(value) => value.to_string(),
    VExpr::BoolLit(value) => value.to_string(),
    VExpr::Unary(VUnaryOp::Neg, operand) => format!("(-{})", emit_lean_expr(operand)),
    VExpr::Unary(VUnaryOp::Not, operand) => format!("(!{})", emit_lean_expr(operand)),
    VExpr::Binary(op, left, right) => {
      let symbol = match op {
        VBinaryOp::Add => "+",
        VBinaryOp::Sub => "-",
        VBinaryOp::Mul => "*",
        VBinaryOp::Div => "/",
        VBinaryOp::Mod => "%",
        VBinaryOp::Eq => "==",
        VBinaryOp::Ne => "!=",
        VBinaryOp::Lt => "<",
        VBinaryOp::Le => "≤",
        VBinaryOp::Gt => ">",
        VBinaryOp::Ge => "≥",
        VBinaryOp::And => "&&",
        VBinaryOp::Or => "||",
      };
      format!(
        "({} {} {})",
        emit_lean_expr(left),
        symbol,
        emit_lean_expr(right)
      )
    },
    VExpr::If {
      cond,
      then_branch,
      else_branch,
    } => format!(
      "(if {} then {} else {})",
      emit_lean_expr(cond),
      emit_lean_expr(then_branch),
      emit_lean_expr(else_branch)
    ),
    VExpr::Let { name, value, body } => format!(
      "(let {} := {}; {})",
      lean_ident(name),
      emit_lean_expr(value),
      emit_lean_expr(body)
    ),
    VExpr::Call { name, args } => {
      let mut out = lean_ident(name);
      for arg in args {
        out.push(' ');
        out.push_str(&emit_lean_expr(arg));
      }
      out
    },
  }
}

/// Makes a name safe to use as a Lean identifier.
#[must_use]
pub fn lean_ident(name: &str) -> String {
  let cleaned: String = name
    .chars()
    .map(|c| {
      if c.is_alphanumeric() || c == '_' {
        c
      } else {
        '_'
      }
    })
    .collect();
  let cleaned = cleaned.trim_matches('_').to_owned();
  // Lean keywords that would otherwise break a definition header.
  match cleaned.as_str() {
    "" => "x".to_owned(),
    "theorem" | "def" | "let" | "if" | "then" | "else" | "match" | "fun" => {
      format!("{cleaned}_")
    },
    _ if cleaned.chars().next().is_some_and(|c| c.is_ascii_digit()) => format!("v{cleaned}"),
    _ => cleaned,
  }
}

/// The Lean goal/theorem name for one clause: `<fn>_<clause>`.
#[must_use]
pub fn goal_name(function: &str, kind: &str, name: Option<&str>, index: usize) -> String {
  format!(
    "{}_{}",
    lean_ident(function),
    lean_ident(&clause_label(kind, name, index))
  )
}

fn hypotheses(function: &VFunction) -> Vec<(String, String)> {
  let mut out = Vec::new();
  for (index, clause) in function.requires.iter().enumerate() {
    let Some(expr) = &clause.expr else { continue };
    let label = clause
      .name
      .clone()
      .unwrap_or_else(|| format!("req_{index}"));
    out.push((lean_ident(&format!("h_{label}")), emit_lean_expr(expr)));
  }
  for (index, guard) in function
    .refinements
    .iter()
    .filter(|guard| !guard.is_return)
    .enumerate()
  {
    let Some(expr) = &guard.expr else { continue };
    out.push((lean_ident(&format!("h_ref_{index}")), emit_lean_expr(expr)));
  }
  out
}

#[allow(
  clippy::format_push_string,
  reason = "one formatted append per line reads clearer"
)]
fn theorem_for(
  function: &VFunction,
  goal: &str,
  target_expr: &VExpr,
) -> (String, Vec<String>, String) {
  let params: Vec<String> = function
    .params
    .iter()
    .map(|(name, ty)| format!("({} : {})", lean_ident(name), ty.lean_name()))
    .collect();
  let hyps = hypotheses(function);
  let hypothesis_strings: Vec<String> = hyps
    .iter()
    .map(|(name, expr)| format!("{name} : {expr}"))
    .collect();
  let target = function.body.as_ref().map_or_else(
    || emit_lean_expr(target_expr),
    |body| emit_lean_expr(&target_expr.substitute("result", body)),
  );
  let mut header = format!("theorem {goal}");
  if !params.is_empty() {
    header.push(' ');
    header.push_str(&params.join(" "));
  }
  for hypothesis in &hypothesis_strings {
    header.push_str(&format!(" ({hypothesis})"));
  }
  header.push_str(&format!(" : {target} := by sorry"));
  (header, hypothesis_strings, target)
}

/// Builds the open goal for one ensures/return clause of `function`.
#[must_use]
pub fn open_goal_for(
  function: &VFunction,
  kind: &str,
  name: Option<&str>,
  index: usize,
  clause_expr: &VExpr,
) -> OpenGoal {
  let goal = goal_name(&function.function, kind, name, index);
  let (skeleton, hypothesis_strings, target) = theorem_for(function, &goal, clause_expr);
  OpenGoal {
    file: function.file.clone(),
    function: function.function.clone(),
    goal_name: goal,
    hypotheses: hypothesis_strings,
    target,
    lean_skeleton: skeleton,
  }
}

/// Generates a Lean 4 module for `functions`: one `def` per pure
/// function and one `theorem … := by sorry` per ensures obligation.
#[must_use]
#[allow(
  clippy::format_push_string,
  reason = "one formatted append per line reads clearer"
)]
pub fn emit_lean_module(receipt: &VerificationReceipt, functions: &[VFunction]) -> String {
  let _ = receipt;
  let mut out = String::from("-- Generated by `togi verify --emit-lean` (ADR-0029).\n\n");
  for function in functions {
    let Some(body) = &function.body else { continue };
    let params: Vec<String> = function
      .params
      .iter()
      .map(|(name, ty)| format!("({} : {})", lean_ident(name), ty.lean_name()))
      .collect();
    let ret = function.return_type.lean_name();
    let name = lean_ident(&function.function);
    if params.is_empty() {
      out.push_str(&format!(
        "def {name} : {ret} := {}\n\n",
        emit_lean_expr(body)
      ));
    } else {
      out.push_str(&format!(
        "def {name} {} : {ret} := {}\n\n",
        params.join(" "),
        emit_lean_expr(body)
      ));
    }
    for (index, clause) in function.ensures.iter().enumerate() {
      let Some(expr) = &clause.expr else { continue };
      let goal = goal_name(&function.function, "ensures", clause.name.as_deref(), index);
      let (skeleton, _, _) = theorem_for(function, &goal, expr);
      out.push_str(&skeleton);
      out.push_str("\n\n");
    }
    for guard in &function.refinements {
      if !guard.is_return {
        continue;
      }
      let Some(expr) = &guard.expr else { continue };
      let goal = goal_name(&function.function, "ensures", Some("return"), 0);
      let (skeleton, _, _) = theorem_for(function, &goal, expr);
      out.push_str(&skeleton);
      out.push_str("\n\n");
    }
  }
  out
}

/// Generates the Lean 4 module for one source file.
#[must_use]
pub fn emit_lean_for_file(
  receipt: &VerificationReceipt,
  functions: &[VFunction],
  file: &str,
) -> String {
  let selected: Vec<VFunction> = functions
    .iter()
    .filter(|function| function.file == file)
    .cloned()
    .collect();
  emit_lean_module(receipt, &selected)
}

/// Renders the axioms manifest (`axioms.json`) as JSON.
#[must_use]
#[allow(
  clippy::format_push_string,
  reason = "one formatted append per line reads clearer"
)]
pub fn axioms_json(axioms: &[AxiomEntry]) -> String {
  let mut entries = String::from("[");
  for (index, axiom) in axioms.iter().enumerate() {
    if index > 0 {
      entries.push(',');
    }
    entries.push_str(&format!(
      "{{\"file\":{},\"function\":{},\"callee\":{},\"reason\":{}}}",
      crate::json_string(&axiom.file),
      crate::json_string(&axiom.function),
      crate::json_string(&axiom.callee),
      crate::json_string(&axiom.reason),
    ));
  }
  entries.push(']');
  entries
}

#[cfg(test)]
mod tests {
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
}
