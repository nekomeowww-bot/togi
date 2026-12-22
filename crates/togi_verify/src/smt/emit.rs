use std::collections::{BTreeMap, BTreeSet};

use crate::ir::{VBinaryOp, VContract, VExpr, VFunction, VType, VUnaryOp};

/// Whether `expr` contains `/` or `%`.
///
/// Codegen lowers both to the JavaScript operators (`crates/togi_codegen`
/// `binary_operator`): `/` is floating-point division and `%` truncates
/// toward zero, whereas SMT-LIB `div`/`mod` are Euclidean. Neither can be
/// modelled soundly for every operand (float division can be fractional,
/// division by zero is `Infinity`/`NaN` at runtime), so proof obligations
/// and `requires` checks containing either operator are not emitted and
/// stay runtime-guarded.
#[must_use]
pub fn contains_div_or_mod(expr: &VExpr) -> bool {
  match expr {
    VExpr::Binary(VBinaryOp::Div | VBinaryOp::Mod, _, _) => true,
    VExpr::Var(_) | VExpr::IntLit(_) | VExpr::BoolLit(_) => false,
    VExpr::Unary(_, operand) => contains_div_or_mod(operand),
    VExpr::Binary(_, left, right) => contains_div_or_mod(left) || contains_div_or_mod(right),
    VExpr::If {
      cond,
      then_branch,
      else_branch,
    } =>
      contains_div_or_mod(cond)
        || contains_div_or_mod(then_branch)
        || contains_div_or_mod(else_branch),
    VExpr::Let { value, body, .. } => contains_div_or_mod(value) || contains_div_or_mod(body),
    VExpr::Call { args, .. } => args.iter().any(contains_div_or_mod),
  }
}

/// Renders an IR expression as SMT-LIB 2.
///
/// `/` and `%` are rendered with truncating (toward-zero) integer
/// semantics built from Euclidean `div`/`mod` over `|b|`, matching the
/// JavaScript `%` for nonzero divisors; proof-obligation emission
/// refuses scripts containing them (see [`contains_div_or_mod`]), so
/// this rendering is never relied on for a verdict.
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
      let left_smt = emit_smt_expr(left);
      let right_smt = emit_smt_expr(right);
      match op {
        VBinaryOp::Div => {
          // Truncating division from Euclidean div over |b|: the
          // Euclidean quotient is one too low for negative dividends
          // with a nonzero remainder.
          format!(
            "(ite (or (not (< {left_smt} 0)) (= (mod {left_smt} (abs {right_smt})) 0)) \
             (div {left_smt} (abs {right_smt})) (+ (div {left_smt} (abs {right_smt})) 1))"
          )
        },
        VBinaryOp::Mod => {
          // Truncating remainder (sign of the dividend) from the
          // Euclidean remainder over |b|.
          format!(
            "(ite (or (= (mod {left_smt} (abs {right_smt})) 0) (not (< {left_smt} 0))) \
             (mod {left_smt} (abs {right_smt})) (- (mod {left_smt} (abs {right_smt})) (abs {right_smt})))"
          )
        },
        _ => {
          let symbol = match op {
            VBinaryOp::Add => "+",
            VBinaryOp::Sub => "-",
            VBinaryOp::Mul => "*",
            VBinaryOp::Eq => "=",
            VBinaryOp::Ne => "distinct",
            VBinaryOp::Lt => "<",
            VBinaryOp::Le => "<=",
            VBinaryOp::Gt => ">",
            VBinaryOp::Ge => ">=",
            VBinaryOp::And => "and",
            VBinaryOp::Or => "or",
            VBinaryOp::Div | VBinaryOp::Mod => unreachable!("handled above"),
          };
          format!("({symbol} {left_smt} {right_smt})")
        },
      }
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

fn infer_smt_type(expr: &VExpr, env: &[(String, VType)]) -> Option<VType> {
  match expr {
    // Innermost binding wins: environments push `let` binders at
    // the end, so a shadowed name must resolve to the binder, not
    // to an outer parameter of the same name.
    VExpr::Var(name) => env
      .iter()
      .rev()
      .find(|(entry, _)| entry == name)
      .map(|(_, ty)| ty.clone()),
    VExpr::IntLit(_) => Some(VType::Int),
    VExpr::BoolLit(_) | VExpr::Unary(VUnaryOp::Not, _) => Some(VType::Bool),
    VExpr::Unary(VUnaryOp::Neg, operand) =>
      Some(infer_smt_type(operand, env).unwrap_or(VType::Int)),
    VExpr::Binary(op, left, right) => match op {
      VBinaryOp::Add | VBinaryOp::Sub | VBinaryOp::Mul | VBinaryOp::Div | VBinaryOp::Mod => Some(
        infer_smt_type(left, env)
          .or_else(|| infer_smt_type(right, env))
          .unwrap_or(VType::Int),
      ),
      _ => Some(VType::Bool),
    },
    VExpr::If {
      then_branch,
      else_branch,
      ..
    } => infer_smt_type(then_branch, env).or_else(|| infer_smt_type(else_branch, env)),
    VExpr::Let { name, value, body } => {
      let value_ty = infer_smt_type(value, env).unwrap_or(VType::Int);
      let mut inner: Vec<(String, VType)> = env.to_vec();
      inner.push((name.clone(), value_ty));
      infer_smt_type(body, &inner)
    },
    VExpr::Call { .. } => None,
  }
}

