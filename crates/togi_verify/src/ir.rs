//! Core Verification IR (ADR-0029): a small, pure expression language.
//!
//! `#[requires]` / `#[ensures]` clauses, refinement guards
//! (`T where predicate`), and pure function bodies lower into it. The
//! SMT checker and the Lean exporter both start from this IR, so
//! neither has to know about HIR details. Constructs outside the pure
//! fragment lower to an `unsupported_reason` instead of an
//! expression, so the obligation falls back to `runtime-guarded`
//! without an ICE.

use std::collections::BTreeSet;

use togi_hir::{BinaryOp, Body, ExprId, Pattern, TypeId, UnaryOp};

/// A type in the Core Verification IR.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum VType {
  /// Integers (`Int`).
  Int,
  /// Booleans (`Bool`).
  Bool,
  /// Real numbers (`Number` / `Float` / `Real`).
  Real,
  /// Any other type, kept by name (`String`, a record, …).
  Opaque(String),
}

impl VType {
  /// The SMT-LIB 2 sort for this type. Opaque types fall back to `Int`
  /// (the best available approximation in the pure fragment).
  #[must_use]
  pub const fn smt_name(&self) -> &'static str {
    match self {
      Self::Int | Self::Opaque(_) => "Int",
      Self::Bool => "Bool",
      Self::Real => "Real",
    }
  }

  /// The Lean 4 type for this type.
  #[must_use]
  pub fn lean_name(&self) -> String {
    match self {
      Self::Int => "Int".to_owned(),
      Self::Bool => "Bool".to_owned(),
      Self::Real => "Float".to_owned(),
      Self::Opaque(name) => {
        if name.is_empty() || !name.chars().all(|c| c.is_alphanumeric() || c == '_') {
          "Int".to_owned()
        } else {
          name.clone()
        }
      },
    }
  }
}

/// A unary operator in the Core Verification IR.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum VUnaryOp {
  /// `-x`
  Neg,
  /// `!x`
  Not,
}

/// A binary operator in the Core Verification IR.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum VBinaryOp {
  /// `a + b`
  Add,
  /// `a - b`
  Sub,
  /// `a * b`
  Mul,
  /// `a / b`
  Div,
  /// `a % b`
  Mod,
  /// `a == b`
  Eq,
  /// `a != b`
  Ne,
  /// `a < b`
  Lt,
  /// `a <= b`
  Le,
  /// `a > b`
  Gt,
  /// `a >= b`
  Ge,
  /// `a && b`
  And,
  /// `a || b`
  Or,
}

/// An expression in the Core Verification IR.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum VExpr {
  /// A variable (`x`, `result`, …).
  Var(String),
  /// An integer literal.
  IntLit(i64),
  /// A boolean literal.
  BoolLit(bool),
  /// `op operand`
  Unary(VUnaryOp, Box<Self>),
  /// `left op right`
  Binary(VBinaryOp, Box<Self>, Box<Self>),
  /// `if cond { then } else { else }`
  If {
    /// The condition.
    cond: Box<Self>,
    /// The then branch.
    then_branch: Box<Self>,
    /// The else branch.
    else_branch: Box<Self>,
  },
  /// `let name = value; body`
  Let {
    /// The bound name.
    name: String,
    /// The bound value.
    value: Box<Self>,
    /// The body, evaluated with `name` bound.
    body: Box<Self>,
  },
  /// A call to another pure function by name.
  Call {
    /// The callee name.
    name: String,
    /// The arguments, in order.
    args: Vec<Self>,
  },
}

