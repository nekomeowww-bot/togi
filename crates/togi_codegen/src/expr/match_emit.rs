use oxc_allocator::ArenaVec;
use oxc_ast::ast::{Expression, Statement, UnaryOperator, VariableDeclarationKind};
use togi_hir::{
  self,
  Body,
  BodySourceMap,
  ConstructorKind,
  Expr,
  ExprId,
  MatchArm,
  Pattern,
  ResolvedPattern,
};

use crate::{
  emitter::{Emitter, PatternUseCtx, span_of},
  expr::{match_expr::MatchCtx, value::ValueTarget},
  patterns::PathSeg,
};

impl<'a> Emitter<'a> {
  /// Emits the match as a `switch` when at least three arms test the
  /// same discriminant (an enum tag, or literals of the subject),
  /// no arm has a guard or an or-pattern, and every other arm is a
  /// single catch-all in last position. Returns whether it emitted.
  #[allow(clippy::too_many_lines, reason = "eligibility scan plus case emission")]
  pub fn emit_match_switch(
    &mut self,
    arms: &[MatchArm],
    ctx: &MatchCtx,
    body: &Body,
    map: &BodySourceMap,
    sink: &mut Vec<Statement<'a>>,
  ) -> bool {
    let span = ctx.span;
    let mut disc: Option<Option<String>> = None;
    let mut cases: Vec<Option<Expression<'a>>> = Vec::with_capacity(arms.len());
    let mut discriminant_arms = 0_usize;
    let mut catch_all_at: Option<usize> = None;
    for (index, arm) in arms.iter().enumerate() {
      if arm.guard.is_some() || self.pattern_contains_or(body, arm.pattern, 0) {
        return false;
      }
      let arm_span = span_of(map.pattern_range(arm.pattern));
      let ctor = match body.pattern(arm.pattern).clone() {
        Pattern::Identifier { .. } | Pattern::PathVariant { .. } => {
          match self.resolved_pattern(arm.pattern).cloned() {
            Some(ResolvedPattern::Constructor(info)) => Some(info),
            _ => None,
          }
        },
        _ => None,
      };
      let case_test: Option<Expression<'a>> = match body.pattern(arm.pattern).clone() {
        Pattern::Literal(literal) => {
          discriminant_arms += 1;
          match &disc {
            None => disc = Some(None),
            Some(Some(_)) => return false,
            Some(None) => {},
          }
          Some(self.literal_expr(arm_span, &literal))
        },
        _ if ctor.is_some() => {
          let info = ctor.expect("checked above");
          match info.target.kind {
            ConstructorKind::Variant if self.subject_is_nominal(arm.pattern) => {
              if !info
                .fields
                .iter()
                .all(|field| self.pattern_bind_only(body, field.pattern, 0))
              {
                return false;
              }
              discriminant_arms += 1;
              let arm_disc = if info.target.fields.is_empty() {
                None
              } else {
                Some(info.target.tag.clone())
              };
              match &disc {
                None => disc = Some(arm_disc),
                Some(existing) if *existing == arm_disc => {},
                Some(_) => return false,
              }
              Some(Expression::new_string_literal(
                arm_span,
                self.alloc(&info.target.name),
                None,
                &self.builder,
              ))
            },
            _ => return false,
          }
        },
        _ => {
          if index + 1 != arms.len()
            || catch_all_at.is_some()
            || self
              .pattern_test(body, map, arm.pattern, ctx.subject_temp, &mut Vec::new(), 0)
              .is_some()
          {
            return false;
          }
          catch_all_at = Some(index);
          None
        },
      };
      cases.push(case_test);
    }
    if discriminant_arms < 3 {
      return false;
    }
    let disc_key = disc.flatten();
    let discriminant = disc_key.as_ref().map_or_else(
      || self.ident_expr(span, ctx.subject_temp),
      |key| self.path_expr(span, ctx.subject_temp, &[PathSeg::Key(key.clone())]),
    );
    let mut switch_cases = ArenaVec::new_in(&self.builder);
    for (arm, case_test) in arms.iter().zip(cases) {
      let arm_span = span_of(map.pattern_range(arm.pattern));
      let mut case_sink = Vec::new();
      self.push_scope();
      let mut path = Vec::new();
      let saved_arm_body = self.pattern_use_ctx.replace(PatternUseCtx::Body(arm.body));
      self.emit_pattern_bindings(
        body,
        map,
        arm.pattern,
        ctx.subject_temp,
        &mut path,
        &mut case_sink,
      );
      self.pattern_use_ctx = saved_arm_body;
      self.emit_arm_body(arm.body, ctx.target.clone(), body, map, &mut case_sink);
      self.pop_scope();
      let returns = matches!(ctx.target, ValueTarget::Return)
        && matches!(case_sink.last(), Some(Statement::ReturnStatement(_)));
      let mut consequent = ArenaVec::new_in(&self.builder);
      consequent.push(self.block_statement(arm_span, case_sink));
      if !returns {
        consequent.push(Statement::new_break_statement(
          arm_span,
          None,
          &self.builder,
        ));
      }
      switch_cases.push(oxc_ast::ast::SwitchCase::new(
        arm_span,
        case_test,
        consequent,
        &self.builder,
      ));
    }
    if catch_all_at.is_none() && !ctx.exhaustive {
      let mut consequent = ArenaVec::new_in(&self.builder);
      consequent.push(self.throw_non_exhaustive(span));
      switch_cases.push(oxc_ast::ast::SwitchCase::new(
        span,
        None,
        consequent,
        &self.builder,
      ));
    }
    sink.push(Statement::new_switch_statement(
      span,
      discriminant,
      switch_cases,
      &self.builder,
    ));
    true
  }

  /// Arms form a plain `if`/`else if`/`else` chain; a foldable guard
  /// (see `guard_bind_paths`) joins its arm's condition, with the
  /// pattern bindings declared inside the arm body after the test.
  pub fn emit_match_chain(
    &mut self,
    arms: &[MatchArm],
    ctx: &MatchCtx,
    body: &Body,
    map: &BodySourceMap,
  ) -> Vec<Statement<'a>> {
    let subject_temp = ctx.subject_temp;
    let target = ctx.target.clone();
    let span = ctx.span;
    let Some(arm) = arms.first() else {
      return if ctx.exhaustive {
        Vec::new()
      } else {
        vec![self.throw_non_exhaustive(span)]
      };
    };
    let test = self.pattern_test(body, map, arm.pattern, subject_temp, &mut Vec::new(), 0);
    let mut hoisted: Vec<Statement<'a>> = Vec::new();
    let guard_expr = self.lower_guard_folded(body, map, arm, subject_temp, &mut hoisted);
    let mut then_sink = Vec::new();
    self.push_scope();
    let mut path = Vec::new();
    let saved_arm_body = self.pattern_use_ctx.replace(PatternUseCtx::Body(arm.body));
    self.emit_pattern_bindings(
      body,
      map,
      arm.pattern,
      subject_temp,
      &mut path,
      &mut then_sink,
    );
    self.pattern_use_ctx = saved_arm_body;
    self.emit_arm_body(arm.body, target, body, map, &mut then_sink);
    self.pop_scope();
    let last_of_exhaustive = ctx.exhaustive && arms.len() == 1;
    let condition = if last_of_exhaustive {
      guard_expr
    } else {
      match (test, guard_expr) {
        (Some(test), Some(guard)) => Some(self.and_all(span, vec![test, guard])),
        (Some(test), None) => Some(test),
        (None, guard) => guard,
      }
    };
    if let Some(condition) = condition {
      let else_sink = self.emit_match_chain(&arms[1 ..], ctx, body, map);
      let alternate = (!else_sink.is_empty()).then(|| self.else_statement(span, else_sink));
      let mut statements = hoisted;
      statements.push(Statement::new_if_statement(
        span,
        condition,
        self.block_statement(span, then_sink),
        alternate,
        &self.builder,
      ));
      statements
    } else {
      let mut statements = hoisted;
      statements.extend(then_sink);
      statements
    }
  }

  /// Arms with guards need the pattern bindings in scope for the guard,
  /// so they emit under a `_matched` flag instead of an else chain:
  /// bindings first, then `if (guard) { body; _matched = true }`.
  pub fn emit_match_flagged(
    &mut self,
    arms: &[MatchArm],
    ctx: &MatchCtx,
    body: &Body,
    map: &BodySourceMap,
    sink: &mut Vec<Statement<'a>>,
  ) {
    let subject_temp = ctx.subject_temp;
    let target = ctx.target.clone();
    let span = ctx.span;
    let matched = self.fresh_temp();
    sink.push(self.variable_statement(
      span,
      VariableDeclarationKind::Let,
      &matched,
      Some(Expression::new_boolean_literal(span, false, &self.builder)),
    ));
    for arm in arms {
      let arm_span = span_of(map.pattern_range(arm.pattern));
      let test = self.pattern_test(body, map, arm.pattern, subject_temp, &mut Vec::new(), 0);
      let mut arm_sink = Vec::new();
      self.push_scope();
      let mut path = Vec::new();
      let saved_arm_body = self.pattern_use_ctx.replace(PatternUseCtx::Body(arm.body));
      self.emit_pattern_bindings(
        body,
        map,
        arm.pattern,
        subject_temp,
        &mut path,
        &mut arm_sink,
      );
      self.pattern_use_ctx = saved_arm_body;
      if let Some(guard) = arm.guard {
        let guard_expr = self.lower_expr(body, map, guard, &mut arm_sink);
        let mut body_sink = Vec::new();
        self.emit_arm_body(arm.body, target.clone(), body, map, &mut body_sink);
        body_sink.push(self.assign_to(
          arm_span,
          &matched,
          Expression::new_boolean_literal(arm_span, true, &self.builder),
        ));
        arm_sink.push(Statement::new_if_statement(
          arm_span,
          guard_expr,
          self.block_statement(arm_span, body_sink),
          None,
          &self.builder,
        ));
      } else {
        self.emit_arm_body(arm.body, target.clone(), body, map, &mut arm_sink);
        arm_sink.push(self.assign_to(
          arm_span,
          &matched,
          Expression::new_boolean_literal(arm_span, true, &self.builder),
        ));
      }
      self.pop_scope();
      let not_matched = Expression::new_unary_expression(
        arm_span,
        UnaryOperator::LogicalNot,
        self.ident_expr(arm_span, &matched),
        &self.builder,
      );
      let condition = match test {
        Some(test) => self.and_all(arm_span, vec![not_matched, test]),
        None => not_matched,
      };
      sink.push(Statement::new_if_statement(
        arm_span,
        condition,
        self.block_statement(arm_span, arm_sink),
        None,
        &self.builder,
      ));
    }
    if !ctx.exhaustive {
      let not_matched = Expression::new_unary_expression(
        span,
        UnaryOperator::LogicalNot,
        self.ident_expr(span, &matched),
        &self.builder,
      );
      sink.push(Statement::new_if_statement(
        span,
        not_matched,
        self.block_statement(span, vec![self.throw_non_exhaustive(span)]),
        None,
        &self.builder,
      ));
    }
  }

  pub fn emit_arm_body(
    &mut self,
    body_id: ExprId,
    target: ValueTarget,
    body: &Body,
    map: &BodySourceMap,
    sink: &mut Vec<Statement<'a>>,
  ) {
    match body.expr(body_id).clone() {
      Expr::Block { .. } => {
        self.push_inline_scope();
        self.emit_block_contents(body, map, body_id, sink, target);
        self.pop_scope();
      },
      _ => self.emit_value_to(body_id, target, body, map, sink),
    }
  }
}