type CallSignature = (Vec<&'static str>, &'static str);

fn record_call(
  signatures: &mut BTreeMap<String, CallSignature>,
  name: &str,
  args: &[VType],
  ret: &VType,
) {
  let args: Vec<&'static str> = args.iter().map(VType::smt_name).collect();
  let ret_name = ret.smt_name();
  match signatures.get_mut(name) {
    None => {
      signatures.insert(name.to_owned(), (args, ret_name));
    },
    Some((existing_args, existing_ret)) => {
      if existing_args.len() == args.len() {
        for (existing, new) in existing_args.iter_mut().zip(&args) {
          if *existing == "Int" && *new != "Int" {
            *existing = new;
          }
        }
      }
      if *existing_ret == "Int" && ret_name != "Int" {
        *existing_ret = ret_name;
      }
    },
  }
}

fn sort_to_type(sort: &str) -> VType {
  match sort {
    "Bool" => VType::Bool,
    "Real" => VType::Real,
    _ => VType::Int,
  }
}

/// The type `name` must have at its uses in `expr`, given the type
/// `expr` itself is expected to have. Looking through the use sites
/// lets a `let y = f(flag); y` (where `y` is used where a `Bool` is
/// expected) type the call `f(flag)` as returning `Bool` instead of
/// defaulting to `Int`.
fn infer_usage_type(
  name: &str,
  expr: &VExpr,
  expected: Option<VType>,
  env: &[(String, VType)],
  signatures: &BTreeMap<String, CallSignature>,
) -> Option<VType> {
  match expr {
    VExpr::Var(used) => (used == name).then_some(expected).flatten(),
    VExpr::IntLit(_) | VExpr::BoolLit(_) => None,
    VExpr::Unary(VUnaryOp::Neg, operand) => infer_usage_type(
      name,
      operand,
      expected.or(Some(VType::Int)),
      env,
      signatures,
    ),
    VExpr::Unary(VUnaryOp::Not, operand) =>
      infer_usage_type(name, operand, Some(VType::Bool), env, signatures),
    VExpr::Binary(op, left, right) => match op {
      VBinaryOp::And | VBinaryOp::Or =>
        infer_usage_type(name, left, Some(VType::Bool), env, signatures)
          .or_else(|| infer_usage_type(name, right, Some(VType::Bool), env, signatures)),
      VBinaryOp::Eq | VBinaryOp::Ne => infer_usage_type(
        name,
        left,
        infer_smt_type_with_signatures(right, env, signatures),
        env,
        signatures,
      )
      .or_else(|| {
        infer_usage_type(
          name,
          right,
          infer_smt_type_with_signatures(left, env, signatures),
          env,
          signatures,
        )
      }),
      VBinaryOp::Lt
      | VBinaryOp::Le
      | VBinaryOp::Gt
      | VBinaryOp::Ge
      | VBinaryOp::Add
      | VBinaryOp::Sub
      | VBinaryOp::Mul
      | VBinaryOp::Div
      | VBinaryOp::Mod => {
        let left_expected =
          infer_smt_type_with_signatures(right, env, signatures).or_else(|| expected.clone());
        let right_expected =
          infer_smt_type_with_signatures(left, env, signatures).or_else(|| expected.clone());
        infer_usage_type(name, left, left_expected, env, signatures)
          .or_else(|| infer_usage_type(name, right, right_expected, env, signatures))
      },
    },
    VExpr::If {
      cond,
      then_branch,
      else_branch,
    } => infer_usage_type(name, cond, Some(VType::Bool), env, signatures)
      .or_else(|| infer_usage_type(name, then_branch, expected.clone(), env, signatures))
      .or_else(|| infer_usage_type(name, else_branch, expected, env, signatures)),
    VExpr::Let {
      name: inner_name,
      value,
      body,
    } => {
      let value_ty = infer_usage_type(inner_name, body, expected.clone(), env, signatures)
        .or_else(|| infer_smt_type(value, env));
      if inner_name == name {
        // `body` uses the inner binding; only `value` sees `name`.
        infer_usage_type(name, value, value_ty, env, signatures)
      } else {
        infer_usage_type(name, value, value_ty.clone(), env, signatures).or_else(|| {
          let mut inner: Vec<(String, VType)> = env.to_vec();
          inner.push((inner_name.clone(), value_ty.unwrap_or(VType::Int)));
          infer_usage_type(name, body, expected, &inner, signatures)
        })
      }
    },
    VExpr::Call { name: callee, args } => {
      let known = signatures.get(callee);
      args.iter().enumerate().find_map(|(index, arg)| {
        let arg_expected = known
          .and_then(|(arg_sorts, _)| arg_sorts.get(index))
          .map(|sort| sort_to_type(sort));
        infer_usage_type(name, arg, arg_expected, env, signatures)
      })
    },
  }
}

