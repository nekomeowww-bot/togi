use super::{
  BTreeSet,
  BinaryOp,
  Body,
  CallArg,
  Checker,
  Expr,
  ExprId,
  ForIterable,
  HandlerClause,
  IfCondition,
  IssueAt,
  Item,
  MAX_DEPTH,
  RecordField,
  Statement,
  TERMINATION_CODE,
  TypeIssue,
  UnaryOp,
  pattern_names,
};

impl Checker<'_> {
  /// Enforces the `#[total]` / `#[decreases(p)]` termination contracts
  /// (ADR-0029) on this body, syntactically and for direct recursion
  /// only: a plain function that calls itself by name anywhere in its
  /// body (outside nested `fn`/closure bodies) must, under
  /// `#[decreases(p)]`, pass `p - …` for `p` at every such call, and a
  /// `#[total]` function with a direct recursive call must declare a
  /// `#[decreases(...)]`. Mutual and indirect recursion and methods
  /// are out of scope for this slice.
  pub(super) fn check_termination(&mut self) {
    let Some(Item::Function(item)) = self.tree.items.get(self.item_id.index()) else {
      return;
    };
    if item.receiver.is_some() || (!item.is_total && item.decreases.is_none()) {
      return;
    }
    let name = item.name.clone();
    let decreases = item.decreases.clone();
    let params: Vec<String> = item.params.iter().map(|param| param.name.clone()).collect();
    let mut calls: Vec<(ExprId, Vec<CallArg>)> = Vec::new();
    {
      let mut bound: BTreeSet<String> = params.iter().cloned().collect();
      walk_statements(
        &self.body,
        &self.body.statements.clone(),
        &mut bound,
        &name,
        &mut calls,
        0,
      );
      if let Some(tail) = self.body.tail {
        walk_expr(&self.body, tail, &bound, &name, &mut calls, 0);
      }
    }
    match decreases {
      None =>
        for (call, _) in calls {
          self.issues.push(TypeIssue::new(
            TERMINATION_CODE,
            format!(
              "`#[total]` function `{name}` calls itself recursively without \
               `#[decreases(...)]`: termination is not shown (add `#[decreases(p)]` \
               and pass a smaller `p` at every recursive call)"
            ),
            IssueAt::Expr(call),
          ));
        },
      Some(text) => {
        let measure = text.trim();
        let Some(index) = params.iter().position(|param| param == measure) else {
          self.issues.push(TypeIssue::new(
            TERMINATION_CODE,
            format!(
              "`#[decreases({measure})]` on `{name}` does not name a parameter: \
               termination requires a measure over a parameter (for example \
               `#[decreases(n)]`)"
            ),
            IssueAt::Item,
          ));
          return;
        };
        for (call, args) in calls {
          if !is_decreased(&self.body, &args, index, measure) {
            self.issues.push(TypeIssue::new(
              TERMINATION_CODE,
              format!(
                "recursive call to `{name}` does not decrease `{measure}` as \
                 required by `#[decreases({measure})]` (termination): pass \
                 `{measure} - …` for `{measure}`"
              ),
              IssueAt::Expr(call),
            ));
          }
        }
      },
    }
  }
}

/// Whether the argument for the parameter at `index` (named `param`)
/// is written as `param - …` with a right side that is not an obvious
/// negative literal.
fn is_decreased(body: &Body, args: &[CallArg], index: usize, param: &str) -> bool {
  let mut positional = 0_usize;
  for arg in args {
    match arg {
      CallArg::Positional(id) => {
        if positional == index {
          return is_smaller(body, *id, param);
        }
        positional += 1;
      },
      CallArg::Named { key, value } =>
        if key == param {
          return is_smaller(body, *value, param);
        },
      // A spread before the measure argument is found hides which
      // value lands in `param`.
      CallArg::Spread(_) => return false,
    }
  }
  false
}

/// Whether `id` is syntactically `param - <expr>` (not a negative
/// literal).
fn is_smaller(body: &Body, id: ExprId, param: &str) -> bool {
  let Some(Expr::Binary {
    op: BinaryOp::Subtract,
    left,
    right,
  }) = body.exprs.get(id.index())
  else {
    return false;
  };
  let Some(Expr::Name(left_name)) = body.exprs.get(left.index()) else {
    return false;
  };
  left_name == param && !is_negative_literal(body, *right)
}