impl VExpr {
  /// Whether `target` occurs as a variable anywhere in this expression.
  #[must_use]
  pub fn references(&self, target: &str) -> bool {
    match self {
      Self::Var(name) => name == target,
      Self::IntLit(_) | Self::BoolLit(_) => false,
      Self::Unary(_, operand) => operand.references(target),
      Self::Binary(_, left, right) => left.references(target) || right.references(target),
      Self::If {
        cond,
        then_branch,
        else_branch,
      } =>
        cond.references(target) || then_branch.references(target) || else_branch.references(target),
      Self::Let { value, body, .. } => value.references(target) || body.references(target),
      Self::Call { args, .. } => args.iter().any(|arg| arg.references(target)),
    }
  }

  /// The names of every function called anywhere in this expression.
  #[must_use]
  pub fn calls(&self) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    self.collect_calls(&mut out);
    out
  }

  fn collect_calls(&self, out: &mut BTreeSet<String>) {
    match self {
      Self::Var(_) | Self::IntLit(_) | Self::BoolLit(_) => {},
      Self::Unary(_, operand) => operand.collect_calls(out),
      Self::Binary(_, left, right) => {
        left.collect_calls(out);
        right.collect_calls(out);
      },
      Self::If {
        cond,
        then_branch,
        else_branch,
      } => {
        cond.collect_calls(out);
        then_branch.collect_calls(out);
        else_branch.collect_calls(out);
      },
      Self::Let { value, body, .. } => {
        value.collect_calls(out);
        body.collect_calls(out);
      },
      Self::Call { name, args } => {
        out.insert(name.clone());
        for arg in args {
          arg.collect_calls(out);
        }
      },
    }
  }

  /// A copy of this expression with every variable named `from`
  /// replaced by `to` (used to inline `result` / `self` bindings).
  #[must_use]
  pub fn substitute(&self, from: &str, to: &Self) -> Self {
    match self {
      Self::Var(name) if name == from => to.clone(),
      Self::Var(_) | Self::IntLit(_) | Self::BoolLit(_) => self.clone(),
      Self::Unary(op, operand) => Self::Unary(*op, Box::new(operand.substitute(from, to))),
      Self::Binary(op, left, right) => Self::Binary(
        *op,
        Box::new(left.substitute(from, to)),
        Box::new(right.substitute(from, to)),
      ),
      Self::If {
        cond,
        then_branch,
        else_branch,
      } => Self::If {
        cond: Box::new(cond.substitute(from, to)),
        then_branch: Box::new(then_branch.substitute(from, to)),
        else_branch: Box::new(else_branch.substitute(from, to)),
      },
      Self::Let { name, value, body } => Self::Let {
        name: name.clone(),
        value: Box::new(value.substitute(from, to)),
        body: if name == from {
          Box::new(body.as_ref().clone())
        } else {
          Box::new(body.substitute(from, to))
        },
      },
      Self::Call { name, args } => Self::Call {
        name: name.clone(),
        args: args.iter().map(|arg| arg.substitute(from, to)).collect(),
      },
    }
  }
}

/// One extern / effectful / otherwise unverified dependency a lowered
/// function relies on. Every such call is an axiom in the Lean export
/// (ADR-0029) and is listed in the axioms manifest.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct AxiomEntry {
  /// Package-relative path of the file declaring the function.
  pub file: String,
  /// The owning function's name.
  pub function: String,
  /// The callee that is assumed rather than verified.
  pub callee: String,
  /// Why the callee is an axiom (extern, effectful, unknown, …).
  pub reason: String,
}

/// One contract clause lowered into the IR.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct VClause {
  /// `"requires"` or `"ensures"`.
  pub kind: String,
  /// The clause label, when written (`#[requires(valid: …)]`).
  pub name: Option<String>,
  /// The lowered clause expression, or `None` when unsupported.
  pub expr: Option<VExpr>,
  /// Why the clause could not be lowered, when `expr` is `None`.
  pub unsupported_reason: Option<String>,
}