/// `infer_smt_type` extended with already-recorded call signatures,
/// so a call whose return sort is known types its result.
fn infer_smt_type_with_signatures(
  expr: &VExpr,
  env: &[(String, VType)],
  signatures: &BTreeMap<String, CallSignature>,
) -> Option<VType> {
  match expr {
    VExpr::Call { name, .. } => signatures.get(name).map(|(_, ret)| sort_to_type(ret)),
    VExpr::If {
      then_branch,
      else_branch,
      ..
    } => infer_smt_type_with_signatures(then_branch, env, signatures)
      .or_else(|| infer_smt_type_with_signatures(else_branch, env, signatures)),
    VExpr::Let { name, value, body } => {
      let value_ty = infer_smt_type_with_signatures(value, env, signatures)
        .or_else(|| infer_usage_type(name, body, None, env, signatures))
        .unwrap_or(VType::Int);
      let mut inner: Vec<(String, VType)> = env.to_vec();
      inner.push((name.clone(), value_ty));
      infer_smt_type_with_signatures(body, &inner, signatures)
    },
    _ => infer_smt_type(expr, env),
  }
}

fn collect_call(
  name: &str,
  args: &[VExpr],
  expected: Option<VType>,
  env: &[(String, VType)],
  signatures: &mut BTreeMap<String, CallSignature>,
) {
  let existing = signatures.get(name).cloned();
  let arg_types: Vec<VType> = args
    .iter()
    .enumerate()
    .map(|(index, arg)| {
      infer_smt_type(arg, env)
        .or_else(|| {
          existing
            .as_ref()
            .and_then(|(known, _)| known.get(index).map(|sort| sort_to_type(sort)))
        })
        .unwrap_or(VType::Int)
    })
    .collect();
  let ret = expected
    .or_else(|| existing.as_ref().map(|(_, ret)| sort_to_type(ret)))
    .unwrap_or(VType::Int);
  record_call(signatures, name, &arg_types, &ret);
  let recorded = signatures.get(name).cloned();
  for (index, arg) in args.iter().enumerate() {
    let arg_expected = recorded
      .as_ref()
      .and_then(|(known, _)| known.get(index).map(|sort| sort_to_type(sort)));
    collect_calls(arg, arg_expected, env, signatures);
  }
}

fn collect_calls(
  expr: &VExpr,
  expected: Option<VType>,
  env: &[(String, VType)],
  signatures: &mut BTreeMap<String, CallSignature>,
) {
  match expr {
    VExpr::Var(_) | VExpr::IntLit(_) | VExpr::BoolLit(_) => {},
    VExpr::Unary(VUnaryOp::Neg, operand) => {
      let operand_expected = infer_smt_type(operand, env)
        .or(expected)
        .or(Some(VType::Int));
      collect_calls(operand, operand_expected, env, signatures);
    },
    VExpr::Unary(VUnaryOp::Not, operand) =>
      collect_calls(operand, Some(VType::Bool), env, signatures),
    VExpr::Binary(op, left, right) => match op {
      VBinaryOp::And | VBinaryOp::Or => {
        collect_calls(left, Some(VType::Bool), env, signatures);
        collect_calls(right, Some(VType::Bool), env, signatures);
      },
      VBinaryOp::Eq | VBinaryOp::Ne => {
        collect_calls(
          left,
          infer_smt_type(right, env).or(Some(VType::Int)),
          env,
          signatures,
        );
        collect_calls(
          right,
          infer_smt_type(left, env).or(Some(VType::Int)),
          env,
          signatures,
        );
      },
      VBinaryOp::Lt
      | VBinaryOp::Le
      | VBinaryOp::Gt
      | VBinaryOp::Ge
      | VBinaryOp::Add
      | VBinaryOp::Sub
      | VBinaryOp::Mul
      | VBinaryOp::Div
      | VBinaryOp::Mod => {
        let left_expected = infer_smt_type(right, env)
          .or_else(|| expected.clone())
          .or(Some(VType::Int));
        let right_expected = infer_smt_type(left, env)
          .or_else(|| expected.clone())
          .or(Some(VType::Int));
        collect_calls(left, left_expected, env, signatures);
        collect_calls(right, right_expected, env, signatures);
      },
    },
    VExpr::If {
      cond,
      then_branch,
      else_branch,
    } => {
      collect_calls(cond, Some(VType::Bool), env, signatures);
      collect_calls(then_branch, expected.clone(), env, signatures);
      collect_calls(else_branch, expected, env, signatures);
    },
    VExpr::Let { name, value, body } => {
      // A call in `value` whose sort is not yet known (e.g.
      // `let y = f(flag); y`) takes its expected type from the uses
      // of `name` in `body`, so `f` is declared `(Bool) -> Bool`.
      let usage_ty = infer_usage_type(name, body, expected.clone(), env, signatures);
      let value_expected = infer_smt_type(value, env).or(usage_ty);
      collect_calls(value, value_expected.clone(), env, signatures);
      let value_ty = infer_smt_type_with_signatures(value, env, signatures)
        .or(value_expected)
        .unwrap_or(VType::Int);
      let mut inner: Vec<(String, VType)> = env.to_vec();
      inner.push((name.clone(), value_ty));
      collect_calls(body, expected.clone(), &inner, signatures);
      // Collecting the body may have refined a known signature for
      // `value`; re-collect it once so the refinement sticks.
      if let Some(refined) = infer_usage_type(name, body, expected, env, signatures)
        && infer_smt_type(value, env).is_none()
      {
        collect_calls(value, Some(refined), env, signatures);
      }
    },
    VExpr::Call { name, args } => collect_call(name, args, expected, env, signatures),
  }
}

