use oxc_allocator::ArenaVec;
use oxc_ast::ast::{
  Argument,
  BinaryOperator,
  Expression,
  IdentifierName,
  LogicalOperator,
  UnaryOperator,
};
use oxc_span::Span;
use togi_hir::{
  self,
  Body,
  BodySourceMap,
  ConstructorKind,
  NumberConstant,
  Pattern,
  PatternId,
  ResolvedPattern,
};

use crate::{
  emitter::{Emitter, is_valid_ident, span_of},
  patterns::PathSeg,
};

impl<'a> Emitter<'a> {
  pub fn path_expr(&self, span: Span, base_js: &str, path: &[PathSeg]) -> Expression<'a> {
    let mut expr = self.ident_expr(span, base_js);
    for (position, seg) in path.iter().enumerate() {
      expr = match seg {
        PathSeg::Key(key) if is_valid_ident(key) => {
          let property = IdentifierName::new(span, self.ident(key), &self.builder);
          Expression::new_static_member_expression(span, expr, property, false, &self.builder)
        },
        PathSeg::Key(key) => Expression::new_computed_member_expression(
          span,
          expr,
          Expression::new_string_literal(span, self.alloc(key), None, &self.builder),
          false,
          &self.builder,
        ),
        PathSeg::Index(index) => Expression::new_computed_member_expression(
          span,
          expr,
          self.lower_number(span, &index.to_string()),
          false,
          &self.builder,
        ),
        PathSeg::IndexFromEnd(offset) => {
          let prefix = self.path_expr(span, base_js, &path[.. position]);
          let length = self.length_of(span, prefix);
          let index = Expression::new_binary_expression(
            span,
            length,
            BinaryOperator::Subtraction,
            self.lower_number(span, &offset.to_string()),
            &self.builder,
          );
          Expression::new_computed_member_expression(span, expr, index, false, &self.builder)
        },
        PathSeg::Slice { start, trailing } => {
          let property = IdentifierName::new(span, self.ident("slice"), &self.builder);
          let callee =
            Expression::new_static_member_expression(span, expr, property, false, &self.builder);
          let mut arguments = ArenaVec::new_in(&self.builder);
          arguments.push(Argument::from(self.lower_number(span, &start.to_string())));
          if *trailing > 0 {
            arguments.push(Argument::from(Expression::new_unary_expression(
              span,
              UnaryOperator::UnaryNegation,
              self.lower_number(span, &trailing.to_string()),
              &self.builder,
            )));
          }
          Expression::new_call_expression(span, callee, None, arguments, false, &self.builder)
        },
        PathSeg::DecodeOption(payload_ty) => {
          let key = Self::decode_key(base_js, &path[..= position]);
          self.decode_temps.get(&key).cloned().map_or_else(
            || {
              let prefix: Vec<PathSeg> = path[.. position].to_vec();
              self.decode_option_expr(span, payload_ty, || self.path_expr(span, base_js, &prefix))
            },
            |temp| self.ident_expr(span, &temp),
          )
        },
      };
    }
    expr
  }

  pub fn length_of(&self, span: Span, expr: Expression<'a>) -> Expression<'a> {
    let property = IdentifierName::new(span, self.ident("length"), &self.builder);
    Expression::new_static_member_expression(span, expr, property, false, &self.builder)
  }

  /// The checked subject type of `pattern` (from `togi_types`), if
  /// recorded. Type-directed tests read it to drop checks the type
  /// already guarantees; an opaque subject (`Unknown`/`Extern`, a
  /// type parameter, a union, or no recorded type) keeps today's
  /// defensive checks.
  pub fn pattern_subject_type(&self, pattern: PatternId) -> Option<togi_types::Type> {
    self.pattern_types.get(&pattern.0).cloned()
  }

  /// Whether the checked type of `pattern` is a user-declared
  /// nominal type (a `struct`/enum declaration — not the core
  /// `Option`/`Result`), so its values are known non-null objects or
  /// variant strings and only a tag distinguishes them.
  pub fn subject_is_nominal(&self, pattern: PatternId) -> bool {
    self
      .pattern_subject_type(pattern)
      .is_some_and(|ty| ty.nominal_decl().is_some_and(|decl| decl.module != "core"))
  }

  /// Whether field paths under `pattern` need no null check: the
  /// checked type is a nominal declaration or a closed record.
  /// (An open record — a parameter annotation such as
  /// `{ name: String }` — still checks, so `let { name } = undefined`
  /// falls through its `else` instead of throwing.)
  pub fn subject_field_paths_known(&self, pattern: PatternId) -> bool {
    self
      .pattern_subject_type(pattern)
      .is_some_and(|ty| match ty.data() {
        togi_types::TypeData::Record { tail, .. } => {
          matches!(tail, togi_types::RowTail::Closed)
        },
        togi_types::TypeData::Nominal { decl, .. } => decl.module != "core",
        _ => false,
      })
  }

  #[allow(
    clippy::too_many_lines,
    reason = "one arm per constructor kind, type-directed tests"
  )]
  pub fn variant_pattern_test(
    &mut self,
    pattern: PatternId,
    body: &Body,
    map: &BodySourceMap,
    base_js: &str,
    path: &mut Vec<PathSeg>,
    depth: usize,
  ) -> Option<Expression<'a>> {
    let span = span_of(map.pattern_range(pattern));
    let Some(ResolvedPattern::Constructor(info)) = self.resolved_pattern(pattern).cloned() else {
      return None;
    };
    let info = &info;
    let mut tests: Vec<Expression<'a>> = Vec::new();
    match info.target.kind {
      ConstructorKind::Variant =>
        if info.target.fields.is_empty() {
          tests.push(Expression::new_binary_expression(
            span,
            self.path_expr(span, base_js, path),
            BinaryOperator::StrictEquality,
            Expression::new_string_literal(
              span,
              self.alloc(&info.target.name),
              None,
              &self.builder,
            ),
            &self.builder,
          ));
        } else {
          if !self.subject_is_nominal(pattern) {
            tests.push(self.typeof_is(span, self.path_expr(span, base_js, path), "object"));
            tests.push(self.not_null(span, self.path_expr(span, base_js, path)));
          }
          path.push(PathSeg::Key(info.target.tag.clone()));
          tests.push(Expression::new_binary_expression(
            span,
            self.path_expr(span, base_js, path),
            BinaryOperator::StrictEquality,
            Expression::new_string_literal(
              span,
              self.alloc(&info.target.name),
              None,
              &self.builder,
            ),
            &self.builder,
          ));
          path.pop();
        },
      ConstructorKind::Some => {
        let is_option = self
          .pattern_subject_type(pattern)
          .is_some_and(|ty| ty.option_inner().is_some());
        if is_option {
          tests.push(Expression::new_binary_expression(
            span,
            self.path_expr(span, base_js, path),
            BinaryOperator::StrictInequality,
            self.undefined_expr(span),
            &self.builder,
          ));
        } else {
          tests.push(self.not_null(span, self.path_expr(span, base_js, path)));
        }
      },
      ConstructorKind::None => {
        let is_option = self
          .pattern_subject_type(pattern)
          .is_some_and(|ty| ty.option_inner().is_some());
        tests.push(Expression::new_binary_expression(
          span,
          self.path_expr(span, base_js, path),
          if is_option {
            BinaryOperator::StrictEquality
          } else {
            BinaryOperator::Equality
          },
          if is_option {
            self.undefined_expr(span)
          } else {
            Expression::new_null_literal(span, &self.builder)
          },
          &self.builder,
        ));
      },
      ConstructorKind::Ok | ConstructorKind::Err => {
        let want = info.target.kind == ConstructorKind::Ok;
        let is_result = self
          .pattern_subject_type(pattern)
          .is_some_and(|ty| ty.result_args().is_some());
        if is_result {
          path.push(PathSeg::Key("ok".to_owned()));
          let ok_expr = self.path_expr(span, base_js, path);
          tests.push(if want {
            ok_expr
          } else {
            Expression::new_unary_expression(
              span,
              UnaryOperator::LogicalNot,
              ok_expr,
              &self.builder,
            )
          });
        } else {
          tests.push(self.typeof_is(span, self.path_expr(span, base_js, path), "object"));
          tests.push(self.not_null(span, self.path_expr(span, base_js, path)));
          path.push(PathSeg::Key("ok".to_owned()));
          tests.push(Expression::new_binary_expression(
            span,
            self.path_expr(span, base_js, path),
            BinaryOperator::StrictEquality,
            Expression::new_boolean_literal(span, want, &self.builder),
            &self.builder,
          ));
        }
        path.pop();
      },
      ConstructorKind::Struct => {
        let is_newtype = info.target.fields.len() == 1 && info.target.fields[0].is_none();
        if !is_newtype && !self.subject_is_nominal(pattern) {
          tests.push(self.not_null(span, self.path_expr(span, base_js, path)));
        }
      },
    }
    let seg = self.some_decode_seg(pattern, &info.target);
    if let Some(seg) = seg.clone() {
      path.push(seg);
    }
    for field in &info.fields {
      let pushed = field.key.is_some();
      if let Some(key) = &field.key {
        path.push(PathSeg::Key(key.clone()));
      }
      if let Some(test) = self.pattern_test(body, map, field.pattern, base_js, path, depth + 1) {
        tests.push(test);
      }
      if pushed {
        path.pop();
      }
    }
    if seg.is_some() {
      path.pop();
    }
    tests.into_iter().reduce(|acc, test| {
      Expression::new_logical_expression(span, acc, LogicalOperator::And, test, &self.builder)
    })
  }

  /// The test for a path pattern, by its resolution classification:
  /// a constructor test, a type test (ADR-0019), or a numeric-constant
  /// test (ADR-0025).
  pub fn path_pattern_test(
    &mut self,
    pattern: PatternId,
    body: &Body,
    map: &BodySourceMap,
    base_js: &str,
    path: &mut Vec<PathSeg>,
    depth: usize,
  ) -> Option<Expression<'a>> {
    let span = span_of(map.pattern_range(pattern));
    let (segments, fields) = match body.pattern(pattern) {
      Pattern::PathVariant {
        segments, fields, ..
      } => (segments.clone(), fields.clone()),
      _ => return None,
    };
    let segments = &segments;
    let fields = &fields;
    match self.resolved_pattern(pattern).cloned() {
      Some(ResolvedPattern::Constructor(_)) =>
        self.variant_pattern_test(pattern, body, map, base_js, path, depth),
      Some(ResolvedPattern::TypeTest) => {
        let type_name = segments.first().cloned().unwrap_or_default();
        let mut test =
          self.type_test_expr(span, || self.path_expr(span, base_js, path), &type_name);
        if let Some(first) = fields.first()
          && let Some(inner) = self.pattern_test(body, map, first.pattern, base_js, path, depth + 1)
        {
          test = Expression::new_logical_expression(
            span,
            test,
            LogicalOperator::And,
            inner,
            &self.builder,
          );
        }
        Some(test)
      },
      Some(ResolvedPattern::NumberConstant(constant)) => {
        let left = self.path_expr(span, base_js, path);
        let right = match constant {
          NumberConstant::NaN => self.path_expr(span, base_js, path),
          NumberConstant::Infinity => self.ident_expr(span, "Infinity"),
        };
        let operator = match constant {
          NumberConstant::NaN => BinaryOperator::StrictInequality,
          NumberConstant::Infinity => BinaryOperator::StrictEquality,
        };
        Some(Expression::new_binary_expression(
          span,
          left,
          operator,
          right,
          &self.builder,
        ))
      },
      None => None,
    }
  }

  /// The match test for a pattern against the subject at `base_js`
  /// (through `path`), or `None` when the pattern always matches.
  /// Tuple/record patterns also require a non-null subject so that
  /// `if let { … } = undefined` falls through instead of throwing.
  pub fn pattern_test(
    &mut self,
    body: &Body,
    map: &BodySourceMap,
    pattern: PatternId,
    base_js: &str,
    path: &mut Vec<PathSeg>,
    depth: usize,
  ) -> Option<Expression<'a>> {
    if depth > 512 {
      return None;
    }
    let span = span_of(map.pattern_range(pattern));
    match body.pattern(pattern).clone() {
      Pattern::Literal(literal) => {
        let left = self.path_expr(span, base_js, path);
        let right = self.literal_expr(span, &literal);
        Some(Expression::new_binary_expression(
          span,
          left,
          BinaryOperator::StrictEquality,
          right,
          &self.builder,
        ))
      },
      Pattern::Tuple(elements) => {
        let mut acc = self.not_null(span, self.path_expr(span, base_js, path));
        for (index, element) in elements.into_iter().enumerate() {
          path.push(PathSeg::Index(index));
          if let Some(test) = self.pattern_test(body, map, element, base_js, path, depth + 1) {
            acc = Expression::new_logical_expression(
              span,
              acc,
              LogicalOperator::And,
              test,
              &self.builder,
            );
          }
          path.pop();
        }
        Some(acc)
      },
      Pattern::Array(_) => self.array_pattern_test(pattern, body, map, base_js, path, depth),
      Pattern::Or(_) => self.or_pattern_test(pattern, body, map, base_js, path, depth),
      Pattern::Range { .. } => self.range_pattern_test(pattern, body, map, base_js, path),
      Pattern::Record { fields, .. } => {
        let mut acc = (!self.subject_field_paths_known(pattern))
          .then(|| self.not_null(span, self.path_expr(span, base_js, path)));
        for field in fields {
          path.push(PathSeg::Key(field.key));
          if let Some(test) = self.pattern_test(body, map, field.pattern, base_js, path, depth + 1)
          {
            acc = Some(match acc {
              None => test,
              Some(previous) => Expression::new_logical_expression(
                span,
                previous,
                LogicalOperator::And,
                test,
                &self.builder,
              ),
            });
          }
          path.pop();
        }
        acc
      },
      Pattern::Identifier { .. } =>
        if self.pattern_is_ctor(pattern) {
          self.variant_pattern_test(pattern, body, map, base_js, path, depth)
        } else {
          None
        },
      Pattern::PathVariant { .. } =>
        self.path_pattern_test(pattern, body, map, base_js, path, depth),
      Pattern::Bind { .. } | Pattern::Wildcard | Pattern::Rest | Pattern::Unsupported { .. } =>
        None,
    }
  }
}
