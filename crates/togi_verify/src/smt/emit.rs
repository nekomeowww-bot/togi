use crate::ir::{VBinaryOp, VExpr, VFunction, VUnaryOp};

/// Renders an IR expression as SMT-LIB 2.
#[must_use]
pub fn emit_smt_expr(expr: &VExpr) -> String {
  match expr {
    VExpr::Var(name) => sanitize_smt_name(name),
    VExpr::IntLit(value) =>
      if *value < 0 {
        format!("(- {})", value.unsigned_abs())
      } else {
        value.to_string()
      },
    VExpr::BoolLit(value) => value.to_string(),
    VExpr::Unary(VUnaryOp::Neg, operand) => format!("(- {})", emit_smt_expr(operand)),
    VExpr::Unary(VUnaryOp::Not, operand) => format!("(not {})", emit_smt_expr(operand)),
    VExpr::Binary(op, left, right) => {
      let symbol = match op {
        VBinaryOp::Add => "+",
        VBinaryOp::Sub => "-",
        VBinaryOp::Mul => "*",
        VBinaryOp::Div => "div",
        VBinaryOp::Mod => "mod",
        VBinaryOp::Eq => "=",
        VBinaryOp::Ne => "distinct",
        VBinaryOp::Lt => "<",
        VBinaryOp::Le => "<=",
        VBinaryOp::Gt => ">",
        VBinaryOp::Ge => ">=",
        VBinaryOp::And => "and",
        VBinaryOp::Or => "or",
      };
      format!(
        "({symbol} {} {})",
        emit_smt_expr(left),
        emit_smt_expr(right)
      )
    },
    VExpr::If {
      cond,
      then_branch,
      else_branch,
    } => format!(
      "(ite {} {} {})",
      emit_smt_expr(cond),
      emit_smt_expr(then_branch),
      emit_smt_expr(else_branch)
    ),
    VExpr::Let { name, value, body } => {
      format!(
        "(let (({} {})) {})",
        sanitize_smt_name(name),
        emit_smt_expr(value),
        emit_smt_expr(body)
      )
    },
    VExpr::Call { name, args } => {
      let mut out = format!("({}", sanitize_smt_name(name));
      for arg in args {
        out.push(' ');
        out.push_str(&emit_smt_expr(arg));
      }
      out.push(')');
      out
    },
  }
}

/// Makes a name safe to use as an SMT-LIB 2 symbol.
#[must_use]
pub fn sanitize_smt_name(name: &str) -> String {
  let cleaned: String = name
    .chars()
    .map(|c| {
      if c.is_alphanumeric() || c == '_' || c == '-' {
        c
      } else {
        '_'
      }
    })
    .collect();
  let cleaned = cleaned.trim_matches('_').to_owned();
  if cleaned.is_empty() {
    "x".to_owned()
  } else if cleaned.chars().next().is_some_and(|c| c.is_ascii_digit()) {
    format!("v{cleaned}")
  } else {
    cleaned
  }
}

#[allow(
  clippy::format_push_string,
  reason = "one formatted append per line reads clearer"
)]
fn header(function: &VFunction, out: &mut String) {
  out.push_str("(set-logic ALL)\n");
  for (name, ty) in &function.params {
    if name == "result" {
      continue;
    }
    out.push_str(&format!(
      "(declare-const {} {})\n",
      sanitize_smt_name(name),
      ty.smt_name()
    ));
  }
}

#[allow(
  clippy::format_push_string,
  reason = "one formatted append per line reads clearer"
)]
fn declare_calls(function: &VFunction, clause: &VExpr, out: &mut String) {
  let mut calls = std::collections::BTreeSet::new();
  if let Some(body) = &function.body {
    calls.extend(body.calls());
  }
  calls.extend(clause.calls());
  for clause in &function.requires {
    if let Some(expr) = &clause.expr {
      calls.extend(expr.calls());
    }
  }
  for name in calls {
    let arity = function
      .body
      .as_ref()
      .and_then(|body| find_call_arity(body, &name))
      .or_else(|| find_call_arity(clause, &name))
      .unwrap_or(0);
    let params = vec!["Int"; arity].join(" ");
    out.push_str(&format!(
      "(declare-fun {} ({}) Int)\n",
      sanitize_smt_name(&name),
      params
    ));
  }
}

