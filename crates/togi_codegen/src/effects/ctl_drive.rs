use oxc_allocator::ArenaVec;
use oxc_ast::ast::{
  Argument,
  ArrowFunctionBody,
  BindingPattern,
  Expression,
  LogicalOperator,
  Statement,
  UnaryOperator,
  VariableDeclarationKind,
};
use oxc_span::{SPAN, Span};
use togi_hir::{Body, BodySourceMap, ExprId};

use crate::emitter::Emitter;

impl<'a> Emitter<'a> {
  /// `$evidence[req.effect][req.op]`: the handler for a request.
  pub fn ctl_handler_lookup(&self, span: Span, evidence: &str, req: &str) -> Expression<'a> {
    let by_effect = Expression::new_computed_member_expression(
      span,
      self.ident_expr(span, evidence),
      self.member_expr(span, self.ident_expr(span, req), "effect"),
      false,
      &self.builder,
    );
    Expression::new_computed_member_expression(
      span,
      by_effect,
      self.member_expr(span, self.ident_expr(span, req), "op"),
      false,
      &self.builder,
    )
  }

  /// `handler(...req.args, resume)`.
  pub fn ctl_handler_call(
    &self,
    span: Span,
    handler: &str,
    req: &str,
    resume: &str,
  ) -> Expression<'a> {
    let mut arguments = ArenaVec::new_in(&self.builder);
    arguments.push(Argument::new_spread_element(
      span,
      self.member_expr(span, self.ident_expr(span, req), "args"),
      &self.builder,
    ));
    arguments.push(Argument::from(self.ident_expr(span, resume)));
    Expression::new_call_expression(
      span,
      self.ident_expr(span, handler),
      None,
      arguments,
      false,
      &self.builder,
    )
  }

  /// `['Ask', …].includes(req.effect)`.
  pub fn ctl_handled_check(
    &self,
    span: Span,
    handled_names: &[String],
    req: &str,
  ) -> Expression<'a> {
    self.call_expr(
      span,
      self.member_expr(
        span,
        self.ctl_handled_array(span, handled_names),
        "includes",
      ),
      vec![self.member_expr(span, self.ident_expr(span, req), "effect")],
    )
  }

  fn ctl_bool(&self, span: Span, value: bool) -> Expression<'a> {
    Expression::new_boolean_literal(span, value, &self.builder)
  }

  fn ctl_not(&self, span: Span, value: Expression<'a>) -> Expression<'a> {
    Expression::new_unary_expression(span, UnaryOperator::LogicalNot, value, &self.builder)
  }

  /// The handled expression as a generator function value: its body
  /// runs with `evidence` in scope and yields `ctl` requests. An
  /// async trampoline's wrapper is an `async function*`, so a direct
  /// `.await` (or a `yield*` into an async generator) inside the
  /// handled expression is legal.
  pub fn ctl_wrapper_function(
    &mut self,
    span: Span,
    expr: ExprId,
    body: &Body,
    map: &BodySourceMap,
    evidence: &str,
    is_async: bool,
  ) -> Expression<'a> {
    let wrapper_temp = self.fresh_temp();
    let mut wrapper_body: Vec<Statement<'a>> = Vec::new();
    wrapper_body.push(self.declare_temp(span, &wrapper_temp));
    let saved_evidence = self.evidence.clone();
    let saved_gen = self.in_gen;
    self.evidence = Some(evidence.to_owned());
    self.in_gen = true;
    self.push_scope();
    if let Some(scope) = self.scopes.last_mut() {
      scope.js_names.insert(evidence.to_owned());
    }
    self.assign_expr_to(expr, &wrapper_temp, body, map, &mut wrapper_body);
    self.pop_scope();
    self.in_gen = saved_gen;
    self.evidence = saved_evidence;
    wrapper_body.push(Statement::new_return_statement(
      span,
      Some(self.ident_expr(span, &wrapper_temp)),
      &self.builder,
    ));
    Expression::new_function_expression(
      span,
      oxc_ast::ast::FunctionType::FunctionExpression,
      None,
      true,
      is_async,
      false,
      None,
      None,
      self.formal_params(&[], &[], span),
      None,
      Some(self.function_body_boxed(span, wrapper_body)),
      &self.builder,
    )
  }

  /// One `$drive` iteration: dispatch the yielded request to its
  /// handler and return the handler's result (or throw
  /// `{ forward: req }` for an unhandled effect).
  #[allow(
    clippy::too_many_arguments,
    reason = "the trampoline temporaries bundled like the other lowering helpers"
  )]
  fn ctl_drive_loop(
    &self,
    span: Span,
    drive_var: &str,
    evidence: &str,
    handled_names: &[String],
    drive_step: &str,
    drive_req: &str,
    drive_handler: &str,
    drive_used: &str,
    drive_live: &str,
    drive_resume: &str,
    drive_resume_param: &str,
    drive_out: &str,
    is_async: bool,
  ) -> Vec<Statement<'a>> {
    let mut drive_loop: Vec<Statement<'a>> = Vec::new();
    drive_loop.push(self.variable_statement(
      span,
      VariableDeclarationKind::Const,
      drive_req,
      Some(self.member_expr(span, self.ident_expr(span, drive_step), "value")),
    ));
    drive_loop.push(Statement::new_if_statement(
      span,
      self.ctl_not(span, self.ctl_handled_check(span, handled_names, drive_req)),
      self.block_statement(span, vec![Statement::new_throw_statement(
        span,
        {
          let mut properties = ArenaVec::new_in(&self.builder);
          properties.push(self.field_property(span, "forward", self.ident_expr(span, drive_req)));
          Expression::new_object_expression(span, properties, &self.builder)
        },
        &self.builder,
      )]),
      None,
      &self.builder,
    ));
    drive_loop.push(self.variable_statement(
      span,
      VariableDeclarationKind::Const,
      drive_handler,
      Some(self.ctl_handler_lookup(span, evidence, drive_req)),
    ));
    drive_loop.push(self.variable_statement(
      span,
      VariableDeclarationKind::Let,
      drive_used,
      Some(self.ctl_bool(span, false)),
    ));
    drive_loop.push(self.variable_statement(
      span,
      VariableDeclarationKind::Let,
      drive_live,
      Some(self.ctl_bool(span, true)),
    ));
    drive_loop.push(self.variable_statement(
      span,
      VariableDeclarationKind::Const,
      drive_resume,
      Some(self.ctl_resume_arrow(
        span,
        drive_var,
        drive_used,
        drive_live,
        drive_resume_param,
        is_async,
      )),
    ));
    drive_loop.push(self.variable_statement(
      span,
      VariableDeclarationKind::Const,
      drive_out,
      Some(self.ctl_maybe_await(
        span,
        self.ctl_handler_call(span, drive_handler, drive_req, drive_resume),
        is_async,
      )),
    ));
    drive_loop.push(self.assign_to(span, drive_live, self.ctl_bool(span, false)));
    drive_loop.push(Statement::new_return_statement(
      span,
      Some(self.ident_expr(span, drive_out)),
      &self.builder,
    ));
    drive_loop
  }

  /// The trampoline's `$drive` arrow: feeds a resumed value into the
  /// generator and dispatches each yielded request to its handler,
  /// throwing `{ forward: req }` for an unhandled effect (the
  /// enclosing inline loop catches and re-yields it).
  #[allow(
    clippy::too_many_arguments,
    reason = "the trampoline variables bundled like the other lowering helpers"
  )]
  pub fn ctl_drive_arrow(
    &mut self,
    span: Span,
    gen_var: &str,
    drive_var: &str,
    ret_var: Option<&str>,
    evidence: &str,
    handled_names: &[String],
    is_async: bool,
  ) -> Expression<'a> {
    let drive_step = self.fresh_temp();
    let drive_req = self.fresh_temp();
    let drive_handler = self.fresh_temp();
    let drive_used = self.fresh_temp();
    let drive_live = self.fresh_temp();
    let drive_param = self.fresh_temp();
    let drive_resume = self.fresh_temp();
    let drive_resume_param = self.fresh_temp();
    let drive_out = self.fresh_temp();
    let drive_loop = self.ctl_drive_loop(
      span,
      drive_var,
      evidence,
      handled_names,
      &drive_step,
      &drive_req,
      &drive_handler,
      &drive_used,
      &drive_live,
      &drive_resume,
      &drive_resume_param,
      &drive_out,
      is_async,
    );
    let applied = |emitter: &Self, value: Expression<'a>| -> Expression<'a> {
      match ret_var {
        Some(ret_var) => emitter.ctl_maybe_await(
          span,
          emitter.call_expr(span, emitter.ident_expr(span, ret_var), vec![value]),
          is_async,
        ),
        None => value,
      }
    };
    let drive_body: Vec<Statement<'a>> = vec![
      self.variable_statement(
        span,
        VariableDeclarationKind::Let,
        &drive_step,
        Some(self.ctl_next_call(
          span,
          gen_var,
          Some(self.ident_expr(span, &drive_param)),
          is_async,
        )),
      ),
      Statement::new_while_statement(
        span,
        self.ctl_not(
          span,
          self.member_expr(span, self.ident_expr(span, &drive_step), "done"),
        ),
        self.block_statement(span, drive_loop),
        &self.builder,
      ),
      Statement::new_return_statement(
        span,
        Some(applied(
          self,
          self.member_expr(span, self.ident_expr(span, &drive_step), "value"),
        )),
        &self.builder,
      ),
    ];
    Expression::new_arrow_function_expression(
      span,
      is_async,
      None,
      self.formal_params(std::slice::from_ref(&drive_param), &[], span),
      None,
      ArrowFunctionBody::FunctionBody(self.function_body_boxed(span, drive_body)),
      &self.builder,
    )
  }

  /// The trampoline retry loop's `catch` clause: a forwarded
  /// request is yielded back to the enclosing generator and fed
  /// into `$drive` on retry; anything else is rethrown (or, with
  /// no enclosing generator, reported as unhandled).
  fn ctl_catch_clause(
    &mut self,
    span: Span,
    outer_gen: bool,
    feed_var: &str,
    has_feed_var: &str,
  ) -> oxc_allocator::ArenaBox<'a, oxc_ast::ast::CatchClause<'a>> {
    let error_var = self.fresh_temp();
    let bad_var = self.fresh_temp();
    let catch_forward: Vec<Statement<'a>> = if outer_gen {
      vec![
        self.assign_to(
          span,
          feed_var,
          self.yield_expr(
            span,
            false,
            self.member_expr(span, self.ident_expr(span, &error_var), "forward"),
          ),
        ),
        self.assign_to(span, has_feed_var, self.ctl_bool(span, true)),
      ]
    } else {
      vec![
        self.variable_statement(
          span,
          VariableDeclarationKind::Const,
          &bad_var,
          Some(self.member_expr(span, self.ident_expr(span, &error_var), "forward")),
        ),
        self.ctl_unhandled_throw(span, &bad_var),
      ]
    };
    let catch_body: Vec<Statement<'a>> = vec![Statement::new_if_statement(
      span,
      Expression::new_logical_expression(
        span,
        self.ident_expr(span, &error_var),
        LogicalOperator::And,
        self.member_expr(span, self.ident_expr(span, &error_var), "forward"),
        &self.builder,
      ),
      self.block_statement(span, catch_forward),
      Some(
        self.else_statement(span, vec![Statement::new_throw_statement(
          span,
          self.ident_expr(span, &error_var),
          &self.builder,
        )]),
      ),
      &self.builder,
    )];
    let catch_param = oxc_ast::ast::CatchParameter::new(
      span,
      BindingPattern::new_binding_identifier(span, self.ident(&error_var), &self.builder),
      None,
      &self.builder,
    );
    oxc_ast::ast::CatchClause::boxed(
      span,
      Some(catch_param),
      self.block_boxed(span, catch_body),
      &self.builder,
    )
  }

  /// The handled-request branch: look up the handler, call it with
  /// a one-shot `resume`, and retry after a forwarded request is
  /// fed back through `$drive`.
  #[allow(
    clippy::too_many_arguments,
    reason = "the trampoline variables bundled like the other lowering helpers"
  )]
  fn ctl_handled_branch(
    &self,
    span: Span,
    result_var: &str,
    drive_var: &str,
    evidence: &str,
    step_req: &str,
    handler_var: &str,
    used_var: &str,
    live_var: &str,
    resume_var: &str,
    resume_param: &str,
    settled_var: &str,
    feed_var: &str,
    has_feed_var: &str,
    catch_clause: oxc_allocator::ArenaBox<'a, oxc_ast::ast::CatchClause<'a>>,
    is_async: bool,
  ) -> Vec<Statement<'a>> {
    let invoke = Expression::new_conditional_expression(
      span,
      self.ident_expr(span, has_feed_var),
      self.ctl_maybe_await(
        span,
        self.call_expr(span, self.ident_expr(span, drive_var), vec![
          self.ident_expr(span, feed_var),
        ]),
        is_async,
      ),
      self.ctl_maybe_await(
        span,
        self.ctl_handler_call(span, handler_var, step_req, resume_var),
        is_async,
      ),
      &self.builder,
    );
    let try_block: Vec<Statement<'a>> = vec![
      self.assign_to(span, result_var, invoke),
      self.assign_to(span, settled_var, self.ctl_bool(span, true)),
    ];
    let retry_loop: Vec<Statement<'a>> = vec![
      self.variable_statement(
        span,
        VariableDeclarationKind::Let,
        settled_var,
        Some(self.ctl_bool(span, false)),
      ),
      self.declare_temp(span, feed_var),
      self.variable_statement(
        span,
        VariableDeclarationKind::Let,
        has_feed_var,
        Some(self.ctl_bool(span, false)),
      ),
      Statement::new_while_statement(
        span,
        self.ctl_not(span, self.ident_expr(span, settled_var)),
        self.block_statement(span, vec![Statement::new_try_statement(
          span,
          self.block_boxed(span, try_block),
          Some(catch_clause),
          None,
          &self.builder,
        )]),
        &self.builder,
      ),
    ];
    vec![
      self.variable_statement(
        span,
        VariableDeclarationKind::Const,
        handler_var,
        Some(self.ctl_handler_lookup(span, evidence, step_req)),
      ),
      self.variable_statement(
        span,
        VariableDeclarationKind::Let,
        used_var,
        Some(self.ctl_bool(span, false)),
      ),
      self.variable_statement(
        span,
        VariableDeclarationKind::Let,
        live_var,
        Some(self.ctl_bool(span, true)),
      ),
      self.variable_statement(
        span,
        VariableDeclarationKind::Const,
        resume_var,
        Some(self.ctl_resume_arrow(span, drive_var, used_var, live_var, resume_param, is_async)),
      ),
    ]
    .into_iter()
    .chain(retry_loop)
    .chain([
      self.assign_to(span, live_var, self.ctl_bool(span, false)),
      Statement::new_break_statement(SPAN, None, &self.builder),
    ])
    .collect()
  }

  /// The `while (true)` inline loop driving the generator from the
  /// enclosing block: a finished step applies the return clause, an
  /// unhandled request is re-yielded to the enclosing generator (or
  /// throws), and a handled request runs its handler with a
  /// `resume` that re-enters `$drive`, retrying after a forwarded
  /// request is fed back.
  #[allow(
    clippy::too_many_arguments,
    reason = "the trampoline variables bundled like the other lowering helpers"
  )]
  pub fn ctl_inline_loop(
    &mut self,
    span: Span,
    gen_var: &str,
    result_var: &str,
    drive_var: &str,
    step_var: &str,
    evidence: &str,
    handled_names: &[String],
    ret_var: Option<&str>,
    outer_gen: bool,
    is_async: bool,
  ) -> Statement<'a> {
    let step_req = self.fresh_temp();
    let handler_var = self.fresh_temp();
    let used_var = self.fresh_temp();
    let live_var = self.fresh_temp();
    let resume_var = self.fresh_temp();
    let resume_param = self.fresh_temp();
    let fwd_var = self.fresh_temp();
    let settled_var = self.fresh_temp();
    let feed_var = self.fresh_temp();
    let has_feed_var = self.fresh_temp();
    let forward: Vec<Statement<'a>> = if outer_gen {
      vec![
        self.variable_statement(
          span,
          VariableDeclarationKind::Const,
          &fwd_var,
          Some(self.yield_expr(span, false, self.ident_expr(span, &step_req))),
        ),
        self.assign_to(
          span,
          step_var,
          self.ctl_next_call(
            span,
            gen_var,
            Some(self.ident_expr(span, &fwd_var)),
            is_async,
          ),
        ),
      ]
    } else {
      vec![self.ctl_unhandled_throw(span, &step_req)]
    };
    let catch_clause = self.ctl_catch_clause(span, outer_gen, &feed_var, &has_feed_var);
    let handled_branch = self.ctl_handled_branch(
      span,
      result_var,
      drive_var,
      evidence,
      &step_req,
      &handler_var,
      &used_var,
      &live_var,
      &resume_var,
      &resume_param,
      &settled_var,
      &feed_var,
      &has_feed_var,
      catch_clause,
      is_async,
    );
    let inline_loop: Vec<Statement<'a>> = vec![
      Statement::new_if_statement(
        span,
        self.member_expr(span, self.ident_expr(span, step_var), "done"),
        self.block_statement(span, vec![
          {
            let mut value = self.member_expr(span, self.ident_expr(span, step_var), "value");
            if let Some(ret_var) = ret_var {
              value = self.ctl_maybe_await(
                span,
                self.call_expr(span, self.ident_expr(span, ret_var), vec![value]),
                is_async,
              );
            }
            self.assign_to(span, result_var, value)
          },
          Statement::new_break_statement(SPAN, None, &self.builder),
        ]),
        None,
        &self.builder,
      ),
      self.variable_statement(
        span,
        VariableDeclarationKind::Const,
        &step_req,
        Some(self.member_expr(span, self.ident_expr(span, step_var), "value")),
      ),
      Statement::new_if_statement(
        span,
        self.ctl_not(span, self.ctl_handled_check(span, handled_names, &step_req)),
        self.block_statement(span, forward),
        Some(self.else_statement(span, handled_branch)),
        &self.builder,
      ),
    ];
    Statement::new_while_statement(
      span,
      Expression::new_boolean_literal(span, true, &self.builder),
      self.block_statement(span, inline_loop),
      &self.builder,
    )
  }
}