/// Declares every function called by `roots`, with argument and return
/// sorts inferred from the call sites (the expected type of each root
/// is the sort a call at its head must produce).
#[allow(
  clippy::format_push_string,
  reason = "one formatted append per line reads clearer"
)]
fn declare_calls(function: &VFunction, roots: &[(&VExpr, Option<VType>)], out: &mut String) {
  let mut env = function.params.clone();
  env.push(("result".to_owned(), function.return_type.clone()));
  let mut signatures: BTreeMap<String, CallSignature> = BTreeMap::new();
  for (expr, expected) in roots {
    collect_calls(expr, (*expected).clone(), &env, &mut signatures);
  }
  for (name, (args, ret)) in signatures {
    out.push_str(&format!(
      "(declare-fun {} ({}) {})\n",
      sanitize_smt_name(&name),
      args.join(" "),
      ret
    ));
  }
}

/// The plain (last `::` segment) name of a possibly qualified name.
fn plain_segment(name: &str) -> &str {
  name.rsplit("::").next().unwrap_or(name)
}

/// One callee contract instantiated at one call site: the callee's
/// premises (its `#[requires]` plus parameter refinements, with
/// the actual arguments substituted) and one `ensures` conclusion
/// (with `result` bound to the call term itself).
#[derive(Debug, Clone)]
struct Instantiation {
  premises: Vec<VExpr>,
  conclusion: VExpr,
}

/// Lookup context for modular instantiation over one function's
/// registry.
struct ModularContext<'a> {
  contracts: &'a [VContract],
  by_name: BTreeMap<String, usize>,
  /// Display names of contracts that can reach the caller through
  /// the call graph (including the caller itself): instantiating
  /// those would let a function assume its own (or a mutually
  /// recursive partner's) ensures circularly, so they stay
  /// uninterpreted in the caller's obligation.
  excluded: BTreeSet<String>,
}

impl<'a> ModularContext<'a> {
  fn new(function: &'a VFunction) -> Self {
    let contracts = &function.callee_contracts;
    let mut by_name: BTreeMap<String, usize> = BTreeMap::new();
    for (index, contract) in contracts.iter().enumerate() {
      for name in &contract.names {
        by_name.entry(name.clone()).or_insert(index);
      }
    }
    let mut excluded = BTreeSet::new();
    for (index, contract) in contracts.iter().enumerate() {
      if reaches_contract(index, &function.function, contracts, &by_name) {
        excluded.insert(contract.function.clone());
      }
    }
    Self {
      contracts,
      by_name,
      excluded,
    }
  }

  fn contract_for(&self, name: &str) -> Option<usize> {
    self
      .by_name
      .get(name)
      .or_else(|| self.by_name.get(plain_segment(name)))
      .copied()
  }
}

/// Whether the contract at `start` is, or can reach by following
/// body call names through the registry, the contract for
/// `target_display`.
fn reaches_contract(
  start: usize,
  target_display: &str,
  contracts: &[VContract],
  by_name: &BTreeMap<String, usize>,
) -> bool {
  let target_plain = plain_segment(target_display);
  let mut visited: BTreeSet<usize> = BTreeSet::new();
  let mut stack = vec![start];
  while let Some(index) = stack.pop() {
    if !visited.insert(index) {
      continue;
    }
    let contract = &contracts[index];
    if contract.function == target_display || plain_segment(&contract.function) == target_plain {
      return true;
    }
    for call in &contract.calls {
      if let Some(&next) = by_name
        .get(call)
        .or_else(|| by_name.get(plain_segment(call)))
      {
        stack.push(next);
      } else if call == target_display || plain_segment(call) == target_plain {
        return true;
      }
    }
  }
  false
}

/// Simultaneous substitution (a sequential fold would rewrite
/// variables captured inside an already-inserted argument).
/// Returns `None` on capture: a replacement referencing a `let`
/// binder's name would silently rebind under that binder.
fn substitute_many(expr: &VExpr, subs: &[(String, VExpr)]) -> Option<VExpr> {
  match expr {
    VExpr::Var(name) => Some(
      subs
        .iter()
        .find(|(from, _)| from == name)
        .map_or_else(|| expr.clone(), |(_, to)| to.clone()),
    ),
    VExpr::IntLit(_) | VExpr::BoolLit(_) => Some(expr.clone()),
    VExpr::Unary(op, operand) => Some(VExpr::Unary(*op, Box::new(substitute_many(operand, subs)?))),
    VExpr::Binary(op, left, right) => Some(VExpr::Binary(
      *op,
      Box::new(substitute_many(left, subs)?),
      Box::new(substitute_many(right, subs)?),
    )),
    VExpr::If {
      cond,
      then_branch,
      else_branch,
    } => Some(VExpr::If {
      cond: Box::new(substitute_many(cond, subs)?),
      then_branch: Box::new(substitute_many(then_branch, subs)?),
      else_branch: Box::new(substitute_many(else_branch, subs)?),
    }),
    VExpr::Let { name, value, body } => {
      if subs.iter().any(|(_, to)| to.references(name)) {
        return None;
      }
      let value = substitute_many(value, subs)?;
      let inner: Vec<(String, VExpr)> = subs
        .iter()
        .filter(|(from, _)| from != name)
        .cloned()
        .collect();
      Some(VExpr::Let {
        name: name.clone(),
        value: Box::new(value),
        body: Box::new(substitute_many(body, &inner)?),
      })
    },
    VExpr::Call { name, args } => {
      let mut substituted = Vec::with_capacity(args.len());
      for arg in args {
        substituted.push(substitute_many(arg, subs)?);
      }
      Some(VExpr::Call {
        name: name.clone(),
        args: substituted,
      })
    },
  }
}