/// One refinement guard (`T where predicate`, ADR-0029) lowered into
/// the IR, with `self` already bound to the guarded value's name.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct VRefinement {
  /// The guarded parameter's name, or `"result"` for the return type.
  pub target: String,
  /// Whether this guards the return value (vs. a parameter).
  pub is_return: bool,
  /// The lowered predicate, or `None` when unsupported.
  pub expr: Option<VExpr>,
  /// Why the predicate could not be lowered, when `expr` is `None`.
  pub unsupported_reason: Option<String>,
}

/// A pure function lowered into the Core Verification IR.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct VFunction {
  /// Package-relative path of the file declaring the function.
  pub file: String,
  /// The function's name (`Type::name` for a method).
  pub function: String,
  /// Parameters, in order: name and IR type.
  pub params: Vec<(String, VType)>,
  /// The return type.
  pub return_type: VType,
  /// The lowered body expression, or `None` when the body is outside
  /// the pure fragment (see `unsupported_reason`).
  pub body: Option<VExpr>,
  /// Why the body could not be lowered.
  pub unsupported_reason: Option<String>,
  /// `#[requires(...)]` clauses, in source order.
  pub requires: Vec<VClause>,
  /// `#[ensures(...)]` clauses, in source order.
  pub ensures: Vec<VClause>,
  /// Refinement guards from the signature, in source order.
  pub refinements: Vec<VRefinement>,
}

impl VFunction {
  /// Whether the function is effect-free and fully lowered (body and
  /// every clause), so it can be exported to Lean / SMT.
  #[must_use]
  pub fn is_pure(&self) -> bool {
    self.body.is_some()
      && self.requires.iter().all(|clause| clause.expr.is_some())
      && self.ensures.iter().all(|clause| clause.expr.is_some())
      && self.refinements.iter().all(|guard| guard.expr.is_some())
  }
}

/// Lowers a HIR type into the IR.
#[must_use]
pub fn lower_type(body: &Body, ty: Option<TypeId>) -> VType {
  let Some(ty) = ty else {
    return VType::Opaque("Unknown".to_owned());
  };
  match body.ty(ty) {
    togi_hir::Type::Reference { names, .. } => {
      let last = names.last().map_or("", String::as_str);
      match last {
        "Int" => VType::Int,
        "Bool" | "Boolean" => VType::Bool,
        "Number" | "Float" | "Real" | "Double" => VType::Real,
        _ => VType::Opaque(names.join("::")),
      }
    },
    togi_hir::Type::Refined(inner) => lower_type(body, Some(*inner)),
    togi_hir::Type::Union(types) => types.first().map_or_else(
      || VType::Opaque("Unknown".to_owned()),
      |first| lower_type(body, Some(*first)),
    ),
    togi_hir::Type::Literal(text) =>
      if text == "true" || text == "false" {
        VType::Bool
      } else if parse_int_literal(text).is_some() {
        VType::Int
      } else {
        VType::Opaque(text.clone())
      },
    togi_hir::Type::Unsupported { message } => VType::Opaque(message.clone()),
    togi_hir::Type::Tuple(_) | togi_hir::Type::Record(_) | togi_hir::Type::Function { .. } =>
      VType::Opaque("Unknown".to_owned()),
  }
}

/// Parses a rewritten integer literal (`1_000`, `0xFF`, `-3`) to `i64`.
fn parse_int_literal(text: &str) -> Option<i64> {
  let cleaned: String = text.chars().filter(|c| *c != '_').collect();
  let (negative, digits) = cleaned.strip_prefix('-').map_or_else(
    || (false, cleaned.strip_prefix('+').unwrap_or(&cleaned)),
    |rest| (true, rest),
  );
  let mut radix = None;
  for (prefix, base) in [
    ("0x", 16),
    ("0X", 16),
    ("0o", 8),
    ("0O", 8),
    ("0b", 2),
    ("0B", 2),
  ] {
    if let Some(rest) = digits.strip_prefix(prefix) {
      radix = Some((base, rest));
      break;
    }
  }
  let value = if let Some((radix, rest)) = radix {
    i64::from_str_radix(rest, radix).ok()?
  } else {
    digits.parse::<i64>().ok()?
  };
  Some(if negative {
    value.checked_neg()?
  } else {
    value
  })
}

