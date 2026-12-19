use oxc_allocator::ArenaVec;
use oxc_ast::ast::{
  Argument,
  ArrayExpressionElement,
  ArrowFunctionBody,
  BinaryOperator,
  BindingPattern,
  Expression,
  FunctionType,
  LogicalOperator,
  Statement,
  UnaryOperator,
  VariableDeclarationKind,
};
use oxc_span::{SPAN, Span};
use togi_hir::{self, Body, BodySourceMap, ExprId, NeverKind, Param};

use crate::{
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

  /// The one-shot `resume` arrow a trampoline clause call receives:
  /// `(val) => { if (used || !live) throw new Error('togi: resume
  /// called more than once'); used = true; return $drive(val); }`.
  pub fn ctl_resume_arrow(
    &self,
    span: Span,
    drive: &str,
    used: &str,
    live: &str,
    val: &str,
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
        Some(self.call_expr(span, self.ident_expr(span, drive), vec![
          self.ident_expr(span, val),
        ])),
        &self.builder,
      ),
    ];
    Expression::new_arrow_function_expression(
      span,
      false,
      None,
      self.formal_params(&[val.to_owned()], &[], span),
      None,
      ArrowFunctionBody::FunctionBody(self.function_body_boxed(span, body)),
      &self.builder,
    )
  }

  /// `$gen.next(arg?)` for a trampoline generator variable.
  pub fn ctl_next_call(
    &self,
    span: Span,
    gen_var: &str,
    arg: Option<Expression<'a>>,
  ) -> Expression<'a> {
    let next = self.member_expr(span, self.ident_expr(span, gen_var), "next");
    self.call_expr(span, next, arg.into_iter().collect())
  }

  /// A `handle` with `ctl` clauses lowered for `target` (ADR-0016):
  /// the handled expression runs inside a local generator function,
  /// and a local trampoline in the enclosing block drives it.
  /// `resume(val)` re-enters the trampoline (the `$drive` arrow) and
  /// returns the final result; a clause that returns without calling
  /// it aborts the `handle` with its own value. A request for an
  /// effect this handle does not handle is re-yielded to the
  /// enclosing generator when there is one, and throws otherwise.
  #[allow(
    clippy::too_many_lines,
    reason = "the trampoline block is built in one pass like lower_handle_to"
  )]
  #[allow(
    clippy::too_many_arguments,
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
    let object = self.handlers_object(span, clauses, clause_effects, ctl_effects, body, map);
    let return_arrow = return_clause.map(|(params, clause_body)| {
      self.lower_clause_arrow(body, map, span, params, *clause_body, false)
    });
    let new_evidence = self.evidence_name_after(outer_evidence.as_deref());
    let wrapper_temp = self.fresh_temp();
    let mut wrapper_body: Vec<Statement<'a>> = Vec::new();
    wrapper_body.push(self.declare_temp(span, &wrapper_temp));
    let saved_evidence = self.evidence.clone();
    self.evidence = Some(new_evidence.clone());
    self.in_gen = true;
    self.push_scope();
    if let Some(scope) = self.scopes.last_mut() {
      scope.js_names.insert(new_evidence.clone());
    }
    self.assign_expr_to(expr, &wrapper_temp, body, map, &mut wrapper_body);
    self.pop_scope();
    self.in_gen = outer_gen;
    self.evidence = saved_evidence;
    wrapper_body.push(Statement::new_return_statement(
      span,
      Some(self.ident_expr(span, &wrapper_temp)),
      &self.builder,
    ));
    let wrapper_fn = Expression::new_function_expression(
      span,
      FunctionType::FunctionExpression,
      None,
      true,
      false,
      false,
      None,
      None,
      self.formal_params(&[], &[], span),
      None,
      Some(self.function_body_boxed(span, wrapper_body)),
      &self.builder,
    );
    let gen_var = self.fresh_temp();
    let result_var = self.fresh_temp();
    let drive_var = self.fresh_temp();
    let ret_var = self.fresh_temp();
    let has_return = return_arrow.is_some();
    let handler_lookup = |emitter: &Self, req: &str| -> Expression<'a> {
      let by_effect = Expression::new_computed_member_expression(
        span,
        emitter.ident_expr(span, &new_evidence),
        emitter.member_expr(span, emitter.ident_expr(span, req), "effect"),
        false,
        &emitter.builder,
      );
      Expression::new_computed_member_expression(
        span,
        by_effect,
        emitter.member_expr(span, emitter.ident_expr(span, req), "op"),
        false,
        &emitter.builder,
      )
    };
    let handler_call = |emitter: &Self, handler: &str, req: &str, resume: &str| -> Expression<'a> {
      let mut arguments = ArenaVec::new_in(&emitter.builder);
      arguments.push(Argument::new_spread_element(
        span,
        emitter.member_expr(span, emitter.ident_expr(span, req), "args"),
        &emitter.builder,
      ));
      arguments.push(Argument::from(emitter.ident_expr(span, resume)));
      Expression::new_call_expression(
        span,
        emitter.ident_expr(span, handler),
        None,
        arguments,
        false,
        &emitter.builder,
      )
    };
    let applied = |emitter: &Self, value: Expression<'a>| -> Expression<'a> {
      if has_return {
        emitter.call_expr(span, emitter.ident_expr(span, &ret_var), vec![value])
      } else {
        value
      }
    };
    let handled_check = |emitter: &Self, req: &str| -> Expression<'a> {
      emitter.call_expr(
        span,
        emitter.member_expr(
          span,
          emitter.ctl_handled_array(span, &handled_names),
          "includes",
        ),
        vec![emitter.member_expr(span, emitter.ident_expr(span, req), "effect")],
      )
    };
    let bool_literal =
      |emitter: &Self, value: bool| Expression::new_boolean_literal(span, value, &emitter.builder);
    let negated = |emitter: &Self, value: Expression<'a>| {
      Expression::new_unary_expression(span, UnaryOperator::LogicalNot, value, &emitter.builder)
    };
    let drive_step = self.fresh_temp();
    let drive_req = self.fresh_temp();
    let drive_handler = self.fresh_temp();
    let drive_used = self.fresh_temp();
    let drive_live = self.fresh_temp();
    let drive_param = self.fresh_temp();
    let drive_resume = self.fresh_temp();
    let drive_resume_param = self.fresh_temp();
    let drive_out = self.fresh_temp();
    let mut drive_loop: Vec<Statement<'a>> = Vec::new();
    drive_loop.push(self.variable_statement(
      span,
      VariableDeclarationKind::Const,
      &drive_req,
      Some(self.member_expr(span, self.ident_expr(span, &drive_step), "value")),
    ));
    drive_loop.push(Statement::new_if_statement(
      span,
      negated(self, handled_check(self, &drive_req)),
      self.block_statement(span, vec![Statement::new_throw_statement(
        span,
        {
          let mut properties = ArenaVec::new_in(&self.builder);
          properties.push(self.field_property(span, "forward", self.ident_expr(span, &drive_req)));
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
      &drive_handler,
      Some(handler_lookup(self, &drive_req)),
    ));
    drive_loop.push(self.variable_statement(
      span,
      VariableDeclarationKind::Let,
      &drive_used,
      Some(bool_literal(self, false)),
    ));
    drive_loop.push(self.variable_statement(
      span,
      VariableDeclarationKind::Let,
      &drive_live,
      Some(bool_literal(self, true)),
    ));
    drive_loop.push(self.variable_statement(
      span,
      VariableDeclarationKind::Const,
      &drive_resume,
      Some(self.ctl_resume_arrow(
        span,
        &drive_var,
        &drive_used,
        &drive_live,
        &drive_resume_param,
      )),
    ));
    drive_loop.push(self.variable_statement(
      span,
      VariableDeclarationKind::Const,
      &drive_out,
      Some(handler_call(
        self,
        &drive_handler,
        &drive_req,
        &drive_resume,
      )),
    ));
    drive_loop.push(self.assign_to(span, &drive_live, bool_literal(self, false)));
    drive_loop.push(Statement::new_return_statement(
      span,
      Some(self.ident_expr(span, &drive_out)),
      &self.builder,
    ));
    let drive_body: Vec<Statement<'a>> = vec![
      self.variable_statement(
        span,
        VariableDeclarationKind::Let,
        &drive_step,
        Some(self.ctl_next_call(span, &gen_var, Some(self.ident_expr(span, &drive_param)))),
      ),
      Statement::new_while_statement(
        span,
        negated(
          self,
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
    let drive_arrow = Expression::new_arrow_function_expression(
      span,
      false,
      None,
      self.formal_params(std::slice::from_ref(&drive_param), &[], span),
      None,
      ArrowFunctionBody::FunctionBody(self.function_body_boxed(span, drive_body)),
      &self.builder,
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
    let error_var = self.fresh_temp();
    let bad_var = self.fresh_temp();
    block.push(self.variable_statement(
      span,
      VariableDeclarationKind::Let,
      &step_var,
      Some(self.ctl_next_call(span, &gen_var, None)),
    ));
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
          &step_var,
          self.ctl_next_call(span, &gen_var, Some(self.ident_expr(span, &fwd_var))),
        ),
      ]
    } else {
      vec![self.ctl_unhandled_throw(span, &step_req)]
    };
    let catch_forward: Vec<Statement<'a>> = if outer_gen {
      vec![
        self.assign_to(
          span,
          &feed_var,
          self.yield_expr(
            span,
            false,
            self.member_expr(span, self.ident_expr(span, &error_var), "forward"),
          ),
        ),
        self.assign_to(span, &has_feed_var, bool_literal(self, true)),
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
    let catch_clause = oxc_ast::ast::CatchClause::boxed(
      span,
      Some(catch_param),
      self.block_boxed(span, catch_body),
      &self.builder,
    );
    let invoke = Expression::new_conditional_expression(
      span,
      self.ident_expr(span, &has_feed_var),
      self.call_expr(span, self.ident_expr(span, &drive_var), vec![
        self.ident_expr(span, &feed_var),
      ]),
      handler_call(self, &handler_var, &step_req, &resume_var),
      &self.builder,
    );
    let try_block: Vec<Statement<'a>> = vec![
      self.assign_to(span, &result_var, invoke),
      self.assign_to(span, &settled_var, bool_literal(self, true)),
    ];
    let retry_loop: Vec<Statement<'a>> = vec![
      self.variable_statement(
        span,
        VariableDeclarationKind::Let,
        &settled_var,
        Some(bool_literal(self, false)),
      ),
      self.declare_temp(span, &feed_var),
      self.variable_statement(
        span,
        VariableDeclarationKind::Let,
        &has_feed_var,
        Some(bool_literal(self, false)),
      ),
      Statement::new_while_statement(
        span,
        negated(self, self.ident_expr(span, &settled_var)),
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
    let handled_branch: Vec<Statement<'a>> = vec![
      self.variable_statement(
        span,
        VariableDeclarationKind::Const,
        &handler_var,
        Some(handler_lookup(self, &step_req)),
      ),
      self.variable_statement(
        span,
        VariableDeclarationKind::Let,
        &used_var,
        Some(bool_literal(self, false)),
      ),
      self.variable_statement(
        span,
        VariableDeclarationKind::Let,
        &live_var,
        Some(bool_literal(self, true)),
      ),
      self.variable_statement(
        span,
        VariableDeclarationKind::Const,
        &resume_var,
        Some(self.ctl_resume_arrow(span, &drive_var, &used_var, &live_var, &resume_param)),
      ),
    ]
    .into_iter()
    .chain(retry_loop)
    .chain([
      self.assign_to(span, &live_var, bool_literal(self, false)),
      Statement::new_break_statement(SPAN, None, &self.builder),
    ])
    .collect();
    let inline_loop: Vec<Statement<'a>> = vec![
      Statement::new_if_statement(
        span,
        self.member_expr(span, self.ident_expr(span, &step_var), "done"),
        self.block_statement(span, vec![
          self.assign_to(
            span,
            &result_var,
            applied(
              self,
              self.member_expr(span, self.ident_expr(span, &step_var), "value"),
            ),
          ),
          Statement::new_break_statement(SPAN, None, &self.builder),
        ]),
        None,
        &self.builder,
      ),
      self.variable_statement(
        span,
        VariableDeclarationKind::Const,
        &step_req,
        Some(self.member_expr(span, self.ident_expr(span, &step_var), "value")),
      ),
      Statement::new_if_statement(
        span,
        negated(self, handled_check(self, &step_req)),
        self.block_statement(span, forward),
        Some(self.else_statement(span, handled_branch)),
        &self.builder,
      ),
    ];
    block.push(Statement::new_while_statement(
      span,
      Expression::new_boolean_literal(span, true, &self.builder),
      self.block_statement(span, inline_loop),
      &self.builder,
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