fn find_call_arity(expr: &VExpr, target: &str) -> Option<usize> {
  match expr {
    VExpr::Call { name, args } if name == target => Some(args.len()),
    VExpr::Call { args, .. } => args.iter().find_map(|arg| find_call_arity(arg, target)),
    VExpr::Unary(_, operand) => find_call_arity(operand, target),
    VExpr::Binary(_, left, right) =>
      find_call_arity(left, target).or_else(|| find_call_arity(right, target)),
    VExpr::If {
      cond,
      then_branch,
      else_branch,
    } => find_call_arity(cond, target)
      .or_else(|| find_call_arity(then_branch, target))
      .or_else(|| find_call_arity(else_branch, target)),
    VExpr::Let { value, body, .. } =>
      find_call_arity(value, target).or_else(|| find_call_arity(body, target)),
    VExpr::Var(_) | VExpr::IntLit(_) | VExpr::BoolLit(_) => None,
  }
}

#[allow(
  clippy::format_push_string,
  reason = "one formatted append per line reads clearer"
)]
fn assert_hypotheses(function: &VFunction, out: &mut String) {
  for clause in &function.requires {
    if let Some(expr) = &clause.expr {
      out.push_str(&format!("(assert {})\n", emit_smt_expr(expr)));
    }
  }
  for guard in &function.refinements {
    if guard.is_return {
      continue;
    }
    if let Some(expr) = &guard.expr {
      out.push_str(&format!("(assert {})\n", emit_smt_expr(expr)));
    }
  }
}

/// Emits the proof obligation for one clause.
///
/// Parameters and `result` are declared, `result` is tied to the
/// body, hypotheses are asserted, and the negation of the clause is
/// asserted, followed by `(check-sat)`. Returns `None` when the body
/// or clause did not lower.
#[must_use]
#[allow(
  clippy::format_push_string,
  reason = "one formatted append per line reads clearer"
)]
pub fn emit_proof_obligation(function: &VFunction, clause_expr: &VExpr) -> Option<String> {
  let body = function.body.as_ref()?;
  let mut out = String::new();
  header(function, &mut out);
  declare_calls(function, clause_expr, &mut out);
  out.push_str(&format!(
    "(declare-const result {})\n",
    function.return_type.smt_name()
  ));
  out.push_str(&format!("(assert (= result {}))\n", emit_smt_expr(body)));
  assert_hypotheses(function, &mut out);
  out.push_str(&format!("(assert (not {}))\n", emit_smt_expr(clause_expr)));
  out.push_str("(check-sat)\n(get-model)\n");
  Some(out)
}

/// Emits the satisfiability check for a function's `requires`.
///
/// Covers `requires` clauses and parameter refinements: `unsat`
/// there means the requirements can never hold — specification slop
/// (ADR-0029). Returns `None` when there is nothing to check or
/// something did not lower.
#[must_use]
#[allow(
  clippy::format_push_string,
  reason = "one formatted append per line reads clearer"
)]
pub fn emit_requires_satisfiability(function: &VFunction) -> Option<String> {
  let mut hypotheses: Vec<&VExpr> = Vec::new();
  for clause in &function.requires {
    hypotheses.push(clause.expr.as_ref()?);
  }
  for guard in &function.refinements {
    if !guard.is_return {
      hypotheses.push(guard.expr.as_ref()?);
    }
  }
  if hypotheses.is_empty() {
    return None;
  }
  let mut out = String::new();
  header(function, &mut out);
  if hypotheses.len() == 1 {
    out.push_str(&format!("(assert {})\n", emit_smt_expr(hypotheses[0])));
  } else {
    let conjunction: Vec<String> = hypotheses.iter().map(|e| emit_smt_expr(e)).collect();
    out.push_str(&format!("(assert (and {}))\n", conjunction.join(" ")));
  }
  out.push_str("(check-sat)\n(get-model)\n");
  Some(out)
}
