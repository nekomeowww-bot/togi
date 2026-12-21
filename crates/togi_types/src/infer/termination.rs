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
  /// body (including inside closure bodies, and via a pipe into itself,
  /// where the piped value becomes the first argument) must, under
  /// `#[decreases(p)]`, pass `p - …` for `p` at every such call, and a
  /// `#[total]` function with such a call must declare a
  /// `#[decreases(...)]`. Nested `fn` bodies are not descended into.
  /// Mutual and indirect recursion and methods are out of scope.
  ///
  /// Binding awareness: if the measure name has been rebound at the
  /// call site — by an enclosing `let`/pattern, `for`/`while let`/
  /// `if let`, match-arm or handler binding, closure parameter, local
  /// `fn`, or an assignment to the name — the `x - …` argument no
  /// longer denotes the parameter, so the decrease proof is rejected
  /// conservatively. This holds even when the shadowing binding is
  /// itself `let n = n - 1`: the proof only accepts the parameter
  /// itself, unshadowed, at the call site.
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
    let mut calls: Vec<(ExprId, Vec<CallArg>, BTreeSet<String>)> = Vec::new();
    {
      let mut bound: BTreeSet<String> = params.iter().cloned().collect();
      // Names rebound after the parameters (see the binding note
      // above); starts empty so the parameters themselves are not
      // "shadowed".
      let mut shadowed: BTreeSet<String> = BTreeSet::new();
      walk_statements(
        &self.body,
        &self.body.statements.clone(),
        &mut bound,
        &mut shadowed,
        &name,
        &mut calls,
        0,
      );
      if let Some(tail) = self.body.tail {
        walk_expr(&self.body, tail, &bound, &shadowed, &name, &mut calls, 0);
      }
    }
    match decreases {
      None =>
        for (call, _, _) in calls {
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
        for (call, args, shadowed) in calls {
          if shadowed.contains(measure) || !is_decreased(&self.body, &args, index, measure) {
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
/// is written as `param - …` with an acceptable subtrahend (see
/// [`is_acceptable_subtrahend`]).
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

/// Whether `id` is syntactically `param - <expr>` with an acceptable
/// subtrahend.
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
  left_name == param && is_acceptable_subtrahend(body, *right)
}

/// Whether the subtrahend of `param - …` is syntactically acceptable.
///
/// Choice: reject non-trivial arithmetic forms rather than trying to
/// prove them positive. Only two shapes are acceptable:
///
/// - constant-folded positive literal arithmetic (the existing
///   folder): a bare integer literal (`n - 0`, `n - 0n`), unary `+`
///   over one (`n - +0`, transparent), unary `-` over a foldable
///   literal (`n - -1` rejected, `n - -(0 - 1)` accepted), a negated
///   non-literal (`n - -k`, not foldable, rejected), and a binary
///   `+`/`-`/`*` subtrahend are accepted only when they fold, over
///   integer literals, to a positive value — so `n - (0 - 1)` and
///   `n - (1 - 1)` are rejected while `n - (2 - 1)` is accepted. A
///   literal that is not an integer (a float, an overflowing integer)
///   does not fold and is rejected.
/// - a name, call, or member subtrahend (whose sign this syntactic
///   check cannot see, as before) is accepted.
///
/// Every other composite form is rejected, however it evaluates:
/// an `if`/`match`/block (parenthesized or not) such as
/// `n - (if true { 0 } else { 0 })`, a pipe, an index, a path, a
/// tuple, a template, a closure, and so on all fail here, so a
/// concretely-zero subtrahend hidden inside a composite expression
/// cannot masquerade as a decrease.
fn is_acceptable_subtrahend(body: &Body, id: ExprId) -> bool {
  match body.exprs.get(id.index()) {
    Some(Expr::NumberLiteral(text)) => parse_int_literal(text).is_some_and(|value| value > 0),
    Some(Expr::Unary {
      op: UnaryOp::Plus,
      arg,
    }) => is_acceptable_subtrahend(body, *arg),
    Some(Expr::Unary {
      op: UnaryOp::Negate,
      ..
    }) => constant_value(body, id, 0).is_some_and(|value| value > 0),
    Some(Expr::Binary { .. }) => constant_value(body, id, 0).is_some_and(|value| value > 0),
    Some(Expr::Name(_) | Expr::Call { .. } | Expr::Member { .. }) => true,
    _ => false,
  }
}

/// The constant value of a literal-arithmetic expression (`1`,
/// `-(2 + 3)`, `0x10 - 1`), or `None` when it is not one or overflows.
fn constant_value(body: &Body, id: ExprId, depth: usize) -> Option<i128> {
  if depth > 64 {
    return None;
  }
  match body.exprs.get(id.index())? {
    Expr::NumberLiteral(text) => parse_int_literal(text),
    Expr::Unary {
      op: UnaryOp::Negate,
      arg,
    } => constant_value(body, *arg, depth + 1)?.checked_neg(),
    Expr::Unary {
      op: UnaryOp::Plus,
      arg,
    } => constant_value(body, *arg, depth + 1),
    Expr::Binary { op, left, right } => {
      let left = constant_value(body, *left, depth + 1)?;
      let right = constant_value(body, *right, depth + 1)?;
      match op {
        BinaryOp::Add => left.checked_add(right),
        BinaryOp::Subtract => left.checked_sub(right),
        BinaryOp::Multiply => left.checked_mul(right),
        _ => None,
      }
    },
    _ => None,
  }
}

/// Parses an integer literal as written (`1_000`, `0xFF`, `10n`) into
/// its value; floats and exponents are not constant-folded here.
fn parse_int_literal(text: &str) -> Option<i128> {
  let digits: String = text
    .strip_suffix('n')
    .unwrap_or(text)
    .chars()
    .filter(|ch| *ch != '_')
    .collect();
  let (radix, digits) = [("0x", 16), ("0o", 8), ("0b", 2)]
    .iter()
    .find_map(|&(prefix, radix)| digits.strip_prefix(prefix).map(|rest| (radix, rest)))
    .unwrap_or((10, digits.as_str()));
  i128::from_str_radix(digits, radix).ok()
}

/// Collects direct recursive calls (callee is the bare function name,
/// not shadowed by a binding) in a statement list, mirroring the
/// reference walk's scoping. Nested `fn` bodies are not descended
/// into. `shadowed` mirrors `bound` for bindings introduced after
/// the function parameters: a name in it no longer denotes its
/// parameter (if any) at the current point.
fn walk_statements(
  body: &Body,
  statements: &[Statement],
  bound: &mut BTreeSet<String>,
  shadowed: &mut BTreeSet<String>,
  name: &str,
  calls: &mut Vec<(ExprId, Vec<CallArg>, BTreeSet<String>)>,
  depth: usize,
) {
  if depth > MAX_DEPTH {
    return;
  }
  // Local `fn` names are hoisted over the whole statement list.
  for statement in statements {
    if let Statement::LocalFn { name: local, .. } = statement {
      bound.insert(local.clone());
      shadowed.insert(local.clone());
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
        walk_expr(body, *init, bound, shadowed, name, calls, depth + 1);
        if let Some(else_id) = else_block {
          walk_expr(body, *else_id, bound, shadowed, name, calls, depth + 1);
        }
        for bound_name in pattern_names(body, *pattern) {
          shadowed.insert(bound_name.clone());
          bound.insert(bound_name);
        }
      },
      Statement::Assign { target, value, .. } => {
        walk_expr(body, *target, bound, shadowed, name, calls, depth + 1);
        walk_expr(body, *value, bound, shadowed, name, calls, depth + 1);
        // Assigning to a bare name rebinds its value: afterwards the
        // name no longer holds the parameter's entry value.
        if let Some(Expr::Name(target_name)) = body.exprs.get(target.index()) {
          shadowed.insert(target_name.clone());
        }
      },
      Statement::Expr(id) => walk_expr(body, *id, bound, shadowed, name, calls, depth + 1),
      Statement::Return(value) =>
        if let Some(id) = value {
          walk_expr(body, *id, bound, shadowed, name, calls, depth + 1);
        },
      Statement::For {
        pattern,
        iterable,
        body: loop_body,
      } => {
        match iterable {
          ForIterable::Range { start, end, .. } => {
            walk_expr(body, *start, bound, shadowed, name, calls, depth + 1);
            walk_expr(body, *end, bound, shadowed, name, calls, depth + 1);
          },
          ForIterable::Expr(id) => walk_expr(body, *id, bound, shadowed, name, calls, depth + 1),
        }
        let mut inner = bound.clone();
        let mut inner_shadowed = shadowed.clone();
        for bound_name in pattern_names(body, *pattern) {
          inner_shadowed.insert(bound_name.clone());
          inner.insert(bound_name);
        }
        walk_expr(
          body,
          *loop_body,
          &inner,
          &inner_shadowed,
          name,
          calls,
          depth + 1,
        );
      },
      Statement::While {
        condition,
        body: loop_body,
      } => {
        let mut inner = bound.clone();
        let mut inner_shadowed = shadowed.clone();
        match condition {
          IfCondition::Expr(id) => walk_expr(body, *id, bound, shadowed, name, calls, depth + 1),
          IfCondition::Let { pattern, value } => {
            walk_expr(body, *value, bound, shadowed, name, calls, depth + 1);
            for bound_name in pattern_names(body, *pattern) {
              inner_shadowed.insert(bound_name.clone());
              inner.insert(bound_name);
            }
          },
        }
        walk_expr(
          body,
          *loop_body,
          &inner,
          &inner_shadowed,
          name,
          calls,
          depth + 1,
        );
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
  shadowed: &BTreeSet<String>,
  name: &str,
  calls: &mut Vec<(ExprId, Vec<CallArg>, BTreeSet<String>)>,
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
        calls.push((id, args.clone(), shadowed.clone()));
      }
      walk_expr(body, *callee, bound, shadowed, name, calls, depth + 1);
      for arg in args {
        match arg {
          CallArg::Positional(arg_id)
          | CallArg::Spread(arg_id)
          | CallArg::Named { value: arg_id, .. } => {
            walk_expr(body, *arg_id, bound, shadowed, name, calls, depth + 1);
          },
        }
      }
    },
    Expr::Block { statements, tail } => {
      let mut inner = bound.clone();
      let mut inner_shadowed = shadowed.clone();
      walk_statements(
        body,
        statements,
        &mut inner,
        &mut inner_shadowed,
        name,
        calls,
        depth + 1,
      );
      if let Some(tail) = tail {
        walk_expr(body, *tail, &inner, &inner_shadowed, name, calls, depth + 1);
      }
    },
    Expr::If {
      condition,
      then_branch,
      else_branch,
    } => {
      let mut inner = bound.clone();
      let mut inner_shadowed = shadowed.clone();
      match condition {
        IfCondition::Expr(cond) => walk_expr(body, *cond, bound, shadowed, name, calls, depth + 1),
        IfCondition::Let { pattern, value } => {
          walk_expr(body, *value, bound, shadowed, name, calls, depth + 1);
          for bound_name in pattern_names(body, *pattern) {
            inner_shadowed.insert(bound_name.clone());
            inner.insert(bound_name);
          }
        },
      }
      walk_expr(
        body,
        *then_branch,
        &inner,
        &inner_shadowed,
        name,
        calls,
        depth + 1,
      );
      if let Some(else_id) = else_branch {
        walk_expr(body, *else_id, bound, shadowed, name, calls, depth + 1);
      }
    },
    Expr::Match { subject, arms } => {
      walk_expr(body, *subject, bound, shadowed, name, calls, depth + 1);
      for arm in arms {
        let mut inner = bound.clone();
        let mut inner_shadowed = shadowed.clone();
        for bound_name in pattern_names(body, arm.pattern) {
          inner_shadowed.insert(bound_name.clone());
          inner.insert(bound_name);
        }
        if let Some(guard) = arm.guard {
          walk_expr(body, guard, &inner, &inner_shadowed, name, calls, depth + 1);
        }
        walk_expr(
          body,
          arm.body,
          &inner,
          &inner_shadowed,
          name,
          calls,
          depth + 1,
        );
      }
    },
    Expr::Handle { expr, clauses } => {
      walk_expr(body, *expr, bound, shadowed, name, calls, depth + 1);
      for clause in clauses {
        let (params, clause_body) = match clause {
          HandlerClause::Operation { params, body, .. }
          | HandlerClause::Return { params, body } => (params, *body),
        };
        let mut inner = bound.clone();
        let mut inner_shadowed = shadowed.clone();
        for param in params {
          inner_shadowed.insert(param.name.clone());
          inner.insert(param.name.clone());
        }
        walk_expr(
          body,
          clause_body,
          &inner,
          &inner_shadowed,
          name,
          calls,
          depth + 1,
        );
      }
    },
    Expr::Member { object, .. } =>
      walk_expr(body, *object, bound, shadowed, name, calls, depth + 1),
    Expr::Record { fields } =>
      for field in fields {
        match field {
          RecordField::Field { value, .. } => {
            walk_expr(body, *value, bound, shadowed, name, calls, depth + 1);
          },
          RecordField::Spread(spread) => {
            walk_expr(body, *spread, bound, shadowed, name, calls, depth + 1);
          },
        }
      },
    Expr::Jsx {
      tag,
      attributes,
      children,
    } => {
      if let togi_hir::JsxTag::Component(tag_expr) = tag {
        walk_expr(body, *tag_expr, bound, shadowed, name, calls, depth + 1);
      }
      for attribute in attributes {
        walk_expr(
          body,
          attribute.value(),
          bound,
          shadowed,
          name,
          calls,
          depth + 1,
        );
      }
      for child in children {
        walk_expr(body, *child, bound, shadowed, name, calls, depth + 1);
      }
    },
    Expr::Array(elems) | Expr::Tuple(elems) =>
      for elem in elems {
        walk_expr(body, *elem, bound, shadowed, name, calls, depth + 1);
      },
    Expr::Template { exprs, .. } =>
      for elem in exprs {
        walk_expr(body, *elem, bound, shadowed, name, calls, depth + 1);
      },
    Expr::Unary { arg, .. } => walk_expr(body, *arg, bound, shadowed, name, calls, depth + 1),
    Expr::Binary {
      left: a, right: b, ..
    }
    | Expr::Range {
      start: a, end: b, ..
    }
    | Expr::Index {
      object: a,
      index: b,
    } => {
      walk_expr(body, *a, bound, shadowed, name, calls, depth + 1);
      walk_expr(body, *b, bound, shadowed, name, calls, depth + 1);
    },
    // A pipe into the function itself is a recursive call whose first
    // argument is the piped value: synthesize the effective arguments
    // (the left side, then any written arguments) so the decrease
    // rule sees the call as `f(left, …)`.
    Expr::Pipe { left, right } => {
      walk_expr(body, *left, bound, shadowed, name, calls, depth + 1);
      let unshadowed = !bound.contains(name);
      match body.exprs.get(right.index()) {
        Some(Expr::Name(right_name)) if unshadowed && right_name == name => {
          calls.push((id, vec![CallArg::Positional(*left)], shadowed.clone()));
        },
        Some(Expr::Call { callee, args, .. })
          if unshadowed
            && matches!(body.exprs.get(callee.index()), Some(Expr::Name(callee_name)) if callee_name == name) =>
        {
          let mut effective = vec![CallArg::Positional(*left)];
          effective.extend(args.iter().cloned());
          calls.push((id, effective, shadowed.clone()));
          // Walk the written arguments for nested self-calls without
          // re-registering this call (already recorded, with the pipe
          // argument inserted).
          walk_expr(body, *callee, bound, shadowed, name, calls, depth + 1);
          for arg in args {
            match arg {
              CallArg::Positional(arg_id)
              | CallArg::Spread(arg_id)
              | CallArg::Named { value: arg_id, .. } => {
                walk_expr(body, *arg_id, bound, shadowed, name, calls, depth + 1);
              },
            }
          }
        },
        _ => walk_expr(body, *right, bound, shadowed, name, calls, depth + 1),
      }
    },
    Expr::New { callee, args } => {
      walk_expr(body, *callee, bound, shadowed, name, calls, depth + 1);
      for arg in args {
        walk_expr(body, *arg, bound, shadowed, name, calls, depth + 1);
      }
    },
    Expr::Propagate(inner)
    | Expr::Try(inner)
    | Expr::Await(inner)
    | Expr::Unsafe(inner)
    | Expr::Spread(inner) => walk_expr(body, *inner, bound, shadowed, name, calls, depth + 1),
    Expr::Return(value) =>
      if let Some(inner) = value {
        walk_expr(body, *inner, bound, shadowed, name, calls, depth + 1);
      },
    // A closure body runs (perhaps later) in this function's scope,
    // so a self-call inside it — with its arguments as written there —
    // counts exactly like a direct one. Closure parameters bind in
    // the closure's scope, like any other binder. Nested `fn` bodies
    // (`Statement::LocalFn`) are still not descended into.
    Expr::Closure {
      params,
      body: closure_body,
      ..
    } => {
      let mut inner = bound.clone();
      let mut inner_shadowed = shadowed.clone();
      for param in params {
        inner_shadowed.insert(param.name.clone());
        inner.insert(param.name.clone());
        if let Some(pattern) = param.pattern {
          for bound_name in pattern_names(body, pattern) {
            inner_shadowed.insert(bound_name.clone());
            inner.insert(bound_name);
          }
        }
      }
      walk_expr(
        body,
        *closure_body,
        &inner,
        &inner_shadowed,
        name,
        calls,
        depth + 1,
      );
    },
    Expr::Name(_)
    | Expr::Path(_)
    | Expr::StringLiteral(_)
    | Expr::NumberLiteral(_)
    | Expr::BooleanLiteral(_)
    | Expr::Break
    | Expr::Continue
    | Expr::Unsupported { .. } => {},
  }
}
