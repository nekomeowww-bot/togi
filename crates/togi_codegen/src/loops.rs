use oxc_allocator::ArenaVec;
use oxc_ast::ast::{
  AssignmentOperator,
  AssignmentTarget,
  BinaryOperator,
  BindingPattern,
  Expression,
  ForStatementInit,
  ForStatementLeft,
  IdentifierReference,
  LogicalOperator,
  SimpleAssignmentTarget,
  Statement,
  UpdateOperator,
  VariableDeclarationKind,
};
use oxc_span::Span;
use togi_hir::{self, Body, BodySourceMap, ExprId, ForIterable, IfCondition, Pattern, PatternId};

use crate::{
  emitter::{Emitter, PatternUseCtx, span_of},
  expr::value::ValueTarget,
};

impl<'a> Emitter<'a> {
  pub fn lower_for_plain_into(
    &mut self,
    pattern: PatternId,
    iterable_expr: ExprId,
    loop_body: ExprId,
    body: &Body,
    map: &BodySourceMap,
    sink: &mut Vec<Statement<'a>>,
  ) {
    let pattern_span = span_of(map.pattern_range(pattern));
    let (name, mutable) = match body.pattern(pattern) {
      Pattern::Bind { name, mutable } | Pattern::Identifier { name, mutable } =>
        (name.clone(), *mutable),
      _ => (String::new(), false),
    };
    let right = self.lower_expr(body, map, iterable_expr, sink);
    let mut body_sink = Vec::new();
    self.push_scope();
    let js = self.bind_here(&name);
    self.emit_block_contents(body, map, loop_body, &mut body_sink, ValueTarget::Discard);
    self.pop_scope();
    let kind = if mutable {
      VariableDeclarationKind::Let
    } else {
      VariableDeclarationKind::Const
    };
    let left = ForStatementLeft::VariableDeclaration(self.variable_declaration_boxed(
      pattern_span,
      kind,
      &js,
      None,
    ));
    sink.push(Statement::new_for_of_statement(
      pattern_span,
      false,
      left,
      right,
      self.block_statement(pattern_span, body_sink),
      &self.builder,
    ));
  }

  pub fn lower_for_into(
    &mut self,
    pattern: PatternId,
    iterable: &ForIterable,
    loop_body: ExprId,
    body: &Body,
    map: &BodySourceMap,
    sink: &mut Vec<Statement<'a>>,
  ) {
    let pattern_span = span_of(map.pattern_range(pattern));
    let plain_bind = match body.pattern(pattern) {
      Pattern::Bind { name, mutable } | Pattern::Identifier { name, mutable }
        if name != "_" && !self.pattern_is_ctor(pattern) =>
        Some((name.clone(), *mutable)),
      _ => None,
    };
    if let Some((name, _mutable)) = plain_bind
      && !Self::body_assigns_to(body, loop_body, &name, 0)
      && let ForIterable::Expr(iterable_expr) = iterable
    {
      self.lower_for_plain_into(pattern, *iterable_expr, loop_body, body, map, sink);
      return;
    }
    let loop_var = self.fresh_temp();
    let right = match iterable {
      ForIterable::Expr(iterable) => Some(self.lower_expr(body, map, *iterable, sink)),
      ForIterable::Range { .. } => None,
    };
    let range_parts = match iterable {
      ForIterable::Range {
        start,
        end,
        inclusive,
      } => {
        let start_expr = self.lower_expr(body, map, *start, sink);
        let end_temp = self.fresh_temp();
        let end_span = span_of(map.expr_range(*end));
        let end_expr = self.lower_expr(body, map, *end, sink);
        sink.push(self.variable_statement(
          end_span,
          VariableDeclarationKind::Const,
          &end_temp,
          Some(end_expr),
        ));
        Some((start_expr, end_temp, *inclusive))
      },
      ForIterable::Expr(_) => None,
    };
    let mut body_sink = Vec::new();
    self.push_scope();
    let saved_decode_temps = std::mem::take(&mut self.decode_temps);
    {
      let mut path = Vec::new();
      self.declare_decode_temps(body, map, pattern, &loop_var, &mut path, &mut body_sink);
    }
    let mut path = Vec::new();
    let saved_use_ctx = self.pattern_use_ctx.replace(PatternUseCtx::Body(loop_body));
    self.emit_pattern_bindings(body, map, pattern, &loop_var, &mut path, &mut body_sink);
    self.pattern_use_ctx = saved_use_ctx;
    self.emit_block_contents(body, map, loop_body, &mut body_sink, ValueTarget::Discard);
    self.decode_temps = saved_decode_temps;
    self.pop_scope();
    let js_body = self.block_statement(pattern_span, body_sink);
    match iterable {
      ForIterable::Expr(_) => {
        let right = right.expect("iterable lowered above");
        let left = ForStatementLeft::VariableDeclaration(self.variable_declaration_boxed(
          pattern_span,
          VariableDeclarationKind::Const,
          &loop_var,
          None,
        ));
        sink.push(Statement::new_for_of_statement(
          pattern_span,
          false,
          left,
          right,
          js_body,
          &self.builder,
        ));
      },
      ForIterable::Range { .. } => {
        let parts = range_parts.expect("bounds lowered above");
        self.lower_for_range(pattern_span, &loop_var, parts, js_body, sink);
      },
    }
  }

