use std::collections::BTreeSet;

use togi_hir::{Body, TypeId};

use super::{
  lower::{Lowerer, binary_op, parse_int_literal},
  types::{AxiomEntry, VClause, VExpr, VFunction, VLoopInvariant, VRefinement, VType},
};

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

  lowerer.substitutions.clear();
  let loop_invariants = lower_loop_invariant_clauses(&mut lowerer, body);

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
    loop_invariants,
  }
}

/// One simple binding that can be substituted into an invariant: a
/// `let name = value` or an assignment `name = value` (`+=` and friends
/// carry their operator). The flag distinguishes a `let` (which may
/// shadow an outer binding, changing which variable later reads and
/// the next iteration's invariant refer to) from an assignment to the
/// existing binding.
type SimpleBinding = (String, togi_hir::ExprId, Option<togi_hir::BinaryOp>, bool);

fn simple_binding(body: &Body, statement: &togi_hir::Statement) -> Option<SimpleBinding> {
  match statement {
    togi_hir::Statement::Let {
      pattern,
      init,
      else_block: None,
      ..
    } => {
      let name = match body.pattern(*pattern) {
        togi_hir::Pattern::Identifier { name, .. } | togi_hir::Pattern::Bind { name, .. } =>
          name.clone(),
        _ => return None,
      };
      Some((name, *init, None, true))
    },
    togi_hir::Statement::Assign {
      target,
      operator,
      value,
    } => match body.expr(*target) {
      togi_hir::Expr::Name(name) => Some((name.clone(), *value, *operator, false)),
      _ => None,
    },
    _ => None,
  }
}

/// Applies one simple binding to a substitution environment: the new
/// value is the assigned expression with the environment in effect
/// before the binding applied.
fn apply_binding(
  lowerer: &mut Lowerer<'_>,
  body: &Body,
  env: &mut Vec<(String, VExpr)>,
  binding: &SimpleBinding,
) -> Result<(), String> {
  let (name, value_id, operator, _is_let) = binding;
  let value = apply_env(&lowerer.expr(body, *value_id)?, env);
  let new_value = match operator {
    None => value,
    Some(operator) => {
      let current = env
        .iter()
        .find(|(bound, _)| bound == name)
        .map_or_else(|| VExpr::Var(name.clone()), |(_, bound)| bound.clone());
      VExpr::Binary(binary_op(*operator)?, Box::new(current), Box::new(value))
    },
  };
  match env.iter_mut().find(|(bound, _)| bound == name) {
    Some((_, slot)) => *slot = new_value,
    None => env.push((name.clone(), new_value)),
  }
  Ok(())
}

fn apply_env(expr: &VExpr, env: &[(String, VExpr)]) -> VExpr {
  env.iter().fold(expr.clone(), |current, (name, value)| {
    current.substitute(name, value)
  })
}

/// Finds the `while` whose body is `target`, returning the simple
/// bindings executed before it (outermost first) and whether an
/// unsupported statement was passed on the way (which poisons the
/// initiation environment: such a statement may have mutated a
/// variable the straight-line bindings do not model).
fn loop_prefix(body: &Body, target: togi_hir::ExprId) -> Option<(Vec<SimpleBinding>, bool)> {
  let mut prefix: Vec<SimpleBinding> = Vec::new();
  let mut poisoned = false;
  let found = search_prefix_block(body, &body.statements, target, &mut prefix, &mut poisoned);
  if found {
    Some((prefix, poisoned))
  } else {
    None
  }
}

fn search_prefix_block(
  body: &Body,
  statements: &[togi_hir::Statement],
  target: togi_hir::ExprId,
  prefix: &mut Vec<SimpleBinding>,
  poisoned: &mut bool,
) -> bool {
  for statement in statements {
    if let togi_hir::Statement::While {
      body: loop_body, ..
    } = statement
      && *loop_body == target
    {
      return true;
    }
    if let Some(binding) = simple_binding(body, statement) {
      prefix.push(binding);
      continue;
    }
    let saved_len = prefix.len();
    let found = search_prefix_statement(body, statement, target, prefix, poisoned);
    if found {
      return true;
    }
    prefix.truncate(saved_len);
  }
  false
}

fn search_prefix_statement(
  body: &Body,
  statement: &togi_hir::Statement,
  target: togi_hir::ExprId,
  prefix: &mut Vec<SimpleBinding>,
  poisoned: &mut bool,
) -> bool {
  match statement {
    togi_hir::Statement::While {
      body: loop_body, ..
    }
    | togi_hir::Statement::For {
      body: loop_body, ..
    } => {
      // Any preceding or enclosing loop poisons the prefix: its
      // iterations may have mutated variables the straight-line
      // bindings do not model (and a `for` loop variable's value is
      // not a simple binding either).
      *poisoned = true;
      let block_id = *loop_body;
      match body.expr(block_id) {
        togi_hir::Expr::Block { statements, .. } =>
          search_prefix_block(body, statements, target, prefix, poisoned),
        _ => false,
      }
    },
    togi_hir::Statement::Let {
      else_block: Some(block_id),
      ..
    } => {
      *poisoned = true;
      match body.expr(*block_id) {
        togi_hir::Expr::Block { statements, .. } =>
          search_prefix_block(body, statements, target, prefix, poisoned),
        _ => false,
      }
    },
    togi_hir::Statement::Expr(id) | togi_hir::Statement::Return(Some(id)) =>
      search_prefix_expr(body, *id, target, prefix, poisoned),
    _ => {
      *poisoned = true;
      false
    },
  }
}

