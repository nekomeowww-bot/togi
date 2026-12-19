//! SMT-LIB 2 emitter and Z3 process driver (ADR-0029).
//!
//! For each `#[ensures]` clause (and each return refinement) of a
//! lowered pure function, the emitter produces a proof obligation:
//! parameters and `result` are declared, `result` is tied to the
//! lowered body, every `#[requires]` and parameter refinement is
//! asserted, and the negation of the clause is asserted. `unsat`
//! proves the clause; `sat` yields a counterexample model. When no
//! solver is available the obligation stays `runtime-guarded`.

use std::{
  io::Write as _,
  path::PathBuf,
  process::{Command, Stdio},
  time::{Duration, Instant},
};

use crate::ir::{VBinaryOp, VClause, VExpr, VFunction, VUnaryOp};

/// The outcome of one solver invocation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SolverResult {
  /// The solver said `unsat` (the obligation is proven).
  Unsat,
  /// The solver said `sat`; the payload is the model text.
  Sat(String),
  /// The solver said `unknown` (or produced unparseable output).
  Unknown(String),
  /// The solver binary could not be started.
  Unavailable(String),
}

impl SolverResult {
  /// The stable status word recorded on the receipt (`unsat`, `sat`,
  /// `unknown`, `unavailable`).
  #[must_use]
  pub const fn status_word(&self) -> &'static str {
    match self {
      Self::Unsat => "unsat",
      Self::Sat(_) => "sat",
      Self::Unknown(_) => "unknown",
      Self::Unavailable(_) => "unavailable",
    }
  }
}

/// A solver backend: anything that can check one SMT-LIB 2 script.
pub trait Solver {
  /// Checks `smt` and returns the solver's verdict.
  fn check(&self, smt: &str) -> SolverResult;
}

/// The `z3` process driver: resolves the binary from `TOGI_Z3_BIN` or
/// `z3` on `PATH`, feeds the script on stdin (`z3 -in -smt2`), and
/// kills the process after a timeout.
#[derive(Debug, Clone)]
pub struct Z3Solver {
  /// The solver binary (overrides `TOGI_Z3_BIN` / `PATH` lookup).
  pub bin: Option<PathBuf>,
  /// How long one invocation may run before it is killed.
  pub timeout: Duration,
}

impl Default for Z3Solver {
  fn default() -> Self {
    Self {
      bin: None,
      timeout: Duration::from_secs(5),
    }
  }
}

impl Z3Solver {
  /// A solver with the default 5s timeout.
  #[must_use]
  pub const fn new() -> Self {
    Self {
      bin: None,
      timeout: Duration::from_secs(5),
    }
  }

  /// A solver allowing `timeout` per invocation.
  #[must_use]
  pub const fn with_timeout(timeout: Duration) -> Self {
    Self { bin: None, timeout }
  }

  /// The binary this solver will run: the explicit override, else
  /// `TOGI_Z3_BIN`, else `z3`.
  #[must_use]
  pub fn binary(&self) -> PathBuf {
    if let Some(bin) = &self.bin {
      return bin.clone();
    }
    match std::env::var_os("TOGI_Z3_BIN") {
      Some(value) if !value.is_empty() => PathBuf::from(value),
      _ => PathBuf::from("z3"),
    }
  }
}

impl Solver for Z3Solver {
  fn check(&self, smt: &str) -> SolverResult {
    let bin = self.binary();
    let mut child = match Command::new(&bin)
      .args(["-in", "-smt2"])
      .stdin(Stdio::piped())
      .stdout(Stdio::piped())
      .stderr(Stdio::null())
      .spawn()
    {
      Ok(child) => child,
      Err(error) =>
        return SolverResult::Unavailable(format!("cannot run {}: {error}", bin.display())),
    };
    if let Some(stdin) = child.stdin.as_mut()
      && let Err(error) = stdin.write_all(smt.as_bytes())
    {
      let _ = child.kill();
      let _ = child.wait();
      return SolverResult::Unavailable(format!("cannot write to {}: {error}", bin.display()));
    }
    drop(child.stdin.take());
    let deadline = Instant::now() + self.timeout;
    let output = loop {
      match child.try_wait() {
        Ok(Some(_)) => {
          break child.wait_with_output();
        },
        Ok(None) => {
          if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return SolverResult::Unknown("solver timed out".to_owned());
          }
          std::thread::sleep(Duration::from_millis(10));
        },
        Err(error) => {
          return SolverResult::Unavailable(format!("cannot wait on {}: {error}", bin.display()));
        },
      }
    };
    match output {
      Ok(output) => parse_solver_output(&String::from_utf8_lossy(&output.stdout)),
      Err(error) => SolverResult::Unavailable(format!("cannot read {}: {error}", bin.display())),
    }
  }
}