/// Instantiates `contract` at the call term `call` (arity already
/// checked by the caller), or `None` when a substitution captures.
fn instantiate(contract: &VContract, call: &VExpr) -> Option<Vec<Instantiation>> {
  let VExpr::Call { args, .. } = call else {
    return None;
  };
  if contract.params.iter().any(|(name, _)| name == "result") {
    return None;
  }
  let param_subs: Vec<(String, VExpr)> = contract
    .params
    .iter()
    .zip(args)
    .map(|((name, _), arg)| (name.clone(), arg.clone()))
    .collect();
  // Duplicate parameter names would make substitution ambiguous.
  let param_names: BTreeSet<&str> = param_subs.iter().map(|(name, _)| name.as_str()).collect();
  if param_names.len() != param_subs.len() {
    return None;
  }
  let mut premises = Vec::with_capacity(contract.requires.len());
  for require in &contract.requires {
    premises.push(substitute_many(require, &param_subs)?);
  }
  let mut all_subs = param_subs;
  all_subs.push(("result".to_owned(), call.clone()));
  let mut out = Vec::with_capacity(contract.ensures.len());
  for ensure in &contract.ensures {
    let conclusion = substitute_many(ensure, &all_subs)?;
    if contains_div_or_mod(&conclusion) || premises.iter().any(contains_div_or_mod) {
      continue;
    }
    out.push(Instantiation {
      premises: premises.clone(),
      conclusion,
    });
  }
  Some(out)
}

fn instantiation_key(instantiation: &Instantiation) -> String {
  let mut key = String::new();
  for premise in &instantiation.premises {
    key.push_str(&emit_smt_expr(premise));
    key.push(';');
  }
  key.push_str("=>");
  key.push_str(&emit_smt_expr(&instantiation.conclusion));
  key
}

/// Walks `expr` collecting one [`Instantiation`] per
/// (call site, ensures clause) pair. Calls introduced by an
/// instantiated ensures are themselves instantiated, with the
/// callee pushed on `stack` so recursive and mutually recursive
/// contracts terminate instead of unfolding forever. Calls in the
/// original expression are walked at the caller's stack level.
fn collect_from(
  expr: &VExpr,
  ctx: &ModularContext<'_>,
  stack: &mut Vec<String>,
  out: &mut Vec<Instantiation>,
  seen: &mut BTreeSet<String>,
) {
  match expr {
    VExpr::Call { name, args } => {
      if let Some(index) = ctx.contract_for(name) {
        let contract = &ctx.contracts[index];
        if !ctx.excluded.contains(&contract.function)
          && !stack.iter().any(|active| active == &contract.function)
          && args.len() == contract.params.len()
          && let Some(instantiations) = instantiate(contract, expr)
        {
          let mut fresh = Vec::new();
          for instantiation in instantiations {
            if seen.insert(instantiation_key(&instantiation)) {
              fresh.push(instantiation);
            }
          }
          for instantiation in &fresh {
            out.push(instantiation.clone());
          }
          stack.push(contract.function.clone());
          for instantiation in &fresh {
            for premise in &instantiation.premises {
              collect_from(premise, ctx, stack, out, seen);
            }
            collect_from(&instantiation.conclusion, ctx, stack, out, seen);
          }
          stack.pop();
        }
      }
      for arg in args {
        collect_from(arg, ctx, stack, out, seen);
      }
    },
    VExpr::Unary(_, operand) => collect_from(operand, ctx, stack, out, seen),
    VExpr::Binary(_, left, right) => {
      collect_from(left, ctx, stack, out, seen);
      collect_from(right, ctx, stack, out, seen);
    },
    VExpr::If {
      cond,
      then_branch,
      else_branch,
    } => {
      collect_from(cond, ctx, stack, out, seen);
      collect_from(then_branch, ctx, stack, out, seen);
      collect_from(else_branch, ctx, stack, out, seen);
    },
    VExpr::Let { value, body, .. } => {
      collect_from(value, ctx, stack, out, seen);
      collect_from(body, ctx, stack, out, seen);
    },
    VExpr::Var(_) | VExpr::IntLit(_) | VExpr::BoolLit(_) => {},
  }
}

/// Every callee contract instantiated at a call site occurring in
/// `roots`, deduplicated. Instantiation is per call site: the
/// callee's ensures with its parameters bound to the actual
/// arguments and `result` bound to the call term, asserted only
/// under its requires — discharging those requires from the
/// caller's hypotheses is therefore the caller's obligation, not
/// an assumption (see [`VContract`]).
fn collect_instantiations(ctx: &ModularContext<'_>, roots: &[&VExpr]) -> Vec<Instantiation> {
  let mut out = Vec::new();
  let mut seen = BTreeSet::new();
  let mut stack = Vec::new();
  for root in roots {
    collect_from(root, ctx, &mut stack, &mut out, &mut seen);
  }
  out
}

