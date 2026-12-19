use togi_hir::{Expr, ExprId, Statement};
use togi_types::TypeData;

use super::{Interaction, InteractionKind, ModuleChecker, await_::extern_init_for};

impl ModuleChecker<'_> {
  pub(super) fn collect_interactions(&mut self) {
    let mut found: Vec<Interaction> = Vec::new();
    for index in 0 .. self.contexts.len() {
      self.collect_in_context(index, &mut found);
    }
    self.interactions = found;
  }

  pub(super) fn collect_in_context(&mut self, index: usize, found: &mut Vec<Interaction>) {
    let statements: Vec<Statement> = self.contexts[index].body.statements.clone();
    let tail = self.contexts[index].body.tail;
    let body_ret = self.contexts[index].types.return_type.clone();
    let mut seq_emitted = false;
    for (position, statement) in statements.iter().enumerate() {
      // Early-exit guard at body level: emit the rest of the body
      // as one sequence so shadow tsrs narrows after the guard.
      if let Some(interaction) = self.guard_sequence(
        index,
        statement,
        &statements[position ..],
        tail,
        0,
        body_ret.clone(),
      ) {
        found.push(interaction);
        seq_emitted = true;
        break;
      }
      match statement {
        Statement::Let {
          pattern,
          init,
          else_block,
          ..
        } => {
          self.let_boundary(index, *pattern, *init, found);
          self.walk_expr(index, *init, false, found, 0);
          if let Some(else_block) = else_block {
            self.walk_expr(index, *else_block, false, found, 0);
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
            self.walk_expr(index, *target, true, found, 0);
          } else {
            self.walk_expr(index, *target, false, found, 0);
          }
          self.walk_expr(index, *value, false, found, 0);
        },
        Statement::Expr(expr) => {
          self.walk_expr(index, *expr, false, found, 0);
        },
        Statement::Return(Some(expr)) => {
          self.return_boundary(index, *expr, found);
          self.walk_expr_ret(index, *expr, false, found, 0, body_ret.clone());
        },
        Statement::Return(None)
        | Statement::Break
        | Statement::Continue
        | Statement::Unsupported { .. } => {},
        Statement::LocalFn { definition, .. } => {
          self.walk_expr(index, *definition, false, found, 0);
        },
        Statement::For { iterable, body, .. } => {
          match iterable {
            togi_hir::ForIterable::Expr(expr) => self.walk_expr(index, *expr, false, found, 0),
            togi_hir::ForIterable::Range { start, end, .. } => {
              self.walk_expr(index, *start, false, found, 0);
              self.walk_expr(index, *end, false, found, 0);
            },
          }
          self.walk_expr(index, *body, false, found, 0);
        },
        Statement::While { condition, body } => {
          self.walk_condition(index, *condition, found);
          self.walk_expr(index, *body, false, found, 0);
        },
      }
    }
    if !seq_emitted && let Some(tail) = tail {
      self.return_boundary(index, tail, found);
      self.walk_expr_ret(index, tail, false, found, 0, body_ret);
    }
  }

  pub(super) fn walk_condition(
    &mut self,
    index: usize,
    condition: togi_hir::IfCondition,
    found: &mut Vec<Interaction>,
  ) {
    match condition {
      togi_hir::IfCondition::Expr(expr) => self.walk_expr(index, expr, false, found, 0),
      togi_hir::IfCondition::Let { value, .. } => self.walk_expr(index, value, false, found, 0),
    }
  }

  /// The `let` initializer binding `name` visible from context
  /// `ctx_index` at `use_id`: same-context first, then top-level
  /// contexts (module-level `let`s are separate body items whose
  /// bindings later contexts use as module values).
  pub(super) fn find_init(
    &self,
    ctx_index: usize,
    name: &str,
    use_id: ExprId,
  ) -> Option<(usize, ExprId)> {
    if let Some(init) = extern_init_for(&self.contexts[ctx_index], name, use_id) {
      return Some((ctx_index, init));
    }
    let mut found: Option<(usize, ExprId)> = None;
    for (index, ctx) in self.contexts.iter().enumerate() {
      if index == ctx_index || !ctx.top_level {
        continue;
      }
      if let Some(init) = extern_init_for(ctx, name, use_id) {
        let prefer = index <= ctx_index;
        if found.is_none() || prefer {
          found = Some((index, init));
        }
      }
    }
    found
  }

  /// Whether `id`'s togi type is `Extern` (possibly under one
  /// `.await`): the values a boundary probe can say something about.
  pub(super) fn externish(&self, index: usize, id: ExprId) -> bool {
    let ctx = &self.contexts[index];
    if ctx.expr_type(id).is_some_and(|ty| ty.is_extern()) {
      return true;
    }
    match ctx.body.exprs.get(id.index()) {
      Some(Expr::Await(inner)) => ctx.expr_type(*inner).is_some_and(|ty| {
        ty.is_extern() || matches!(ty.data(), TypeData::Promise(inner) if inner.is_extern())
      }),
      _ => false,
    }
  }
}