  pub fn lower_for_range(
    &self,
    span: Span,
    loop_var: &str,
    parts: (Expression<'a>, String, bool),
    js_body: Statement<'a>,
    sink: &mut Vec<Statement<'a>>,
  ) {
    let (start_expr, end_temp, inclusive) = parts;
    let init = ForStatementInit::VariableDeclaration(self.variable_declaration_boxed(
      span,
      VariableDeclarationKind::Let,
      loop_var,
      Some(start_expr),
    ));
    let test = Expression::new_binary_expression(
      span,
      self.ident_expr(span, loop_var),
      if inclusive {
        BinaryOperator::LessEqualThan
      } else {
        BinaryOperator::LessThan
      },
      self.ident_expr(span, &end_temp),
      &self.builder,
    );
    let update_target = SimpleAssignmentTarget::AssignmentTargetIdentifier(
      IdentifierReference::boxed(span, self.ident(loop_var), &self.builder),
    );
    let update = Expression::new_update_expression(
      span,
      UpdateOperator::Increment,
      false,
      update_target,
      &self.builder,
    );
    sink.push(Statement::new_for_statement(
      span,
      Some(init),
      Some(test),
      Some(update),
      js_body,
      &self.builder,
    ));
  }

  pub fn variable_declaration_boxed(
    &self,
    span: Span,
    kind: VariableDeclarationKind,
    js_name: &str,
    init: Option<Expression<'a>>,
  ) -> oxc_allocator::ArenaBox<'a, oxc_ast::ast::VariableDeclaration<'a>> {
    let binding = BindingPattern::new_binding_identifier(span, self.ident(js_name), &self.builder);
    let mut declarations = ArenaVec::new_in(&self.builder);
    declarations.push(oxc_ast::ast::VariableDeclarator::new(
      span,
      binding,
      None,
      init,
      false,
      &self.builder,
    ));
    oxc_ast::ast::VariableDeclaration::boxed(span, kind, declarations, false, &self.builder)
  }

  pub fn lower_while_into(
    &mut self,
    condition: IfCondition,
    loop_body: ExprId,
    body: &Body,
    map: &BodySourceMap,
    sink: &mut Vec<Statement<'a>>,
  ) {
    let span = match condition {
      IfCondition::Expr(id) => span_of(map.expr_range(id)),
      IfCondition::Let { pattern, .. } => span_of(map.pattern_range(pattern)),
    };
    let mut body_sink = Vec::new();
    match condition {
      IfCondition::Expr(condition) => {
        let test = self.lower_expr(body, map, condition, sink);
        self.push_scope();
        self.emit_block_contents(body, map, loop_body, &mut body_sink, ValueTarget::Discard);
        self.pop_scope();
        sink.push(Statement::new_while_statement(
          span,
          test,
          self.block_statement(span, body_sink),
          &self.builder,
        ));
      },
      IfCondition::Let { pattern, value } => {
        let subject = self.fresh_temp();
        sink.push(self.declare_temp(span, &subject));
        let value_expr = self.lower_expr(body, map, value, sink);
        let assign = Expression::new_assignment_expression(
          span,
          AssignmentOperator::Assign,
          AssignmentTarget::from(SimpleAssignmentTarget::AssignmentTargetIdentifier(
            IdentifierReference::boxed(span, self.ident(&subject), &self.builder),
          )),
          value_expr,
          &self.builder,
        );
        let test = match self.pattern_test(body, map, pattern, &subject, &mut Vec::new(), 0) {
          Some(test) => Expression::new_logical_expression(
            span,
            assign,
            LogicalOperator::And,
            test,
            &self.builder,
          ),
          None => assign,
        };
        self.push_scope();
        let saved_decode_temps = std::mem::take(&mut self.decode_temps);
        {
          let mut path = Vec::new();
          self.declare_decode_temps(body, map, pattern, &subject, &mut path, &mut body_sink);
        }
        let mut path = Vec::new();
        let saved_use_ctx = self.pattern_use_ctx.replace(PatternUseCtx::Body(loop_body));
        self.emit_pattern_bindings(body, map, pattern, &subject, &mut path, &mut body_sink);
        self.pattern_use_ctx = saved_use_ctx;
        self.emit_block_contents(body, map, loop_body, &mut body_sink, ValueTarget::Discard);
        self.decode_temps = saved_decode_temps;
        self.pop_scope();
        sink.push(Statement::new_while_statement(
          span,
          test,
          self.block_statement(span, body_sink),
          &self.builder,
        ));
      },
    }
  }
}
