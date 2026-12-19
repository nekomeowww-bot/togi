use togi_hir::{Expr, ExprId, JsxTag, Statement};

use super::{Interaction, InteractionKind, ModuleChecker, await_::call_arg_value};

impl ModuleChecker<'_> {
  pub(super) fn walk_expr(
    &mut self,
    index: usize,
    id: ExprId,
    covered: bool,
    found: &mut Vec<Interaction>,
    depth: usize,
  ) {
    if depth > 256 {
      return;
    }
    let root = !covered && self.is_interaction_root(index, id);
    if root {
      found.push(Interaction {
        ctx: index,
        kind: InteractionKind::Expr(id),
      });
    }
    let spine_covered = covered || root;
    let Some(expr) = self.contexts[index].body.exprs.get(id.index()).cloned() else {
      return;
    };
    match expr {
      Expr::Call { callee, args, .. } =>
        self.walk_call(index, spine_covered, callee, &args, found, depth),
      Expr::New { callee, args } =>
        self.walk_new(index, spine_covered, callee, &args, found, depth),
      Expr::Member { object, .. } => self.walk_expr(index, object, spine_covered, found, depth + 1),
      Expr::Index { object, index: at } => {
        self.walk_expr(index, object, spine_covered, found, depth + 1);
        self.walk_expr(index, at, false, found, depth + 1);
      },
      Expr::Await(inner)
      | Expr::Try(inner)
      | Expr::Propagate(inner)
      | Expr::Spread(inner)
      | Expr::Unsafe(inner) => self.walk_expr(index, inner, covered, found, depth + 1),
      Expr::Binary { left, right, .. } => {
        self.walk_expr(index, left, false, found, depth + 1);
        self.walk_expr(index, right, false, found, depth + 1);
      },
      Expr::Unary { arg, .. } => self.walk_expr(index, arg, false, found, depth + 1),
      Expr::Array(elems) | Expr::Tuple(elems) =>
        for elem in &elems {
          self.walk_expr(index, *elem, false, found, depth + 1);
        },
      Expr::Record { fields } =>
        for field in &fields {
          self.walk_expr(index, field.value(), false, found, depth + 1);
        },
      Expr::Template { exprs, .. } =>
        for expr in &exprs {
          self.walk_expr(index, *expr, false, found, depth + 1);
        },
      Expr::If {
        condition,
        then_branch,
        else_branch,
      } => {
        self.walk_condition(index, condition, found);
        self.walk_expr(index, then_branch, false, found, depth + 1);
        if let Some(else_branch) = else_branch {
          self.walk_expr(index, else_branch, false, found, depth + 1);
        }
      },
      Expr::Pipe { left, right } => {
        self.walk_expr(index, left, false, found, depth + 1);
        self.walk_expr(index, right, spine_covered, found, depth + 1);
      },
      Expr::Range { start, end, .. } => {
        self.walk_expr(index, start, false, found, depth + 1);
        self.walk_expr(index, end, false, found, depth + 1);
      },
      Expr::Match { subject, arms } => self.walk_match_arm(index, subject, &arms, found, depth),
      Expr::Closure { body, .. } => {
        self.closure_depth += 1;
        // Propagate `covered`: a closure already emitted inside an
        // enclosing extern call keeps its body covered.
        self.walk_expr(index, body, covered, found, depth + 1);
        self.closure_depth -= 1;
      },
      Expr::Handle { expr, clauses } => self.walk_handle(index, expr, &clauses, found, depth),
      Expr::Jsx { .. } => self.walk_jsx(index, id, spine_covered, found, depth),
      Expr::Block { statements, tail } => {
        self.walk_block(index, &statements, tail, found, depth + 1);
      },
      Expr::Return(Some(inner)) => {
        if self.closure_depth == 0 {
          self.return_boundary(index, inner, found);
        }
        self.walk_expr(index, inner, false, found, depth + 1);
      },
      Expr::Name(_)
      | Expr::Path(_)
      | Expr::StringLiteral(_)
      | Expr::NumberLiteral(_)
      | Expr::BooleanLiteral(_)
      | Expr::Return(None)
      | Expr::Break
      | Expr::Continue
      | Expr::Unsupported { .. } => {},
    }
  }

  pub(super) fn walk_block(
    &mut self,
    index: usize,
    statements: &[Statement],
    tail: Option<ExprId>,
    found: &mut Vec<Interaction>,
    depth: usize,
  ) {
    for statement in statements {
      match statement {
        Statement::Let {
          pattern,
          init,
          else_block,
          ..
        } => {
          self.let_boundary(index, *pattern, *init, found);
          self.walk_expr(index, *init, false, found, depth);
          if let Some(else_block) = else_block {
            self.walk_expr(index, *else_block, false, found, depth);
          }
        },
        Statement::Assign { target, value, .. } => {
          if self.is_extern_member_or_index(index, *target) {
            found.push(Interaction {
              ctx: index,
              kind: InteractionKind::Assign {
                target: *target,
                value: *value,
              },
            });
            self.walk_expr(index, *target, true, found, depth);
          } else {
            self.walk_expr(index, *target, false, found, depth);
          }
          self.walk_expr(index, *value, false, found, depth);
        },
        Statement::Expr(expr) => {
          self.walk_expr(index, *expr, false, found, depth);
        },
        Statement::Return(Some(expr)) => {
          if self.closure_depth == 0 {
            self.return_boundary(index, *expr, found);
          }
          self.walk_expr(index, *expr, false, found, depth);
        },
        Statement::Return(None)
        | Statement::Break
        | Statement::Continue
        | Statement::Unsupported { .. } => {},
        Statement::LocalFn { definition, .. } => {
          self.walk_expr(index, *definition, false, found, depth);
        },
        Statement::For { iterable, body, .. } => {
          match iterable {
            togi_hir::ForIterable::Expr(expr) => self.walk_expr(index, *expr, false, found, depth),
            togi_hir::ForIterable::Range { start, end, .. } => {
              self.walk_expr(index, *start, false, found, depth);
              self.walk_expr(index, *end, false, found, depth);
            },
          }
          self.walk_expr(index, *body, false, found, depth);
        },
        Statement::While { condition, body } => {
          self.walk_condition(index, *condition, found);
          self.walk_expr(index, *body, false, found, depth);
        },
      }
    }
    if let Some(tail) = tail {
      self.walk_expr(index, tail, false, found, depth);
    }
  }

  fn walk_match_arm(
    &mut self,
    index: usize,
    subject: ExprId,
    arms: &[togi_hir::MatchArm],
    found: &mut Vec<Interaction>,
    depth: usize,
  ) {
    self.walk_expr(index, subject, false, found, depth + 1);
    for arm in arms {
      if let Some(guard) = arm.guard {
        self.walk_expr(index, guard, false, found, depth + 1);
      }
      self.walk_expr(index, arm.body, false, found, depth + 1);
    }
  }

  fn walk_handle(
    &mut self,
    index: usize,
    expr: ExprId,
    clauses: &[togi_hir::HandlerClause],
    found: &mut Vec<Interaction>,
    depth: usize,
  ) {
    self.walk_expr(index, expr, false, found, depth + 1);
    for clause in clauses {
      match clause {
        togi_hir::HandlerClause::Operation { body, .. }
        | togi_hir::HandlerClause::Return { body, .. } => {
          self.walk_expr(index, *body, false, found, depth + 1);
        },
      }
    }
  }

  fn walk_jsx(
    &mut self,
    index: usize,
    id: ExprId,
    covered: bool,
    found: &mut Vec<Interaction>,
    depth: usize,
  ) {
    let Some(Expr::Jsx {
      tag,
      attributes,
      children,
    }) = self.contexts[index].body.exprs.get(id.index()).cloned()
    else {
      return;
    };
    let is_shadow = !covered && self.is_shadow_jsx(index, id, &tag);
    if is_shadow {
      found.push(Interaction {
        ctx: index,
        kind: InteractionKind::Jsx(id),
      });
    }
    let child_covered = covered || is_shadow;
    if let JsxTag::Component(tag_expr) = tag {
      self.walk_expr(index, tag_expr, false, found, depth + 1);
    }
    for attribute in &attributes {
      self.walk_expr(index, attribute.value(), false, found, depth + 1);
    }
    for child in &children {
      self.walk_expr(index, *child, child_covered, found, depth + 1);
    }
  }

  fn walk_call(
    &mut self,
    index: usize,
    spine_covered: bool,
    callee: ExprId,
    args: &[togi_hir::CallArg],
    found: &mut Vec<Interaction>,
    depth: usize,
  ) {
    self.param_boundaries(index, callee, args, found);
    self.walk_expr(index, callee, spine_covered, found, depth + 1);
    for arg in args {
      // A closure argument of an already-emitted extern call is
      // emitted as a real arrow inside that call (ADR-0019), so
      // its body must not be re-emitted as a detached interaction
      // (where its parameters would degrade to `any`).
      let arg_covered = spine_covered && self.is_wrapped_closure(index, call_arg_value(arg));
      self.walk_expr(index, call_arg_value(arg), arg_covered, found, depth + 1);
    }
  }

  fn walk_new(
    &mut self,
    index: usize,
    spine_covered: bool,
    callee: ExprId,
    args: &[ExprId],
    found: &mut Vec<Interaction>,
    depth: usize,
  ) {
    self.walk_expr(index, callee, spine_covered, found, depth + 1);
    for arg in args {
      let arg_covered = spine_covered && self.is_wrapped_closure(index, *arg);
      self.walk_expr(index, *arg, arg_covered, found, depth + 1);
    }
  }
}
