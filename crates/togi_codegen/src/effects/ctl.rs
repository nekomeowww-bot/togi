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
  /// The drive arrow and inline loop live in `ctl_drive`.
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
    let wrapper_fn = self.ctl_wrapper_function(span, expr, body, map, &new_evidence);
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
      Some(self.ctl_next_call(span, &gen_var, None)),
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
