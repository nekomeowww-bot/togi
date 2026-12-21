use super::{
  CallArg,
  Checker,
  Expr,
  ExprId,
  HirTypeId,
  IfCondition,
  IssueAt,
  PatternId,
  RecordField,
  Statement,
  Type,
  expr::JsConversion,
  pattern_names,
};

impl Checker<'_> {
  pub(super) fn process_let_stmt(
    &mut self,
    pattern: PatternId,
    init: ExprId,
    ty: Option<HirTypeId>,
    else_block: Option<ExprId>,
  ) {
    let annotation = ty.map(|ty_id| self.body_type(ty_id, false, IssueAt::BodyType(ty_id)));
    // Taint is decided against the bindings in effect before this
    // `let` (an alias chain reads the previous binding of a name),
    // while the binding indices it marks are those recorded by
    // the `bind_pattern` below.
    let taint = self.unsafe_taint_kind(init);
    if let Some(else_id) = else_block {
      let _ = self.infer(else_id, Some(&Type::never()));
    }
    let subject = match &annotation {
      Some(ann) => {
        self.infer(init, Some(ann));
        ann.clone()
      },
      None => self.infer(init, None),
    };
    let before = self.bindings.len();
    self.bind_pattern(pattern, subject.clone());
    if let Some(kind) = taint {
      let names = pattern_names(&self.body, pattern);
      for (index, (bound, _, _)) in self.bindings.iter().enumerate().skip(before) {
        if names.iter().any(|name| name == bound) {
          self.unsafe_tainted_bindings.insert(index, kind);
        }
      }
    }
    if self.param_patterns.contains(&pattern) {
      self.check_refutable_parameter(pattern, &subject);
    }
  }

  /// The unchecked conversion an initializer derives from, when
  /// it is the `unsafe`-wrapped conversion path (or a closure or
  /// other value built from it inside the `unsafe` block), or a
  /// binding already tainted that way (ADR-0024).
  fn unsafe_taint_kind(&mut self, init: ExprId) -> Option<JsConversion> {
    self.unsafe_taint_in(init, false, 0)
  }

  fn unsafe_taint_any(
    &mut self,
    ids: &[ExprId],
    in_unsafe: bool,
    depth: usize,
  ) -> Option<JsConversion> {
    for id in ids {
      if let Some(kind) = self.unsafe_taint_in(*id, in_unsafe, depth) {
        return Some(kind);
      }
    }
    None
  }

  #[allow(clippy::too_many_lines, reason = "one arm per expression kind")]
  fn unsafe_taint_in(&mut self, id: ExprId, in_unsafe: bool, depth: usize) -> Option<JsConversion> {
    if depth > 256 {
      return None;
    }
    match self.body.exprs.get(id.index())?.clone() {
      Expr::Unsafe(inner) => self.unsafe_taint_in(inner, true, depth + 1),
      Expr::Path(_) => {
        let kind = self.js_conversion_kind(id)?;
        if in_unsafe && kind.is_unchecked() {
          Some(kind)
        } else {
          None
        }
      },
      Expr::Name(name) => self.unsafe_tainted_kind(&name),
      Expr::Closure { body, .. } => self.unsafe_taint_in(body, in_unsafe, depth + 1),
      Expr::Block { statements, tail } => {
        for statement in &statements {
          if let Some(kind) = self.unsafe_taint_in_statement(statement, in_unsafe, depth + 1) {
            return Some(kind);
          }
        }
        tail.and_then(|tail| self.unsafe_taint_in(tail, in_unsafe, depth + 1))
      },
      Expr::Call { callee, args, .. } => {
        if let Some(kind) = self.unsafe_taint_in(callee, in_unsafe, depth + 1) {
          return Some(kind);
        }
        for arg in &args {
          let arg_id = match arg {
            CallArg::Positional(arg_id)
            | CallArg::Named { value: arg_id, .. }
            | CallArg::Spread(arg_id) => *arg_id,
          };
          if let Some(kind) = self.unsafe_taint_in(arg_id, in_unsafe, depth + 1) {
            return Some(kind);
          }
        }
        None
      },
      Expr::Binary { left, right, .. } | Expr::Pipe { left, right } =>
        self.unsafe_taint_any(&[left, right], in_unsafe, depth + 1),
      Expr::Range { start, end, .. } => self.unsafe_taint_any(&[start, end], in_unsafe, depth + 1),
      Expr::Unary { arg, .. }
      | Expr::Spread(arg)
      | Expr::Propagate(arg)
      | Expr::Try(arg)
      | Expr::Await(arg)
      | Expr::Member { object: arg, .. } => self.unsafe_taint_in(arg, in_unsafe, depth + 1),
      Expr::Index { object, index } =>
        self.unsafe_taint_any(&[object, index], in_unsafe, depth + 1),
      Expr::Array(elems) | Expr::Tuple(elems) =>
        self.unsafe_taint_any(&elems, in_unsafe, depth + 1),
      Expr::Record { fields } => {
        for field in &fields {
          let value = match field {
            RecordField::Field { value, .. } => *value,
            RecordField::Spread(spread) => *spread,
          };
          if let Some(kind) = self.unsafe_taint_in(value, in_unsafe, depth + 1) {
            return Some(kind);
          }
        }
        None
      },
      Expr::Template { exprs, .. } => self.unsafe_taint_any(&exprs, in_unsafe, depth + 1),
      Expr::If {
        condition,
        then_branch,
        else_branch,
      } => {
        let in_condition = match condition {
          IfCondition::Expr(cond) => self.unsafe_taint_in(cond, in_unsafe, depth + 1),
          IfCondition::Let { value, .. } => self.unsafe_taint_in(value, in_unsafe, depth + 1),
        };
        in_condition
          .or_else(|| self.unsafe_taint_in(then_branch, in_unsafe, depth + 1))
          .or_else(|| {
            else_branch.and_then(|else_id| self.unsafe_taint_in(else_id, in_unsafe, depth + 1))
          })
      },
      Expr::Match { subject, arms } => {
        if let Some(kind) = self.unsafe_taint_in(subject, in_unsafe, depth + 1) {
          return Some(kind);
        }
        for arm in arms {
          if let Some(guard) = arm.guard
            && let Some(kind) = self.unsafe_taint_in(guard, in_unsafe, depth + 1)
          {
            return Some(kind);
          }
          if let Some(kind) = self.unsafe_taint_in(arm.body, in_unsafe, depth + 1) {
            return Some(kind);
          }
        }
        None
      },
      Expr::Handle { expr, clauses } => {
        if let Some(kind) = self.unsafe_taint_in(expr, in_unsafe, depth + 1) {
          return Some(kind);
        }
        for clause in clauses {
          let body = match clause {
            togi_hir::HandlerClause::Operation { body, .. }
            | togi_hir::HandlerClause::Return { body, .. } => body,
          };
          if let Some(kind) = self.unsafe_taint_in(body, in_unsafe, depth + 1) {
            return Some(kind);
          }
        }
        None
      },
      Expr::New { callee, args } => self
        .unsafe_taint_in(callee, in_unsafe, depth + 1)
        .or_else(|| self.unsafe_taint_any(&args, in_unsafe, depth + 1)),
      Expr::Jsx {
        tag,
        attributes,
        children,
      } => {
        let in_tag = match tag {
          togi_hir::JsxTag::Component(tag_expr) =>
            self.unsafe_taint_in(tag_expr, in_unsafe, depth + 1),
          togi_hir::JsxTag::Intrinsic(_) | togi_hir::JsxTag::Fragment => None,
        };
        if let Some(kind) = in_tag {
          return Some(kind);
        }
        for attribute in attributes {
          if let Some(kind) = self.unsafe_taint_in(attribute.value(), in_unsafe, depth + 1) {
            return Some(kind);
          }
        }
        self.unsafe_taint_any(&children, in_unsafe, depth + 1)
      },
      Expr::Return(value) =>
        value.and_then(|value| self.unsafe_taint_in(value, in_unsafe, depth + 1)),
      _ => None,
    }
  }

  fn unsafe_taint_in_statement(
    &mut self,
    statement: &Statement,
    in_unsafe: bool,
    depth: usize,
  ) -> Option<JsConversion> {
    match statement {
      Statement::Let {
        init, else_block, ..
      } => self
        .unsafe_taint_in(*init, in_unsafe, depth)
        .or_else(|| else_block.and_then(|id| self.unsafe_taint_in(id, in_unsafe, depth))),
      Statement::Assign { target, value, .. } =>
        self.unsafe_taint_any(&[*target, *value], in_unsafe, depth),
      Statement::Expr(id)
      | Statement::Return(Some(id))
      | Statement::LocalFn { definition: id, .. } => self.unsafe_taint_in(*id, in_unsafe, depth),
      Statement::For { iterable, body, .. } => {
        let in_iterable = match iterable {
          togi_hir::ForIterable::Range { start, end, .. } =>
            self.unsafe_taint_any(&[*start, *end], in_unsafe, depth),
          togi_hir::ForIterable::Expr(id) => self.unsafe_taint_in(*id, in_unsafe, depth),
        };
        in_iterable.or_else(|| self.unsafe_taint_in(*body, in_unsafe, depth))
      },
      Statement::While { condition, body } => {
        let in_condition = match condition {
          IfCondition::Expr(id) => self.unsafe_taint_in(*id, in_unsafe, depth),
          IfCondition::Let { value, .. } => self.unsafe_taint_in(*value, in_unsafe, depth),
        };
        in_condition.or_else(|| self.unsafe_taint_in(*body, in_unsafe, depth))
      },
      Statement::Return(None)
      | Statement::Break
      | Statement::Continue
      | Statement::Unsupported { .. } => None,
    }
  }
}