fn is_negative_literal(body: &Body, id: ExprId) -> bool {
  matches!(
    body.exprs.get(id.index()),
    Some(Expr::Unary {
      op: UnaryOp::Negate,
      arg,
    }) if matches!(body.exprs.get(arg.index()), Some(Expr::NumberLiteral(_)))
  )
}

/// Collects direct recursive calls (callee is the bare function name,
/// not shadowed by a binding) in a statement list, mirroring the
/// reference walk's scoping. Nested `fn` bodies are not descended
/// into.
fn walk_statements(
  body: &Body,
  statements: &[Statement],
  bound: &mut BTreeSet<String>,
  name: &str,
  calls: &mut Vec<(ExprId, Vec<CallArg>)>,
  depth: usize,
) {
  if depth > MAX_DEPTH {
    return;
  }
  // Local `fn` names are hoisted over the whole statement list.
  for statement in statements {
    if let Statement::LocalFn { name: local, .. } = statement {
      bound.insert(local.clone());
    }
  }
  for statement in statements {
    match statement {
      Statement::Let {
        pattern,
        init,
        else_block,
        ..
      } => {
        walk_expr(body, *init, bound, name, calls, depth + 1);
        if let Some(else_id) = else_block {
          walk_expr(body, *else_id, bound, name, calls, depth + 1);
        }
        for bound_name in pattern_names(body, *pattern) {
          bound.insert(bound_name);
        }
      },
      Statement::Assign { target, value, .. } => {
        walk_expr(body, *target, bound, name, calls, depth + 1);
        walk_expr(body, *value, bound, name, calls, depth + 1);
      },
      Statement::Expr(id) => walk_expr(body, *id, bound, name, calls, depth + 1),
      Statement::Return(value) =>
        if let Some(id) = value {
          walk_expr(body, *id, bound, name, calls, depth + 1);
        },
      Statement::For {
        pattern,
        iterable,
        body: loop_body,
      } => {
        match iterable {
          ForIterable::Range { start, end, .. } => {
            walk_expr(body, *start, bound, name, calls, depth + 1);
            walk_expr(body, *end, bound, name, calls, depth + 1);
          },
          ForIterable::Expr(id) => walk_expr(body, *id, bound, name, calls, depth + 1),
        }
        let mut inner = bound.clone();
        for bound_name in pattern_names(body, *pattern) {
          inner.insert(bound_name);
        }
        walk_expr(body, *loop_body, &inner, name, calls, depth + 1);
      },
      Statement::While {
        condition,
        body: loop_body,
      } => {
        let mut inner = bound.clone();
        match condition {
          IfCondition::Expr(id) => walk_expr(body, *id, bound, name, calls, depth + 1),
          IfCondition::Let { pattern, value } => {
            walk_expr(body, *value, bound, name, calls, depth + 1);
            for bound_name in pattern_names(body, *pattern) {
              inner.insert(bound_name);
            }
          },
        }
        walk_expr(body, *loop_body, &inner, name, calls, depth + 1);
      },
      // A nested `fn` body (`LocalFn`) is not a direct recursive
      // call of this function.
      Statement::Break
      | Statement::Continue
      | Statement::LocalFn { .. }
      | Statement::Unsupported { .. } => {},
    }
  }
}