fn instantiation_assert(instantiation: &Instantiation) -> String {
  let conclusion = emit_smt_expr(&instantiation.conclusion);
  match instantiation.premises.len() {
    0 => format!("(assert {conclusion})\n"),
    1 => format!(
      "(assert (=> {} {conclusion}))\n",
      emit_smt_expr(&instantiation.premises[0])
    ),
    _ => {
      let premises: Vec<String> = instantiation.premises.iter().map(emit_smt_expr).collect();
      format!("(assert (=> (and {}) {conclusion}))\n", premises.join(" "))
    },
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
/// body, hypotheses are asserted, instantiated same-package
/// callee contracts (see [`VContract`]) are asserted at their call
/// sites, and the negation of the clause is asserted, followed by
/// `(check-sat)`. Returns `None` when the body or clause did not
/// lower.
#[must_use]
#[allow(
  clippy::format_push_string,
  reason = "one formatted append per line reads clearer"
)]
pub fn emit_proof_obligation(function: &VFunction, clause_expr: &VExpr) -> Option<String> {
  let body = function.body.as_ref()?;
  // `/` and `%` have no sound SMT-LIB rendering (see
  // `contains_div_or_mod`); any script mentioning them stays
  // runtime-guarded instead of risking an unsound verdict.
  if contains_div_or_mod(body) || contains_div_or_mod(clause_expr) {
    return None;
  }
  for clause in &function.requires {
    if clause.expr.as_ref().is_some_and(contains_div_or_mod) {
      return None;
    }
  }
  for guard in &function.refinements {
    if !guard.is_return && guard.expr.as_ref().is_some_and(contains_div_or_mod) {
      return None;
    }
  }
  let mut roots: Vec<(&VExpr, Option<VType>)> = vec![
    (body, Some(function.return_type.clone())),
    (clause_expr, Some(VType::Bool)),
  ];
  for clause in &function.requires {
    if let Some(expr) = &clause.expr {
      roots.push((expr, Some(VType::Bool)));
    }
  }
  for guard in &function.refinements {
    if !guard.is_return
      && let Some(expr) = &guard.expr
    {
      roots.push((expr, Some(VType::Bool)));
    }
  }
  // G4: instantiate same-package callee contracts at every call
  // site in the body, the clause, and the hypotheses. Calls that
  // instantiation introduces (inside a callee's ensures) also need
  // declarations, so their expressions join the declare roots.
  let ctx = ModularContext::new(function);
  let root_exprs: Vec<&VExpr> = roots.iter().map(|(expr, _)| *expr).collect();
  let instantiations = collect_instantiations(&ctx, &root_exprs);
  let extra_exprs: Vec<VExpr> = instantiations
    .iter()
    .flat_map(|instantiation| {
      instantiation
        .premises
        .iter()
        .chain(std::iter::once(&instantiation.conclusion))
        .cloned()
        .collect::<Vec<VExpr>>()
    })
    .collect();
  let mut declare_roots = roots.clone();
  for expr in &extra_exprs {
    declare_roots.push((expr, Some(VType::Bool)));
  }
  let mut out = String::new();
  header(function, &mut out);
  declare_calls(function, &declare_roots, &mut out);
  out.push_str(&format!(
    "(declare-const result {})\n",
    function.return_type.smt_name()
  ));
  out.push_str(&format!("(assert (= result {}))\n", emit_smt_expr(body)));
  assert_hypotheses(function, &mut out);
  for instantiation in &instantiations {
    out.push_str(&instantiation_assert(instantiation));
  }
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
  if hypotheses.iter().any(|expr| contains_div_or_mod(expr)) {
    return None;
  }
  let roots: Vec<(&VExpr, Option<VType>)> = hypotheses
    .iter()
    .map(|expr| (*expr, Some(VType::Bool)))
    .collect();
  let mut out = String::new();
  header(function, &mut out);
  declare_calls(function, &roots, &mut out);
  if hypotheses.len() == 1 {
    out.push_str(&format!("(assert {})\n", emit_smt_expr(hypotheses[0])));
  } else {
    let conjunction: Vec<String> = hypotheses.iter().map(|e| emit_smt_expr(e)).collect();
    out.push_str(&format!("(assert (and {}))\n", conjunction.join(" ")));
  }
  out.push_str("(check-sat)\n(get-model)\n");
  Some(out)
}