fn binary_op(op: BinaryOp) -> Result<VBinaryOp, String> {
  match op {
    BinaryOp::Add => Ok(VBinaryOp::Add),
    BinaryOp::Subtract => Ok(VBinaryOp::Sub),
    BinaryOp::Multiply => Ok(VBinaryOp::Mul),
    BinaryOp::Divide => Ok(VBinaryOp::Div),
    BinaryOp::Remainder => Ok(VBinaryOp::Mod),
    BinaryOp::Equal => Ok(VBinaryOp::Eq),
    BinaryOp::NotEqual => Ok(VBinaryOp::Ne),
    BinaryOp::LessThan => Ok(VBinaryOp::Lt),
    BinaryOp::GreaterThan => Ok(VBinaryOp::Gt),
    BinaryOp::LessOrEqual => Ok(VBinaryOp::Le),
    BinaryOp::GreaterOrEqual => Ok(VBinaryOp::Ge),
    BinaryOp::And => Ok(VBinaryOp::And),
    BinaryOp::Or => Ok(VBinaryOp::Or),
    BinaryOp::Power => Err("power operator is outside the SMT fragment".to_owned()),
  }
}

/// The dotted name of a callee expression (`foo`, `Shape::Circle`,
/// `ns.method`), when it is a plain name chain.
fn callee_name(body: &Body, id: ExprId) -> Option<String> {
  match body.expr(id) {
    togi_hir::Expr::Name(name) => Some(name.clone()),
    togi_hir::Expr::Path(segments) => Some(segments.join("::")),
    togi_hir::Expr::Member { object, name } =>
      callee_name(body, *object).map(|base| format!("{base}.{name}")),
    _ => None,
  }
}

/// Lowering context: the pure callees a call may stay a `Call`, and
/// the axioms collected along the way.
struct Lowerer<'a> {
  file: &'a str,
  function: &'a str,
  pure_callees: &'a BTreeSet<String>,
  axioms: &'a mut Vec<AxiomEntry>,
  substitutions: Vec<(String, String)>,
}