#[allow(
  clippy::too_many_lines,
  reason = "one arm per expression kind in the recursive-call walk"
)]
fn walk_expr(
  body: &Body,
  id: ExprId,
  bound: &BTreeSet<String>,
  name: &str,
  calls: &mut Vec<(ExprId, Vec<CallArg>)>,
  depth: usize,
) {
  if depth > MAX_DEPTH {
    return;
  }
  let Some(expr) = body.exprs.get(id.index()) else {
    return;
  };
  match expr {
    Expr::Call { callee, args, .. } => {
      if !bound.contains(name)
        && matches!(body.exprs.get(callee.index()), Some(Expr::Name(callee_name)) if callee_name == name)
      {
        calls.push((id, args.clone()));
      }
      walk_expr(body, *callee, bound, name, calls, depth + 1);
      for arg in args {
        match arg {
          CallArg::Positional(arg_id)
          | CallArg::Spread(arg_id)
          | CallArg::Named { value: arg_id, .. } => {
            walk_expr(body, *arg_id, bound, name, calls, depth + 1);
          },
        }
      }
    },
    Expr::Block { statements, tail } => {
      let mut inner = bound.clone();
      walk_statements(body, statements, &mut inner, name, calls, depth + 1);
      if let Some(tail) = tail {
        walk_expr(body, *tail, &inner, name, calls, depth + 1);
      }
    },
    Expr::If {
      condition,
      then_branch,
      else_branch,
    } => {
      let mut inner = bound.clone();
      match condition {
        IfCondition::Expr(cond) => walk_expr(body, *cond, bound, name, calls, depth + 1),
        IfCondition::Let { pattern, value } => {
          walk_expr(body, *value, bound, name, calls, depth + 1);
          for bound_name in pattern_names(body, *pattern) {
            inner.insert(bound_name);
          }
        },
      }
      walk_expr(body, *then_branch, &inner, name, calls, depth + 1);
      if let Some(else_id) = else_branch {
        walk_expr(body, *else_id, bound, name, calls, depth + 1);
      }
    },
    Expr::Match { subject, arms } => {
      walk_expr(body, *subject, bound, name, calls, depth + 1);
      for arm in arms {
        let mut inner = bound.clone();
        for bound_name in pattern_names(body, arm.pattern) {
          inner.insert(bound_name);
        }
        if let Some(guard) = arm.guard {
          walk_expr(body, guard, &inner, name, calls, depth + 1);
        }
        walk_expr(body, arm.body, &inner, name, calls, depth + 1);
      }
    },
    Expr::Handle { expr, clauses } => {
      walk_expr(body, *expr, bound, name, calls, depth + 1);
      for clause in clauses {
        let (params, clause_body) = match clause {
          HandlerClause::Operation { params, body, .. }
          | HandlerClause::Return { params, body } => (params, *body),
        };
        let mut inner = bound.clone();
        for param in params {
          inner.insert(param.name.clone());
        }
        walk_expr(body, clause_body, &inner, name, calls, depth + 1);
      }
    },
    Expr::Member { object, .. } => walk_expr(body, *object, bound, name, calls, depth + 1),
    Expr::Record { fields } =>
      for field in fields {
        match field {
          RecordField::Field { value, .. } => {
            walk_expr(body, *value, bound, name, calls, depth + 1);
          },
          RecordField::Spread(spread) => {
            walk_expr(body, *spread, bound, name, calls, depth + 1);
          },
        }
      },
    Expr::Jsx {
      tag,
      attributes,
      children,
    } => {
      if let togi_hir::JsxTag::Component(tag_expr) = tag {
        walk_expr(body, *tag_expr, bound, name, calls, depth + 1);
      }
      for attribute in attributes {
        walk_expr(body, attribute.value(), bound, name, calls, depth + 1);
      }
      for child in children {
        walk_expr(body, *child, bound, name, calls, depth + 1);
      }
    },
    Expr::Array(elems) | Expr::Tuple(elems) =>
      for elem in elems {
        walk_expr(body, *elem, bound, name, calls, depth + 1);
      },
    Expr::Template { exprs, .. } =>
      for elem in exprs {
        walk_expr(body, *elem, bound, name, calls, depth + 1);
      },
    Expr::Unary { arg, .. } => walk_expr(body, *arg, bound, name, calls, depth + 1),
    Expr::Binary {
      left: a, right: b, ..
    }
    | Expr::Range {
      start: a, end: b, ..
    }
    | Expr::Index {
      object: a,
      index: b,
    }
    | Expr::Pipe { left: a, right: b } => {
      walk_expr(body, *a, bound, name, calls, depth + 1);
      walk_expr(body, *b, bound, name, calls, depth + 1);
    },
    Expr::New { callee, args } => {
      walk_expr(body, *callee, bound, name, calls, depth + 1);
      for arg in args {
        walk_expr(body, *arg, bound, name, calls, depth + 1);
      }
    },
    Expr::Propagate(inner)
    | Expr::Try(inner)
    | Expr::Await(inner)
    | Expr::Unsafe(inner)
    | Expr::Spread(inner) => walk_expr(body, *inner, bound, name, calls, depth + 1),
    Expr::Return(value) =>
      if let Some(inner) = value {
        walk_expr(body, *inner, bound, name, calls, depth + 1);
      },
    // Nested `fn`/closure bodies are not descended into.
    Expr::Closure { .. }
    | Expr::Name(_)
    | Expr::Path(_)
    | Expr::StringLiteral(_)
    | Expr::NumberLiteral(_)
    | Expr::BooleanLiteral(_)
    | Expr::Break
    | Expr::Continue
    | Expr::Unsupported { .. } => {},
  }
}