/// Records the sort a variable's uses imply: `Bool` when every use is
/// in a boolean position, `Int` when any use is arithmetic (a name
/// used both ways defaults to `Int`, matching the opaque fallback).
/// Declared sorts win over use-implied sorts: a use of a variable
/// whose declared (or `let`-bound) type is `Real` (`Number`) is
/// recorded in `real_vars`, as is every variable combined or
/// compared with a `Real`-typed operand — declaring such a free
/// local as `Int` would prove the obligation over the wrong sort.
fn collect_var_sorts(
  expr: &VExpr,
  expected_bool: Option<bool>,
  env: &[(String, VType)],
  bool_vars: &mut BTreeSet<String>,
  int_vars: &mut BTreeSet<String>,
  real_vars: &mut BTreeSet<String>,
) {
  match expr {
    VExpr::Var(name) => {
      if matches!(lookup_declared_type(env, name), Some(VType::Real)) {
        real_vars.insert(name.clone());
      }
      match expected_bool {
        Some(true) => {
          bool_vars.insert(name.clone());
        },
        Some(false) => {
          int_vars.insert(name.clone());
        },
        None => {},
      }
    },
    VExpr::IntLit(_) | VExpr::BoolLit(_) => {},
    VExpr::Unary(VUnaryOp::Not, operand) => {
      collect_var_sorts(operand, Some(true), env, bool_vars, int_vars, real_vars);
    },
    VExpr::Unary(VUnaryOp::Neg, operand) => {
      collect_var_sorts(operand, Some(false), env, bool_vars, int_vars, real_vars);
    },
    VExpr::Binary(op, left, right) => match op {
      VBinaryOp::And | VBinaryOp::Or => {
        collect_var_sorts(left, Some(true), env, bool_vars, int_vars, real_vars);
        collect_var_sorts(right, Some(true), env, bool_vars, int_vars, real_vars);
      },
      VBinaryOp::Eq | VBinaryOp::Ne => {
        record_real_operand_vars(left, right, env, real_vars);
        record_real_operand_vars(right, left, env, real_vars);
        let left_bool = matches!(**right, VExpr::BoolLit(_))
          || matches!(infer_smt_type(right, env), Some(VType::Bool));
        let right_bool = matches!(**left, VExpr::BoolLit(_))
          || matches!(infer_smt_type(left, env), Some(VType::Bool));
        collect_var_sorts(left, Some(left_bool), env, bool_vars, int_vars, real_vars);
        collect_var_sorts(right, Some(right_bool), env, bool_vars, int_vars, real_vars);
      },
      _ => {
        record_real_operand_vars(left, right, env, real_vars);
        record_real_operand_vars(right, left, env, real_vars);
        collect_var_sorts(left, Some(false), env, bool_vars, int_vars, real_vars);
        collect_var_sorts(right, Some(false), env, bool_vars, int_vars, real_vars);
      },
    },
    VExpr::If {
      cond,
      then_branch,
      else_branch,
    } => {
      collect_var_sorts(cond, Some(true), env, bool_vars, int_vars, real_vars);
      collect_var_sorts(
        then_branch,
        expected_bool,
        env,
        bool_vars,
        int_vars,
        real_vars,
      );
      collect_var_sorts(
        else_branch,
        expected_bool,
        env,
        bool_vars,
        int_vars,
        real_vars,
      );
    },
    VExpr::Let { name, value, body } => {
      let value_ty = infer_smt_type(value, env).unwrap_or(VType::Int);
      collect_var_sorts(value, None, env, bool_vars, int_vars, real_vars);
      let mut inner: Vec<(String, VType)> = env.to_vec();
      inner.push((name.clone(), value_ty));
      collect_var_sorts(body, expected_bool, &inner, bool_vars, int_vars, real_vars);
    },
    VExpr::Call { args, .. } =>
      for arg in args {
        collect_var_sorts(arg, None, env, bool_vars, int_vars, real_vars);
      },
  }
}

/// The declared type of `name` in `env`, innermost binding first.
fn lookup_declared_type<'a>(env: &'a [(String, VType)], name: &str) -> Option<&'a VType> {
  env
    .iter()
    .rev()
    .find(|(entry, _)| entry == name)
    .map(|(_, ty)| ty)
}

/// When `typed` infers as `Real`, every free variable of `other`
/// takes the `Real` sort too (arithmetic and comparison operands
/// share a sort), so `other`'s variables must not be declared `Int`.
fn record_real_operand_vars(
  other: &VExpr,
  typed: &VExpr,
  env: &[(String, VType)],
  real_vars: &mut BTreeSet<String>,
) {
  if matches!(infer_smt_type(typed, env), Some(VType::Real)) {
    real_vars.extend(other.free_vars());
  }
}

/// Whether a `Real`-sorted variable would have to be declared by
/// this obligation (i.e. it is neither a declared parameter nor
/// `result`): such an obligation cannot be emitted soundly.
fn has_undeclared_real_var(
  real_vars: &BTreeSet<String>,
  declared: &BTreeSet<&str>,
  bool_vars: &BTreeSet<String>,
  int_vars: &BTreeSet<String>,
) -> bool {
  real_vars.iter().any(|name| {
    !declared.contains(name.as_str()) && (bool_vars.contains(name) || int_vars.contains(name))
  })
}