/// Parses `z3` stdout (`unsat` / `sat` + model / `unknown`).
#[must_use]
pub fn parse_solver_output(text: &str) -> SolverResult {
  let trimmed = text.trim();
  if trimmed == "unsat" || trimmed.starts_with("unsat\n") || trimmed.starts_with("unsat\r") {
    SolverResult::Unsat
  } else if trimmed == "sat" || trimmed.starts_with("sat\n") || trimmed.starts_with("sat\r") {
    let model = trimmed
      .strip_prefix("sat")
      .unwrap_or(trimmed)
      .trim()
      .to_owned();
    SolverResult::Sat(model)
  } else {
    SolverResult::Unknown(trimmed.to_owned())
  }
}

/// A test/mock solver wrapping a closure over the SMT script.
pub struct FnSolver<F>
where
  F: Fn(&str) -> SolverResult,
{
  /// The closure to run for each script.
  pub check_fn: F,
}

impl<F> Solver for FnSolver<F>
where
  F: Fn(&str) -> SolverResult,
{
  fn check(&self, smt: &str) -> SolverResult {
    (self.check_fn)(smt)
  }
}

/// A mock solver that always returns the same verdict.
#[derive(Debug, Clone)]
pub struct FixedSolver(pub SolverResult);

impl Solver for FixedSolver {
  fn check(&self, _smt: &str) -> SolverResult {
    self.0.clone()
  }
}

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
    // Arity comes from the first call site; arguments/return are `Int`
    // (an uninterpreted approximation of the pure callee).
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

/// One emitted SMT-LIB 2 file: its clause identity plus its contents.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SmtObligation {
  /// `"requires"` or `"ensures"`.
  pub kind: String,
  /// The clause label, when written.
  pub name: Option<String>,
  /// Index among clauses of the same kind (for unnamed clauses).
  pub index: usize,
  /// The clause expression that was negated.
  pub clause_expr: VExpr,
  /// The full `.smt2` script.
  pub content: String,
}

/// Every ensures / return-refinement obligation of `function` that
/// lowered, as SMT-LIB 2 scripts.
#[must_use]
pub fn emit_obligations(function: &VFunction) -> Vec<SmtObligation> {
  let mut out = Vec::new();
  for (index, clause) in function.ensures.iter().enumerate() {
    let Some(expr) = &clause.expr else { continue };
    let Some(content) = emit_proof_obligation(function, expr) else {
      continue;
    };
    out.push(SmtObligation {
      kind: clause.kind.clone(),
      name: clause.name.clone(),
      index,
      clause_expr: expr.clone(),
      content,
    });
  }
  let mut return_index = function.ensures.len();
  for guard in &function.refinements {
    if !guard.is_return {
      continue;
    }
    let Some(expr) = &guard.expr else { continue };
    let Some(content) = emit_proof_obligation(function, expr) else {
      continue;
    };
    out.push(SmtObligation {
      kind: "ensures".to_owned(),
      name: Some("return".to_owned()),
      index: return_index,
      clause_expr: expr.clone(),
      content,
    });
    return_index += 1;
  }
  out
}

/// The clause label used in file names and goal names: the written
/// name when present, else `<kind>_<index>`.
#[must_use]
pub fn clause_label(kind: &str, name: Option<&str>, index: usize) -> String {
  name.map_or_else(|| format!("{kind}_{index}"), ToOwned::to_owned)
}

/// Sanitizes a path component for an emitted file name.
#[must_use]
pub fn sanitize_file_component(text: &str) -> String {
  let cleaned: String = text
    .chars()
    .map(|c| {
      if c.is_alphanumeric() || c == '.' || c == '_' || c == '-' {
        c
      } else {
        '_'
      }
    })
    .collect();
  let cleaned = cleaned.trim_matches(['_', '.', '/']).to_owned();
  if cleaned.is_empty() {
    "_".to_owned()
  } else {
    cleaned
  }
}

/// The file name for one obligation: `<file>.<fn>.<clause>.smt2`.
#[must_use]
pub fn obligation_filename(
  file: &str,
  function: &str,
  kind: &str,
  name: Option<&str>,
  index: usize,
) -> String {
  format!(
    "{}.{}.{}.smt2",
    sanitize_file_component(&file.replace('/', ".")),
    sanitize_file_component(&function.replace("::", ".")),
    sanitize_file_component(&clause_label(kind, name, index)),
  )
}

/// Pairs a clause helper used by tests/callers: the clause expression
/// of an ensures clause by index, if it lowered.
#[must_use]
pub fn ensures_expr(function: &VFunction, index: usize) -> Option<&VExpr> {
  function
    .ensures
    .get(index)
    .and_then(|clause| clause.expr.as_ref())
}

#[allow(dead_code)]
fn _clause_kind(clause: &VClause) -> &str {
  &clause.kind
}

#[cfg(test)]
mod tests {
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
}
