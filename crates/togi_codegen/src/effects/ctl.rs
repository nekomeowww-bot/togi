use oxc_allocator::ArenaVec;
use oxc_ast::ast::{
  ArrayExpressionElement,
  ArrowFunctionBody,
  BinaryOperator,
  Expression,
  LogicalOperator,
  Statement,
  UnaryOperator,
  VariableDeclarationKind,
};
use oxc_span::Span;
use togi_hir::{
  self,
  Body,
  BodySourceMap,
  CallArg,
  Expr,
  ExprId,
  ForIterable,
  IfCondition,
  JsxTag,
  NeverKind,
  Param,
  Statement as HirStatement,
};

use crate::{
  analysis::expr_contains_await,
  effects::handle::HandleParts,
  emitter::{Emitter, span_of},
  expr::value::ValueTarget,
};

impl<'a> Emitter<'a> {
  /// `['Ask', 'Raise']`: the effect names a `ctl` trampoline handles
  /// (built fresh per loop, ADR-0016).
  pub fn ctl_handled_array(&self, span: Span, names: &[String]) -> Expression<'a> {
    let mut elements = ArenaVec::new_in(&self.builder);
    for name in names {
      elements.push(ArrayExpressionElement::from(
        Expression::new_string_literal(span, self.alloc(name), None, &self.builder),
      ));
    }
    Expression::new_array_expression(span, elements, &self.builder)
  }

  /// `throw new Error('unhandled effect ' + req.effect + '::' + req.op)`.
  pub fn ctl_unhandled_throw(&self, span: Span, req: &str) -> Statement<'a> {
    let effect = self.member_expr(span, self.ident_expr(span, req), "effect");
    let message = Expression::new_binary_expression(
      span,
      Expression::new_binary_expression(
        span,
        Expression::new_string_literal(span, self.alloc("unhandled effect "), None, &self.builder),
        BinaryOperator::Addition,
        effect,
        &self.builder,
      ),
      BinaryOperator::Addition,
      Expression::new_binary_expression(
        span,
        Expression::new_string_literal(span, self.alloc("::"), None, &self.builder),
        BinaryOperator::Addition,
        self.member_expr(span, self.ident_expr(span, req), "op"),
        &self.builder,
      ),
      &self.builder,
    );
    self.throw_statement(span, NeverKind::Panic, Some(message))
  }

  /// `expr`, awaited when the trampoline is async.
  pub fn ctl_maybe_await(
    &self,
    span: Span,
    expr: Expression<'a>,
    is_async: bool,
  ) -> Expression<'a> {
    if is_async {
      Expression::new_await_expression(span, expr, &self.builder)
    } else {
      expr
    }
  }

  /// The one-shot `resume` arrow a trampoline clause call receives:
  /// `(val) => { if (used || !live) throw new Error('togi: resume
  /// called more than once'); used = true; return $drive(val); }`.
  /// In an async trampoline the arrow is `async` and awaits `$drive`.
  pub fn ctl_resume_arrow(
    &self,
    span: Span,
    drive: &str,
    used: &str,
    live: &str,
    val: &str,
    is_async: bool,
  ) -> Expression<'a> {
    let condition = Expression::new_logical_expression(
      span,
      self.ident_expr(span, used),
      LogicalOperator::Or,
      Expression::new_unary_expression(
        span,
        UnaryOperator::LogicalNot,
        self.ident_expr(span, live),
        &self.builder,
      ),
      &self.builder,
    );
    let body = vec![
      Statement::new_if_statement(
        span,
        condition,
        self.block_statement(span, vec![self.throw_statement(
          span,
          NeverKind::Panic,
          Some(Expression::new_string_literal(
            span,
            self.alloc("togi: resume called more than once"),
            None,
            &self.builder,
          )),
        )]),
        None,
        &self.builder,
      ),
      self.assign_to(
        span,
        used,
        Expression::new_boolean_literal(span, true, &self.builder),
      ),
      Statement::new_return_statement(
        span,
        Some(self.ctl_maybe_await(
          span,
          self.call_expr(span, self.ident_expr(span, drive), vec![
            self.ident_expr(span, val),
          ]),
          is_async,
        )),
        &self.builder,
      ),
    ];
    Expression::new_arrow_function_expression(
      span,
      is_async,
      None,
      self.formal_params(&[val.to_owned()], &[], span),
      None,
      ArrowFunctionBody::FunctionBody(self.function_body_boxed(span, body)),
      &self.builder,
    )
  }

  /// `$gen.next(arg?)` for a trampoline generator variable, awaited
  /// when the trampoline drives an async generator.
  pub fn ctl_next_call(
    &self,
    span: Span,
    gen_var: &str,
    arg: Option<Expression<'a>>,
    is_async: bool,
  ) -> Expression<'a> {
    let next = self.member_expr(span, self.ident_expr(span, gen_var), "next");
    let call = self.call_expr(span, next, arg.into_iter().collect());
    self.ctl_maybe_await(span, call, is_async)
  }

  /// Whether the function `callee` names has the native `Async`
  /// effect in its (pruned) type's row.
  fn callee_row_is_async(&self, callee: ExprId) -> bool {
    self
      .expr_types
      .get(&callee.0)
      .and_then(togi_types::Type::effect_row)
      .is_some_and(|row| {
        row
          .effects
          .iter()
          .any(|app| app.is_native() && app.name == "Async")
      })
  }

  /// Whether `id`'s own level (nested closures excluded) calls a
  /// generator function whose row also carries `Async` — an
  /// `async function*` the sync wrapper cannot `yield*` into, even
  /// where the call site carries no syntactic `.await` (the row-only
  /// route to an async trampoline).
  #[allow(
    clippy::too_many_lines,
    reason = "one arm per expression kind, like the other analysis walks"
  )]
  fn expr_calls_async_gen(&self, body: &Body, id: ExprId, depth: usize) -> bool {
    if depth > 512 {
      return false;
    }
    let Some(expr) = body.exprs.get(id.index()) else {
      return false;
    };
    match expr {
      Expr::Call { callee, args, .. } =>
        (self.callee_is_gen(*callee) && self.callee_row_is_async(*callee))
          || self.expr_calls_async_gen(body, *callee, depth + 1)
          || args.iter().any(|arg| match arg {
            CallArg::Positional(value) | CallArg::Spread(value) | CallArg::Named { value, .. } =>
              self.expr_calls_async_gen(body, *value, depth + 1),
          }),
      Expr::Block { statements, tail } =>
        statements
          .iter()
          .any(|stmt| self.stmt_calls_async_gen(body, stmt, depth + 1))
          || tail.is_some_and(|tail| self.expr_calls_async_gen(body, tail, depth + 1)),
      Expr::If {
        condition,
        then_branch,
        else_branch,
      } => {
        let in_condition = match condition {
          IfCondition::Expr(condition) => self.expr_calls_async_gen(body, *condition, depth + 1),
          IfCondition::Let { value, .. } => self.expr_calls_async_gen(body, *value, depth + 1),
        };
        in_condition
          || self.expr_calls_async_gen(body, *then_branch, depth + 1)
          || else_branch.is_some_and(|else_id| self.expr_calls_async_gen(body, else_id, depth + 1))
      },
      Expr::Match { subject, arms } =>
        self.expr_calls_async_gen(body, *subject, depth + 1)
          || arms.iter().any(|arm| {
            arm
              .guard
              .is_some_and(|guard| self.expr_calls_async_gen(body, guard, depth + 1))
              || self.expr_calls_async_gen(body, arm.body, depth + 1)
          }),
      Expr::Unsafe(inner) => self.expr_calls_async_gen(body, *inner, depth + 1),
      Expr::Handle { expr, clauses } =>
        self.expr_calls_async_gen(body, *expr, depth + 1)
          || clauses.iter().any(|clause| {
            let clause_body = match clause {
              togi_hir::HandlerClause::Operation { body, .. }
              | togi_hir::HandlerClause::Return { body, .. } => *body,
            };
            self.expr_calls_async_gen(body, clause_body, depth + 1)
          }),
      Expr::Binary { left, right, .. } | Expr::Pipe { left, right } =>
        self.expr_calls_async_gen(body, *left, depth + 1)
          || self.expr_calls_async_gen(body, *right, depth + 1),
      Expr::Unary { arg, .. }
      | Expr::Try(arg)
      | Expr::Propagate(arg)
      | Expr::Await(arg)
      | Expr::Spread(arg) => self.expr_calls_async_gen(body, *arg, depth + 1),
      Expr::Return(value) =>
        value.is_some_and(|value| self.expr_calls_async_gen(body, value, depth + 1)),
      Expr::Array(elements) | Expr::Tuple(elements) => elements
        .iter()
        .any(|e| self.expr_calls_async_gen(body, *e, depth + 1)),
      Expr::Record { fields } => fields
        .iter()
        .any(|f| self.expr_calls_async_gen(body, f.value(), depth + 1)),
      Expr::Jsx {
        tag,
        attributes,
        children,
      } =>
        matches!(tag, JsxTag::Component(component) if self.expr_calls_async_gen(body, *component, depth + 1))
          || attributes
            .iter()
            .any(|a| self.expr_calls_async_gen(body, a.value(), depth + 1))
          || children
            .iter()
            .any(|e| self.expr_calls_async_gen(body, *e, depth + 1)),
      Expr::Template { exprs, .. } => exprs
        .iter()
        .any(|e| self.expr_calls_async_gen(body, *e, depth + 1)),
      Expr::Range { start, end, .. } =>
        self.expr_calls_async_gen(body, *start, depth + 1)
          || self.expr_calls_async_gen(body, *end, depth + 1),
      Expr::New { callee, args } =>
        self.expr_calls_async_gen(body, *callee, depth + 1)
          || args
            .iter()
            .any(|a| self.expr_calls_async_gen(body, *a, depth + 1)),
      Expr::Index { object, index } =>
        self.expr_calls_async_gen(body, *object, depth + 1)
          || self.expr_calls_async_gen(body, *index, depth + 1),
      Expr::Member { object, .. } => self.expr_calls_async_gen(body, *object, depth + 1),
      Expr::Closure { .. }
      | Expr::Name(_)
      | Expr::Path(_)
      | Expr::StringLiteral(_)
      | Expr::NumberLiteral(_)
      | Expr::BooleanLiteral(_)
      | Expr::Break
      | Expr::Continue
      | Expr::Unsupported { .. } => false,
    }
  }

  fn stmt_calls_async_gen(&self, body: &Body, stmt: &HirStatement, depth: usize) -> bool {
    if depth > 512 {
      return false;
    }
    match stmt {
      HirStatement::Let {
        init, else_block, ..
      } =>
        self.expr_calls_async_gen(body, *init, depth + 1)
          || else_block.is_some_and(|else_id| self.expr_calls_async_gen(body, else_id, depth + 1)),
      HirStatement::Assign { target, value, .. } =>
        self.expr_calls_async_gen(body, *target, depth + 1)
          || self.expr_calls_async_gen(body, *value, depth + 1),
      HirStatement::Expr(expr) => self.expr_calls_async_gen(body, *expr, depth + 1),
      HirStatement::Return(value) =>
        value.is_some_and(|value| self.expr_calls_async_gen(body, value, depth + 1)),
      HirStatement::For {
        iterable,
        body: loop_body,
        ..
      } => {
        let in_iterable = match iterable {
          ForIterable::Expr(iterable) => self.expr_calls_async_gen(body, *iterable, depth + 1),
          ForIterable::Range { start, end, .. } =>
            self.expr_calls_async_gen(body, *start, depth + 1)
              || self.expr_calls_async_gen(body, *end, depth + 1),
        };
        in_iterable || self.expr_calls_async_gen(body, *loop_body, depth + 1)
      },
      HirStatement::While {
        condition,
        body: loop_body,
      } => {
        let in_condition = match condition {
          IfCondition::Expr(condition) => self.expr_calls_async_gen(body, *condition, depth + 1),
          IfCondition::Let { value, .. } => self.expr_calls_async_gen(body, *value, depth + 1),
        };
        in_condition || self.expr_calls_async_gen(body, *loop_body, depth + 1)
      },
      HirStatement::LocalFn { .. }
      | HirStatement::Break
      | HirStatement::Continue
      | HirStatement::Unsupported { .. } => false,
    }
  }

  /// Whether this `ctl` handle needs the async trampoline: the
  /// handled expression awaits at its own level or calls an
  /// `async function*`, or any clause (operation or `return`) awaits
  /// at its own level (its arrow is then `async`). Pure-sync handles
  /// stay synchronous.
  pub fn ctl_handle_is_async(
    &self,
    body: &Body,
    expr: ExprId,
    clauses: &[togi_hir::HandlerClause],
  ) -> bool {
    expr_contains_await(body, expr, 0)
      || self.expr_calls_async_gen(body, expr, 0)
      || clauses.iter().any(|clause| {
        let clause_body = match clause {
          togi_hir::HandlerClause::Operation { body, .. }
          | togi_hir::HandlerClause::Return { body, .. } => *body,
        };
        expr_contains_await(body, clause_body, 0)
      })
  }

  /// A `handle` with `ctl` clauses lowered for `target` (ADR-0016):
  /// the handled expression runs inside a local generator function,
  /// and a local trampoline in the enclosing block drives it.
  /// `resume(val)` re-enters the trampoline (the `$drive` arrow) and
  /// returns the final result; a clause that returns without calling
  /// it aborts the `handle` with its own value. A request for an
  /// effect this handle does not handle is re-yielded to the
  /// enclosing generator when there is one, and throws otherwise.
  /// The drive arrow and inline loop live in `ctl_drive`.
  #[allow(
    clippy::too_many_arguments,
    reason = "the handle parts bundled like the other lowering helpers"
  )]
  #[allow(
    clippy::too_many_lines,
    reason = "the handle parts bundled like the other lowering helpers"
  )]
  pub fn lower_handle_ctl_to(
    &mut self,
    parts: HandleParts<'_>,
    body: &Body,
    map: &BodySourceMap,
    sink: &mut Vec<Statement<'a>>,
    clause_effects: &[(String, String)],
    ctl_effects: &[(String, String)],
    return_clause: Option<&(Vec<Param>, ExprId)>,
  ) {
    let HandleParts {
      id,
      expr,
      clauses,
      target,
    } = parts;
    let span = span_of(map.expr_range(id));
    let outer_evidence = self.evidence.clone();
    let outer_gen = self.in_gen;
    let mut handled_names: Vec<String> = Vec::new();
    for (effect, _) in ctl_effects {
      if !handled_names.contains(effect) {
        handled_names.push(effect.clone());
      }
    }
    let is_async = self.ctl_handle_is_async(body, expr, clauses);
    let object = self.handlers_object(span, clauses, clause_effects, ctl_effects, body, map);
    let return_arrow = return_clause.map(|(params, clause_body)| {
      self.lower_clause_arrow(body, map, span, params, *clause_body, false)
    });
    let new_evidence = self.evidence_name_after(outer_evidence.as_deref());
    let wrapper_fn = self.ctl_wrapper_function(span, expr, body, map, &new_evidence, is_async);
    let gen_var = self.fresh_temp();
    let result_var = self.fresh_temp();
    let drive_var = self.fresh_temp();
    let ret_var = self.fresh_temp();
    let ret_name = return_arrow.is_some().then_some(ret_var.as_str());
    let drive_arrow = self.ctl_drive_arrow(
      span,
      &gen_var,
      &drive_var,
      ret_name,
      &new_evidence,
      &handled_names,
      is_async,
    );
    let mut block: Vec<Statement<'a>> = Vec::new();
    block.push(self.variable_statement(
      span,
      VariableDeclarationKind::Const,
      &new_evidence,
      Some(object),
    ));
    block.push(self.variable_statement(
      span,
      VariableDeclarationKind::Const,
      &gen_var,
      Some(self.call_expr(span, wrapper_fn, Vec::new())),
    ));
    if let Some(return_arrow) = return_arrow {
      block.push(self.variable_statement(
        span,
        VariableDeclarationKind::Const,
        &ret_var,
        Some(return_arrow),
      ));
    }
    block.push(self.variable_statement(
      span,
      VariableDeclarationKind::Const,
      &drive_var,
      Some(drive_arrow),
    ));
    block.push(self.declare_temp(span, &result_var));
    let step_var = self.fresh_temp();
    block.push(self.variable_statement(
      span,
      VariableDeclarationKind::Let,
      &step_var,
      Some(self.ctl_next_call(span, &gen_var, None, is_async)),
    ));
    block.push(self.ctl_inline_loop(
      span,
      &gen_var,
      &result_var,
      &drive_var,
      &step_var,
      &new_evidence,
      &handled_names,
      ret_name,
      outer_gen,
      is_async,
    ));
    match target {
      ValueTarget::Assign(name) => {
        let name = name.clone();
        block.push(self.assign_to(span, &name, self.ident_expr(span, &result_var)));
      },
      ValueTarget::Return => {
        self.emit_return_into(
          span,
          Some(self.ident_expr(span, &result_var)),
          body,
          map,
          &mut block,
        );
      },
      ValueTarget::Discard => {
        block.push(self.expr_statement(span, self.ident_expr(span, &result_var)));
      },
    }
    sink.push(self.block_statement(span, block));
  }
}