fn search_prefix_expr(
  body: &Body,
  id: togi_hir::ExprId,
  target: togi_hir::ExprId,
  prefix: &mut Vec<SimpleBinding>,
  poisoned: &mut bool,
) -> bool {
  match body.expr(id) {
    togi_hir::Expr::Block { statements, tail } =>
      search_prefix_block(body, statements, target, prefix, poisoned)
        || tail.is_some_and(|tail_id| search_prefix_expr(body, tail_id, target, prefix, poisoned)),
    togi_hir::Expr::If {
      then_branch,
      else_branch,
      ..
    } => {
      *poisoned = true;
      search_prefix_expr(body, *then_branch, target, prefix, poisoned)
        || else_branch
          .is_some_and(|else_id| search_prefix_expr(body, else_id, target, prefix, poisoned))
    },
    _ => false,
  }
}

/// Lowers every loop invariant of `body` (ADR-0029) into initiation
/// and preservation targets, assuming straight-line simple bindings in
/// the loop prefix and body. Anything else is an
/// `unsupported_reason`, never a panic.
#[allow(
  clippy::too_many_lines,
  reason = "one clause lowering with its initiation and preservation sides"
)]
fn lower_loop_invariant_clauses(lowerer: &mut Lowerer<'_>, body: &Body) -> Vec<VLoopInvariant> {
  let mut clauses: Vec<VLoopInvariant> = Vec::new();
  for invariant in &body.loop_invariants {
    let mut unsupported: Option<String> = None;
    let mut note = |reason: String| {
      if unsupported.is_none() {
        unsupported = Some(reason);
      }
    };
    let predicate = match lowerer.expr(body, invariant.expr) {
      Ok(expr) => Some(expr),
      Err(reason) => {
        note(format!(
          "loop invariant is outside the SMT fragment: {reason}"
        ));
        None
      },
    };
    let guard = match invariant.condition {
      togi_hir::IfCondition::Expr(condition_id) => match lowerer.expr(body, condition_id) {
        Ok(expr) => Some(expr),
        Err(reason) => {
          note(format!("loop guard is outside the SMT fragment: {reason}"));
          None
        },
      },
      togi_hir::IfCondition::Let { .. } => {
        note("`while let` guard is outside the SMT fragment".to_owned());
        None
      },
    };
    let (initiation, initiation_guard) = match (&predicate, loop_prefix(body, invariant.body)) {
      (Some(predicate), Some((prefix, false))) => {
        let mut env: Vec<(String, VExpr)> = Vec::new();
        let mut failed = None;
        for binding in &prefix {
          if let Err(reason) = apply_binding(lowerer, body, &mut env, binding) {
            failed = Some(format!("loop prefix is outside the SMT fragment: {reason}"));
            break;
          }
        }
        failed.map_or_else(
          || {
            (
              Some(apply_env(predicate, &env)),
              guard.as_ref().map(|guard| apply_env(guard, &env)),
            )
          },
          |reason| {
            note(reason);
            (None, None)
          },
        )
      },
      (Some(_), Some((_, true))) => {
        note("loop prefix contains a statement outside the straight-line SMT fragment".to_owned());
        (None, None)
      },
      _ => {
        note("loop statement was not found in the body".to_owned());
        (None, None)
      },
    };
    let preservation = predicate.as_ref().and_then(|predicate| {
      if let togi_hir::Expr::Block {
        statements,
        tail: None,
      } = body.expr(invariant.body)
      {
        let mut env: Vec<(String, VExpr)> = Vec::new();
        let mut failed = None;
        for statement in statements {
          if let Some(binding) = simple_binding(body, statement) {
            // A `let` shadowing a name already substituted in this
            // body, or named by the invariant, binds a fresh variable
            // whose scope ends with the iteration: rebinding the
            // substituted name would claim the outer variable (which
            // the invariant reads at the next iteration) took the
            // shadow's value. Poison preservation instead.
            let shadows_substituted = binding.3
              && (predicate.references(&binding.0)
                || env.iter().any(|(bound, _)| bound == &binding.0));
            if shadows_substituted {
              failed = Some(
                "loop body shadows a substituted variable: preservation is outside the \
                 straight-line SMT fragment"
                  .to_owned(),
              );
              break;
            }
            if let Err(reason) = apply_binding(lowerer, body, &mut env, &binding) {
              failed = Some(format!("loop body is outside the SMT fragment: {reason}"));
              break;
            }
          } else {
            failed = Some(
              "loop body contains a statement outside the straight-line SMT fragment".to_owned(),
            );
            break;
          }
        }
        failed.map_or_else(
          || Some(apply_env(predicate, &env)),
          |reason| {
            note(reason);
            None
          },
        )
      } else {
        note("loop body is outside the SMT fragment".to_owned());
        None
      }
    });
    let assumptions: Vec<VExpr> = body
      .loop_invariants
      .iter()
      .filter(|sibling| sibling.body == invariant.body)
      .filter_map(|sibling| lowerer.expr(body, sibling.expr).ok())
      .collect();
    clauses.push(VLoopInvariant {
      name: Some(invariant.text.clone()),
      invariant: predicate,
      guard,
      initiation,
      initiation_guard,
      preservation,
      assumptions,
      unsupported_reason: unsupported,
    });
  }
  clauses
}