/// Collects variable sorts over every expression an invariant
/// obligation asserts: the assumptions, the guard, the target, and
/// the entry hypotheses (`#[requires]`, non-return refinements).
#[allow(
  clippy::too_many_arguments,
  reason = "the sort sets and roots of one obligation, passed together"
)]
fn collect_obligation_var_sorts(
  function: &VFunction,
  assumptions: &[VExpr],
  guard: Option<&VExpr>,
  target: &VExpr,
  declared_env: &[(String, VType)],
  bool_vars: &mut BTreeSet<String>,
  int_vars: &mut BTreeSet<String>,
  real_vars: &mut BTreeSet<String>,
) {
  for assumption in assumptions {
    collect_var_sorts(
      assumption,
      Some(true),
      declared_env,
      bool_vars,
      int_vars,
      real_vars,
    );
  }
  if let Some(guard) = guard {
    collect_var_sorts(
      guard,
      Some(true),
      declared_env,
      bool_vars,
      int_vars,
      real_vars,
    );
  }
  collect_var_sorts(
    target,
    Some(true),
    declared_env,
    bool_vars,
    int_vars,
    real_vars,
  );
  for clause in &function.requires {
    if let Some(expr) = &clause.expr {
      collect_var_sorts(
        expr,
        Some(true),
        declared_env,
        bool_vars,
        int_vars,
        real_vars,
      );
    }
  }
  for refinement in &function.refinements {
    if !refinement.is_return
      && let Some(expr) = &refinement.expr
    {
      collect_var_sorts(
        expr,
        Some(true),
        declared_env,
        bool_vars,
        int_vars,
        real_vars,
      );
    }
  }
}

/// Emits one loop-invariant obligation (ADR-0029).
///
/// Initiation or preservation: the function's `requires` and
/// parameter refinements, the `assumptions` (for preservation, every
/// invariant on the loop plus the loop guard), and the negation of
/// `target` (the invariant at loop entry, resp. after one body
/// execution). Free locals are declared here, sorted by their uses.
/// Returns `None` when any involved expression contains `/` or `%`.
#[must_use]
#[allow(
  clippy::format_push_string,
  reason = "one formatted append per line reads clearer"
)]
pub fn emit_loop_invariant_obligation(
  function: &VFunction,
  assumptions: &[VExpr],
  guard: Option<&VExpr>,
  target: &VExpr,
) -> Option<String> {
  let mut roots: Vec<&VExpr> = assumptions.iter().collect();
  if let Some(guard) = guard {
    roots.push(guard);
  }
  roots.push(target);
  for clause in &function.requires {
    if let Some(expr) = &clause.expr {
      roots.push(expr);
    }
  }
  for refinement in &function.refinements {
    if !refinement.is_return
      && let Some(expr) = &refinement.expr
    {
      roots.push(expr);
    }
  }
  if roots.iter().any(|expr| contains_div_or_mod(expr)) {
    return None;
  }
  let mut declared_env: Vec<(String, VType)> = function.params.clone();
  declared_env.push(("result".to_owned(), function.return_type.clone()));
  let mut bool_vars: BTreeSet<String> = BTreeSet::new();
  let mut int_vars: BTreeSet<String> = BTreeSet::new();
  let mut real_vars: BTreeSet<String> = BTreeSet::new();
  collect_obligation_var_sorts(
    function,
    assumptions,
    guard,
    target,
    &declared_env,
    &mut bool_vars,
    &mut int_vars,
    &mut real_vars,
  );
  let declared: BTreeSet<&str> = function
    .params
    .iter()
    .map(|(name, _)| name.as_str())
    .chain(std::iter::once("result"))
    .collect();
  // A free local whose declared/inferred sort is `Real` cannot be
  // declared here: only `Bool`/`Int` sorts are inferred for free
  // locals, and guessing `Int` for a `Number` local proves the
  // invariant over integers instead. Staying unemitted leaves the
  // obligation runtime-guarded. Declared parameters are exempt:
  // `header` declares them at their declared sort.
  if has_undeclared_real_var(&real_vars, &declared, &bool_vars, &int_vars) {
    return None;
  }
  // G4: same modular instantiation as proof obligations, over the
  // invariant/guard/hypothesis roots.
  let ctx = ModularContext::new(function);
  let instantiations = collect_instantiations(&ctx, &roots);
  let extra_exprs: Vec<VExpr> = instantiations
    .iter()
    .flat_map(|instantiation| {
      instantiation
        .premises
        .iter()
        .chain(std::iter::once(&instantiation.conclusion))
        .cloned()
        .collect::<Vec<VExpr>>()
    })
    .collect();
  let mut out = String::new();
  header(function, &mut out);
  let mut call_roots: Vec<(&VExpr, Option<VType>)> = roots
    .iter()
    .map(|expr| (*expr, Some(VType::Bool)))
    .collect();
  for expr in &extra_exprs {
    call_roots.push((expr, Some(VType::Bool)));
  }
  declare_calls(function, &call_roots, &mut out);
  for name in bool_vars.union(&int_vars) {
    if declared.contains(name.as_str()) {
      continue;
    }
    let sort = if bool_vars.contains(name) && !int_vars.contains(name) {
      "Bool"
    } else {
      "Int"
    };
    out.push_str(&format!(
      "(declare-const {} {sort})\n",
      sanitize_smt_name(name)
    ));
  }
  assert_hypotheses(function, &mut out);
  for instantiation in &instantiations {
    out.push_str(&instantiation_assert(instantiation));
  }
  for assumption in assumptions {
    out.push_str(&format!("(assert {})\n", emit_smt_expr(assumption)));
  }
  if let Some(guard) = guard {
    out.push_str(&format!("(assert {})\n", emit_smt_expr(guard)));
  }
  out.push_str(&format!("(assert (not {}))\n", emit_smt_expr(target)));
  out.push_str("(check-sat)\n(get-model)\n");
  Some(out)
}
