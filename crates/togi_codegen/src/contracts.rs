use oxc_allocator::ArenaVec;
use oxc_ast::ast::{Argument, Expression, Statement, UnaryOperator, VariableDeclarationKind};
use oxc_span::Span;
use togi_hir::{self, Body, BodySourceMap};

use crate::emitter::{Emitter, span_of};

/// The return-value refinement guards of `body` (ADR-0029).
pub fn return_refinements(body: &Body) -> Vec<togi_hir::RefinementGuard> {
  body
    .refinements
    .iter()
    .filter(|guard| guard.target == togi_hir::RefinementTarget::Return)
    .cloned()
    .collect()
}

impl<'a> Emitter<'a> {
  /// `if (!(test)) { throw new Error("contract violation: …"); }`
  /// for one contract clause (ADR-0029).
  #[allow(
    clippy::format_push_string,
    reason = "assembling one contract-violation message"
  )]
  pub fn contract_check(
    &self,
    span: Span,
    test: Expression<'a>,
    kind: &str,
    clause_name: Option<&str>,
  ) -> Statement<'a> {
    let mut message = format!("contract violation: {kind} in {}", self.contract_fn_name);
    if let Some(name) = clause_name {
      message.push_str(&format!(" ({name})"));
    }
    let mut arguments = ArenaVec::new_in(&self.builder);
    arguments.push(Argument::from(Expression::new_string_literal(
      span,
      self.alloc(&message),
      None,
      &self.builder,
    )));
    let error = Expression::new_new_expression(
      span,
      self.ident_expr(span, "Error"),
      None,
      arguments,
      &self.builder,
    );
    let throw = Statement::new_throw_statement(span, error, &self.builder);
    let negated =
      Expression::new_unary_expression(span, UnaryOperator::LogicalNot, test, &self.builder);
    Statement::new_if_statement(
      span,
      negated,
      self.block_statement(span, vec![throw]),
      None,
      &self.builder,
    )
  }

  /// Emits a return of `argument` into `sink` (ADR-0029): with no
  /// `#[ensures(...)]` clauses this is exactly
  /// [`Self::make_return_statement`]; otherwise the (ADR-0015
  /// normalised) value is bound to a fresh temporary, each ensures
  /// clause is checked in source order with `result` bound to that
  /// temporary, and the temporary is returned.
  pub fn emit_return_into(
    &mut self,
    span: Span,
    argument: Option<Expression<'a>>,
    body: &Body,
    map: &BodySourceMap,
    sink: &mut Vec<Statement<'a>>,
  ) {
    if self.ensures.is_empty() && self.refinement_returns.is_empty() {
      sink.push(self.make_return_statement(span, argument));
      return;
    }
    let value = argument.map_or_else(
      || self.undefined_expr(span),
      |value| self.normalized_return_expr(span, value),
    );
    let temp = self.fresh_temp();
    sink.push(self.variable_statement(span, VariableDeclarationKind::Const, &temp, Some(value)));
    let ensures = self.ensures.clone();
    let refinement_returns = self.refinement_returns.clone();
    self.push_inline_scope();
    if let Some(scope) = self.scopes.last_mut() {
      scope.map.insert("result".to_owned(), temp.clone());
      scope.map.insert("self".to_owned(), temp.clone());
      scope.js_names.insert(temp.clone());
    }
    for clause in &ensures {
      let clause_span = span_of(map.expr_range(clause.expr));
      let test = self.lower_expr(body, map, clause.expr, sink);
      sink.push(self.contract_check(clause_span, test, "ensures", clause.name.as_deref()));
    }
    for guard in &refinement_returns {
      let guard_span = span_of(map.expr_range(guard.expr));
      let test = self.lower_expr(body, map, guard.expr, sink);
      sink.push(self.refinement_check(
        guard_span,
        test,
        &format!("return value in {}", self.contract_fn_name),
      ));
    }
    self.pop_scope();
    sink.push(Statement::new_return_statement(
      span,
      Some(self.ident_expr(span, &temp)),
      &self.builder,
    ));
  }

  /// Emits the `#[requires(...)]` checks (ADR-0029) at a function's
  /// entry, in source order, into `sink`.
  pub fn emit_requires(&mut self, body: &Body, map: &BodySourceMap, sink: &mut Vec<Statement<'a>>) {
    for clause in body.requires.clone() {
      let span = span_of(map.expr_range(clause.expr));
      let test = self.lower_expr(body, map, clause.expr, sink);
      sink.push(self.contract_check(span, test, "requires", clause.name.as_deref()));
    }
  }

  /// Emits the parameter refinement checks (ADR-0029) at a function's
  /// entry, in source order, into `sink`: `self` is bound to the
  /// guarded parameter's JavaScript name.
  pub fn emit_refinement_params(
    &mut self,
    body: &Body,
    map: &BodySourceMap,
    sink: &mut Vec<Statement<'a>>,
  ) {
    for guard in body.refinements.clone() {
      let togi_hir::RefinementTarget::Param(index) = guard.target else {
        continue;
      };
      let Some(param) = body.params.get(index) else {
        continue;
      };
      let span = span_of(map.expr_range(guard.expr));
      let js_name = self.lookup(&param.name);
      self.push_inline_scope();
      if let Some(scope) = self.scopes.last_mut() {
        scope.map.insert("self".to_owned(), js_name.clone());
        scope.js_names.insert(js_name);
      }
      let test = self.lower_expr(body, map, guard.expr, sink);
      self.pop_scope();
      sink.push(self.refinement_check(
        span,
        test,
        &format!("parameter `{}` in {}", param.name, self.contract_fn_name),
      ));
    }
  }

  /// `if (!(test)) { throw new Error("refinement violation: …"); }`
  /// for one refinement predicate (ADR-0029).
  pub fn refinement_check(&self, span: Span, test: Expression<'a>, what: &str) -> Statement<'a> {
    let message = format!("refinement violation: {what}");
    let mut arguments = ArenaVec::new_in(&self.builder);
    arguments.push(Argument::from(Expression::new_string_literal(
      span,
      self.alloc(&message),
      None,
      &self.builder,
    )));
    let error = Expression::new_new_expression(
      span,
      self.ident_expr(span, "Error"),
      None,
      arguments,
      &self.builder,
    );
    let throw = Statement::new_throw_statement(span, error, &self.builder);
    let negated =
      Expression::new_unary_expression(span, UnaryOperator::LogicalNot, test, &self.builder);
    Statement::new_if_statement(
      span,
      negated,
      self.block_statement(span, vec![throw]),
      None,
      &self.builder,
    )
  }
}
