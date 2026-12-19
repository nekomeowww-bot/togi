use oxc_allocator::ArenaVec;
use oxc_ast::ast::{
  ArrowFunctionBody,
  BinaryOperator,
  Expression,
  LogicalOperator,
  Statement,
  VariableDeclarationKind,
};
use oxc_span::Span;
use togi_hir::{self, Body, BodySourceMap, ExprId, Pattern, PatternId};

use crate::{
  emitter::{Emitter, span_of},
  patterns::PathSeg,
};

impl<'a> Emitter<'a> {
  /// The test for a literal range pattern: `start <= subject` and
  /// `subject < end` (or `<= end` for `..=`).
  pub fn range_pattern_test(
    &self,
    pattern: PatternId,
    body: &Body,
    map: &BodySourceMap,
    base_js: &str,
    path: &[PathSeg],
  ) -> Option<Expression<'a>> {
    let span = span_of(map.pattern_range(pattern));
    let Pattern::Range {
      start,
      end,
      inclusive,
    } = body.pattern(pattern).clone()
    else {
      return None;
    };
    let subject = || self.path_expr(span, base_js, path);
    let mut tests: Vec<Expression<'a>> = Vec::new();
    if let Some(from) = self.range_endpoint_expr(body, span, start) {
      tests.push(Expression::new_binary_expression(
        span,
        subject(),
        BinaryOperator::GreaterEqualThan,
        from,
        &self.builder,
      ));
    }
    if let Some(to) = self.range_endpoint_expr(body, span, end) {
      tests.push(Expression::new_binary_expression(
        span,
        subject(),
        if inclusive {
          BinaryOperator::LessEqualThan
        } else {
          BinaryOperator::LessThan
        },
        to,
        &self.builder,
      ));
    }
    tests.into_iter().reduce(|acc, test| {
      Expression::new_logical_expression(span, acc, LogicalOperator::And, test, &self.builder)
    })
  }

  /// A range pattern's endpoint as a comparison value: literal endpoints
  /// (the parser requires them) become their literals.
  pub fn range_endpoint_expr(
    &self,
    body: &Body,
    span: Span,
    pattern: PatternId,
  ) -> Option<Expression<'a>> {
    match body.pattern(pattern) {
      Pattern::Literal(literal) => Some(self.literal_expr(span, literal)),
      _ => None,
    }
  }

  /// A range as a value (`0..5`, `1..=4`): the inline array-building
  /// expression `Array.from({ length: Math.max(0, end - start) },
  /// (_, i) => start + i)` (with `+ 1` in the length when inclusive)
  /// — pure JavaScript, no runtime helper, so `.map`/`.filter`/`|>`
  /// chain straight off it. The arrow's parameters are fresh
  /// temporaries so a user binding named `i` in `start` is never
  /// shadowed by them.
  #[allow(
    clippy::too_many_arguments,
    reason = "span plus bounds and the lowering context, like the other lower_* helpers"
  )]
  pub fn lower_range_value(
    &mut self,
    span: Span,
    start: ExprId,
    end: ExprId,
    inclusive: bool,
    body: &Body,
    map: &BodySourceMap,
    sink: &mut Vec<Statement<'a>>,
  ) -> Expression<'a> {
    let start_temp = self.fresh_temp();
    let start_value = self.lower_expr(body, map, start, sink);
    sink.push(self.variable_statement(
      span,
      VariableDeclarationKind::Const,
      &start_temp,
      Some(start_value),
    ));
    let end_temp = self.fresh_temp();
    let end_value = self.lower_expr(body, map, end, sink);
    sink.push(self.variable_statement(
      span,
      VariableDeclarationKind::Const,
      &end_temp,
      Some(end_value),
    ));
    let start_expr = self.ident_expr(span, &start_temp);
    let end_expr = self.ident_expr(span, &end_temp);
    let mut length = Expression::new_binary_expression(
      span,
      end_expr,
      BinaryOperator::Subtraction,
      start_expr,
      &self.builder,
    );
    if inclusive {
      length = Expression::new_binary_expression(
        span,
        length,
        BinaryOperator::Addition,
        self.lower_number(span, "1"),
        &self.builder,
      );
    }
    let max_callee = self.member_expr(span, self.ident_expr(span, "Math"), "max");
    let max_call = self.call_expr(span, max_callee, vec![self.lower_number(span, "0"), length]);
    let mut properties = ArenaVec::new_in(&self.builder);
    properties.push(self.field_property(span, "length", max_call));
    let length_object = Expression::new_object_expression(span, properties, &self.builder);
    let element_start = self.ident_expr(span, &start_temp);
    let unused = self.fresh_temp();
    let index = self.fresh_temp();
    let formal = self.formal_params(&[unused, index.clone()], &[], span);
    let element = Expression::new_binary_expression(
      span,
      element_start,
      BinaryOperator::Addition,
      self.ident_expr(span, &index),
      &self.builder,
    );
    let arrow = Expression::new_arrow_function_expression(
      span,
      false,
      None,
      formal,
      None,
      ArrowFunctionBody::from(element),
      &self.builder,
    );
    let from_callee = self.member_expr(span, self.ident_expr(span, "Array"), "from");
    self.call_expr(span, from_callee, vec![length_object, arrow])
  }
}