impl Lowerer<'_> {
  fn axiom(&mut self, callee: &str, reason: &str) {
    let entry = AxiomEntry {
      file: self.file.to_owned(),
      function: self.function.to_owned(),
      callee: callee.to_owned(),
      reason: reason.to_owned(),
    };
    if !self.axioms.contains(&entry) {
      self.axioms.push(entry);
    }
  }

  fn expr(&mut self, body: &Body, id: ExprId) -> Result<VExpr, String> {
    match body.expr(id) {
      togi_hir::Expr::Name(name) => {
        let substituted = self
          .substitutions
          .iter()
          .find(|(from, _)| from == name)
          .map(|(_, to)| to.clone());
        Ok(VExpr::Var(substituted.unwrap_or_else(|| name.clone())))
      },
      togi_hir::Expr::BooleanLiteral(value) => Ok(VExpr::BoolLit(*value)),
      togi_hir::Expr::NumberLiteral(text) => {
        if text.ends_with('n') || text.ends_with('N') {
          return Err(format!(
            "bigint literal `{text}` is outside the SMT fragment"
          ));
        }
        parse_int_literal(text)
          .map(VExpr::IntLit)
          .ok_or_else(|| format!("number literal `{text}` is outside the SMT fragment"))
      },
      togi_hir::Expr::Unary { op, arg } => {
        let operand = self.expr(body, *arg)?;
        match op {
          UnaryOp::Negate => Ok(VExpr::Unary(VUnaryOp::Neg, Box::new(operand))),
          UnaryOp::Not => Ok(VExpr::Unary(VUnaryOp::Not, Box::new(operand))),
          UnaryOp::Plus => Ok(operand),
        }
      },
      togi_hir::Expr::Binary { op, left, right } => {
        let op = binary_op(*op)?;
        let left = self.expr(body, *left)?;
        let right = self.expr(body, *right)?;
        Ok(VExpr::Binary(op, Box::new(left), Box::new(right)))
      },
      togi_hir::Expr::If {
        condition,
        then_branch,
        else_branch,
      } => {
        let togi_hir::IfCondition::Expr(condition_id) = condition else {
          return Err("`if let` is outside the SMT fragment".to_owned());
        };
        let cond = self.expr(body, *condition_id)?;
        let then_branch = self.expr(body, *then_branch)?;
        let Some(else_id) = else_branch else {
          return Err("`if` without `else` is outside the SMT fragment".to_owned());
        };
        let else_branch = self.expr(body, *else_id)?;
        Ok(VExpr::If {
          cond: Box::new(cond),
          then_branch: Box::new(then_branch),
          else_branch: Box::new(else_branch),
        })
      },
      togi_hir::Expr::Block { statements, tail } => self.block(body, statements, *tail),
      togi_hir::Expr::Call { callee, args, .. } => {
        let Some(name) = callee_name(body, *callee) else {
          return Err("call through a computed callee is outside the SMT fragment".to_owned());
        };
        let mut lowered_args = Vec::new();
        for arg in args {
          match arg {
            togi_hir::CallArg::Positional(arg_id) => lowered_args.push(self.expr(body, *arg_id)?),
            togi_hir::CallArg::Spread(_) | togi_hir::CallArg::Named { .. } => {
              return Err("spread/named call arguments are outside the SMT fragment".to_owned());
            },
          }
        }
        if self.pure_callees.contains(&name) {
          Ok(VExpr::Call {
            name,
            args: lowered_args,
          })
        } else {
          self.axiom(&name, "call to unverified/extern function");
          Err(format!("call to unverified function `{name}`"))
        }
      },
      other => Err(format!(
        "expression `{}` is outside the pure SMT fragment",
        expr_kind_name(other)
      )),
    }
  }

  fn block(
    &mut self,
    body: &Body,
    statements: &[togi_hir::Statement],
    tail: Option<ExprId>,
  ) -> Result<VExpr, String> {
    let mut current = match tail {
      Some(tail_id) => Some(self.expr(body, tail_id)?),
      None => None,
    };
    for statement in statements.iter().rev() {
      match statement {
        togi_hir::Statement::Let {
          pattern,
          init,
          else_block: None,
          ..
        } => {
          let value = self.expr(body, *init)?;
          let rest = current.ok_or_else(|| "block has no result expression".to_owned())?;
          match body.pattern(*pattern) {
            Pattern::Identifier { name, .. } | Pattern::Bind { name, .. } => {
              current = Some(VExpr::Let {
                name: name.clone(),
                value: Box::new(value),
                body: Box::new(rest),
              });
            },
            Pattern::Wildcard => {
              current = Some(rest);
            },
            _ => return Err("destructuring `let` is outside the SMT fragment".to_owned()),
          }
        },
        togi_hir::Statement::Return(Some(value_id)) => {
          current = Some(self.expr(body, *value_id)?);
        },
        togi_hir::Statement::Return(None) => {
          return Err("bare `return` is outside the SMT fragment".to_owned());
        },
        _ => return Err("statement is outside the pure SMT fragment".to_owned()),
      }
    }
    current.ok_or_else(|| "block has no result expression".to_owned())
  }
}

const fn expr_kind_name(expr: &togi_hir::Expr) -> &'static str {
  match expr {
    togi_hir::Expr::Name(_) => "name",
    togi_hir::Expr::Path(_) => "path",
    togi_hir::Expr::StringLiteral(_) => "string literal",
    togi_hir::Expr::NumberLiteral(_) => "number literal",
    togi_hir::Expr::BooleanLiteral(_) => "boolean literal",
    togi_hir::Expr::Binary { .. } => "binary",
    togi_hir::Expr::Unary { .. } => "unary",
    togi_hir::Expr::Array(_) => "array",
    togi_hir::Expr::Tuple(_) => "tuple",
    togi_hir::Expr::Record { .. } => "record",
    togi_hir::Expr::Template { .. } => "template",
    togi_hir::Expr::If { .. } => "if",
    togi_hir::Expr::Pipe { .. } => "pipe",
    togi_hir::Expr::Range { .. } => "range",
    togi_hir::Expr::Spread(_) => "spread",
    togi_hir::Expr::New { .. } => "new",
    togi_hir::Expr::Index { .. } => "index",
    togi_hir::Expr::Unsafe(_) => "unsafe",
    togi_hir::Expr::Match { .. } => "match",
    togi_hir::Expr::Propagate(_) => "`?`",
    togi_hir::Expr::Try(_) => "try",
    togi_hir::Expr::Await(_) => "await",
    togi_hir::Expr::Return(_) => "return",
    togi_hir::Expr::Break => "break",
    togi_hir::Expr::Continue => "continue",
    togi_hir::Expr::Member { .. } => "member access",
    togi_hir::Expr::Call { .. } => "call",
    togi_hir::Expr::Closure { .. } => "closure",
    togi_hir::Expr::Handle { .. } => "handle",
    togi_hir::Expr::Jsx { .. } => "JSX",
    togi_hir::Expr::Block { .. } => "block",
    togi_hir::Expr::Unsupported { .. } => "unsupported",
  }
}

/// Lowers one function body into a [`VFunction`].
///
/// Covers `#[requires]`, `#[ensures]`, refinements, and the
/// expression body, recording extern / effectful calls into
/// `axioms`. `pure_callees` are the names a call may target while
/// staying inside the pure fragment.
pub fn lower_function(
  file: &str,
  function: &str,
  body: &Body,
  pure_callees: &BTreeSet<String>,
  axioms: &mut Vec<AxiomEntry>,
) -> VFunction {
  let params: Vec<(String, VType)> = body
    .params
    .iter()
    .map(|param| (param.name.clone(), lower_type(body, param.ty)))
    .collect();
  let return_type = lower_type(body, body.return_type);
  let mut lowerer = Lowerer {
    file,
    function,
    pure_callees,
    axioms,
    substitutions: Vec::new(),
  };

  let has_effects = body
    .effects
    .as_ref()
    .is_some_and(|effects| !effects.is_empty());
  let (lowered_body, body_unsupported) = if has_effects {
    lowerer.axiom(function, "effectful function");
    (
      None,
      Some("effectful function is outside the pure SMT fragment".to_owned()),
    )
  } else {
    match lowerer.block(body, &body.statements, body.tail) {
      Ok(expr) => (Some(expr), None),
      Err(reason) => (None, Some(reason)),
    }
  };

  let lower_clause = |lowerer: &mut Lowerer, clause: &togi_hir::ContractClause, kind: &str| {
    lowerer.substitutions.clear();
    match lowerer.expr(body, clause.expr) {
      Ok(expr) => VClause {
        kind: kind.to_owned(),
        name: clause.name.clone(),
        expr: Some(expr),
        unsupported_reason: None,
      },
      Err(reason) => VClause {
        kind: kind.to_owned(),
        name: clause.name.clone(),
        expr: None,
        unsupported_reason: Some(reason),
      },
    }
  };
  let requires: Vec<VClause> = body
    .requires
    .iter()
    .map(|clause| lower_clause(&mut lowerer, clause, "requires"))
    .collect();
  let ensures: Vec<VClause> = body
    .ensures
    .iter()
    .map(|clause| lower_clause(&mut lowerer, clause, "ensures"))
    .collect();

  let refinements: Vec<VRefinement> = body
    .refinements
    .iter()
    .map(|guard| {
      let (target, is_return) = match guard.target {
        togi_hir::RefinementTarget::Param(index) => (
          params
            .get(index)
            .map_or_else(|| format!("param{index}"), |(name, _)| name.clone()),
          false,
        ),
        togi_hir::RefinementTarget::Return => ("result".to_owned(), true),
      };
      lowerer.substitutions = vec![("self".to_owned(), target.clone())];
      let (expr, unsupported_reason) = match lowerer.expr(body, guard.expr) {
        Ok(expr) => (Some(expr), None),
        Err(reason) => (None, Some(reason)),
      };
      lowerer.substitutions.clear();
      VRefinement {
        target,
        is_return,
        expr,
        unsupported_reason,
      }
    })
    .collect();

  VFunction {
    file: file.to_owned(),
    function: function.to_owned(),
    params,
    return_type,
    body: lowered_body,
    unsupported_reason: body_unsupported,
    requires,
    ensures,
    refinements,
  }
}

/// Whether the HIR expression rooted at `id` references `target`.
///
/// The syntactic spec-slop test; works even when the clause is
/// outside the pure fragment and cannot lower.
#[must_use]
#[allow(
  clippy::too_many_lines,
  reason = "one exhaustive walk over every HIR expression form"
)]
#[allow(clippy::match_same_arms, reason = "several forms recurse identically")]
pub fn hir_references(body: &Body, id: ExprId, target: &str) -> bool {
  fn statement(body: &Body, stmt: &togi_hir::Statement, target: &str) -> bool {
    match stmt {
      togi_hir::Statement::Let {
        init, else_block, ..
      } =>
        hir_references(body, *init, target)
          || else_block.is_some_and(|block| hir_references(body, block, target)),
      togi_hir::Statement::Assign {
        target: t, value, ..
      } => hir_references(body, *t, target) || hir_references(body, *value, target),
      togi_hir::Statement::Expr(id) | togi_hir::Statement::Return(Some(id)) =>
        hir_references(body, *id, target),
      togi_hir::Statement::LocalFn { definition, .. } => hir_references(body, *definition, target),
      togi_hir::Statement::For {
        iterable,
        body: loop_body,
        ..
      } => {
        let iterable = match iterable {
          togi_hir::ForIterable::Expr(id) => hir_references(body, *id, target),
          togi_hir::ForIterable::Range { start, end, .. } =>
            hir_references(body, *start, target) || hir_references(body, *end, target),
        };
        iterable || hir_references(body, *loop_body, target)
      },
      togi_hir::Statement::While {
        condition,
        body: loop_body,
      } => {
        let condition_ok = match condition {
          togi_hir::IfCondition::Expr(id) => hir_references(body, *id, target),
          togi_hir::IfCondition::Let { value, .. } => hir_references(body, *value, target),
        };
        condition_ok || hir_references(body, *loop_body, target)
      },
      togi_hir::Statement::Return(None)
      | togi_hir::Statement::Break
      | togi_hir::Statement::Continue
      | togi_hir::Statement::Unsupported { .. } => false,
    }
  }

  match body.expr(id) {
    togi_hir::Expr::Name(name) => name == target,
    togi_hir::Expr::Path(segments) => segments.iter().any(|segment| segment == target),
    togi_hir::Expr::StringLiteral(_)
    | togi_hir::Expr::NumberLiteral(_)
    | togi_hir::Expr::BooleanLiteral(_)
    | togi_hir::Expr::Break
    | togi_hir::Expr::Continue
    | togi_hir::Expr::Unsupported { .. } => false,
    togi_hir::Expr::Binary { left, right, .. } =>
      hir_references(body, *left, target) || hir_references(body, *right, target),
    togi_hir::Expr::Unary { arg, .. } => hir_references(body, *arg, target),
    togi_hir::Expr::Array(items) | togi_hir::Expr::Tuple(items) =>
      items.iter().any(|item| hir_references(body, *item, target)),
    togi_hir::Expr::Record { fields } => fields
      .iter()
      .any(|field| hir_references(body, field.value(), target)),
    togi_hir::Expr::Template { exprs, .. } =>
      exprs.iter().any(|expr| hir_references(body, *expr, target)),
    togi_hir::Expr::If {
      condition,
      then_branch,
      else_branch,
    } => {
      let condition_ok = match condition {
        togi_hir::IfCondition::Expr(condition_id) => hir_references(body, *condition_id, target),
        togi_hir::IfCondition::Let { value, .. } => hir_references(body, *value, target),
      };
      condition_ok
        || hir_references(body, *then_branch, target)
        || else_branch.is_some_and(|branch| hir_references(body, branch, target))
    },
    togi_hir::Expr::Pipe { left, right } =>
      hir_references(body, *left, target) || hir_references(body, *right, target),
    togi_hir::Expr::Range { start, end, .. } =>
      hir_references(body, *start, target) || hir_references(body, *end, target),
    togi_hir::Expr::Spread(id)
    | togi_hir::Expr::Unsafe(id)
    | togi_hir::Expr::Propagate(id)
    | togi_hir::Expr::Try(id)
    | togi_hir::Expr::Await(id) => hir_references(body, *id, target),
    togi_hir::Expr::New { callee, args } =>
      hir_references(body, *callee, target)
        || args.iter().any(|arg| hir_references(body, *arg, target)),
    togi_hir::Expr::Index { object, index } =>
      hir_references(body, *object, target) || hir_references(body, *index, target),
    togi_hir::Expr::Match { subject, arms } =>
      hir_references(body, *subject, target)
        || arms.iter().any(|arm| {
          arm
            .guard
            .is_some_and(|guard| hir_references(body, guard, target))
            || hir_references(body, arm.body, target)
        }),
    togi_hir::Expr::Return(Some(value)) => hir_references(body, *value, target),
    togi_hir::Expr::Return(None) => false,
    togi_hir::Expr::Member { object, .. } => hir_references(body, *object, target),
    togi_hir::Expr::Call { callee, args, .. } =>
      hir_references(body, *callee, target)
        || args.iter().any(|arg| match arg {
          togi_hir::CallArg::Positional(arg_id) | togi_hir::CallArg::Spread(arg_id) =>
            hir_references(body, *arg_id, target),
          togi_hir::CallArg::Named { value, .. } => hir_references(body, *value, target),
        }),
    togi_hir::Expr::Closure {
      body: closure_body, ..
    } => hir_references(body, *closure_body, target),
    togi_hir::Expr::Handle { expr, clauses } =>
      hir_references(body, *expr, target)
        || clauses.iter().any(|clause| {
          let clause_body = match clause {
            togi_hir::HandlerClause::Operation { body, .. }
            | togi_hir::HandlerClause::Return { body, .. } => body,
          };
          hir_references(body, *clause_body, target)
        }),
    togi_hir::Expr::Jsx {
      tag,
      attributes,
      children,
    } => {
      let tag_ok = match tag {
        togi_hir::JsxTag::Component(component) => hir_references(body, *component, target),
        togi_hir::JsxTag::Intrinsic(_) | togi_hir::JsxTag::Fragment => false,
      };
      tag_ok
        || attributes.iter().any(|attribute| match attribute {
          togi_hir::JsxAttribute::Field { value, .. } => hir_references(body, *value, target),
          togi_hir::JsxAttribute::Spread(value) => hir_references(body, *value, target),
        })
        || children
          .iter()
          .any(|child| hir_references(body, *child, target))
    },
    togi_hir::Expr::Block { statements, tail } =>
      statements.iter().any(|stmt| statement(body, stmt, target))
        || tail.is_some_and(|tail_id| hir_references(body, tail_id, target)),
  }
}
