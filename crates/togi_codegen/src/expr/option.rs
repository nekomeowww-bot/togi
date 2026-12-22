use oxc_ast::ast::{BinaryOperator, Expression, Statement, UnaryOperator, VariableDeclarationKind};
use oxc_span::Span;
use togi_hir::{self, ConstructorKind, ConstructorTarget};

use crate::emitter::Emitter;

impl<'a> Emitter<'a> {
  /// `Symbol.for('togi.none:' + <depth expression>)`, the dynamic
  /// form used when a generic/`Unknown` payload can carry a marker
  /// of any depth.
  pub fn none_symbol_dynamic_expr(&self, span: Span, depth: Expression<'a>) -> Expression<'a> {
    let key = Expression::new_binary_expression(
      span,
      Expression::new_string_literal(span, self.alloc("togi.none:"), None, &self.builder),
      BinaryOperator::Addition,
      depth,
      &self.builder,
    );
    let callee = self.member_expr(span, self.ident_expr(span, "Symbol"), "for");
    self.call_expr(span, callee, vec![key])
  }

  /// `parseInt(Symbol.keyFor(<expr>).slice(10), 10)`: the depth of
  /// a nested-`None` marker (the prefix `togi.none:` is 10 bytes).
  pub fn none_depth_expr(
    &self,
    span: Span,
    mut make: impl FnMut() -> Expression<'a>,
  ) -> Expression<'a> {
    let key_for = self.call_expr(
      span,
      self.member_expr(span, self.ident_expr(span, "Symbol"), "keyFor"),
      vec![make()],
    );
    let sliced = self.call_expr(span, self.member_expr(span, key_for, "slice"), vec![
      self.lower_number(span, "10"),
    ]);
    self.call_expr(span, self.ident_expr(span, "parseInt"), vec![
      sliced,
      self.lower_number(span, "10"),
    ])
  }

  /// Whether the expression is a `togi.none:n` marker symbol:
  /// `typeof e === 'symbol' && Symbol.keyFor(e) !== undefined &&
  /// Symbol.keyFor(e).startsWith('togi.none:')`.
  pub fn is_none_symbol_expr(
    &self,
    span: Span,
    make: &mut impl FnMut() -> Expression<'a>,
  ) -> Expression<'a> {
    let typed = Expression::new_binary_expression(
      span,
      Expression::new_unary_expression(span, UnaryOperator::Typeof, make(), &self.builder),
      BinaryOperator::StrictEquality,
      Expression::new_string_literal(span, self.alloc("symbol"), None, &self.builder),
      &self.builder,
    );
    let registered = Expression::new_binary_expression(
      span,
      self.symbol_key_for_expr(span, make()),
      BinaryOperator::StrictInequality,
      self.undefined_expr(span),
      &self.builder,
    );
    let prefixed = self.call_expr(
      span,
      self.member_expr(span, self.symbol_key_for_expr(span, make()), "startsWith"),
      vec![Expression::new_string_literal(
        span,
        self.alloc("togi.none:"),
        None,
        &self.builder,
      )],
    );
    self.and_all(span, vec![typed, registered, prefixed])
  }

  /// `Symbol.keyFor(<expr>)`.
  pub fn symbol_key_for_expr(&self, span: Span, expr: Expression<'a>) -> Expression<'a> {
    self.call_expr(
      span,
      self.member_expr(span, self.ident_expr(span, "Symbol"), "keyFor"),
      vec![expr],
    )
  }

  pub fn conditional_expr(
    &self,
    span: Span,
    test: Expression<'a>,
    consequent: Expression<'a>,
    alternate: Expression<'a>,
  ) -> Expression<'a> {
    Expression::new_conditional_expression(span, test, consequent, alternate, &self.builder)
  }

  /// `<e> === Symbol.for('togi.none:<level>')`.
  pub fn is_none_level_expr(
    &self,
    span: Span,
    expr: Expression<'a>,
    level: usize,
  ) -> Expression<'a> {
    Expression::new_binary_expression(
      span,
      expr,
      BinaryOperator::StrictEquality,
      self.none_symbol_expr(span, level),
      &self.builder,
    )
  }

  /// Whether an encoded payload reads as empty: strict
  /// `=== undefined` for `Option` payloads (whose empty spelling
  /// is only `undefined`/a marker, never JS `null`); the loose
  /// `== null` for every other possibly-empty payload, where the
  /// marker shift must also catch a JS `null` (an `Extern`
  /// payload's absence spelling, preserved by the `Extern` decode
  /// in [`Self::decode_option_expr`]).
  pub fn empty_payload_test(
    &self,
    span: Span,
    payload_ty: &togi_types::Type,
    value: Expression<'a>,
  ) -> Expression<'a> {
    if payload_ty.option_inner().is_some() {
      Expression::new_binary_expression(
        span,
        value,
        BinaryOperator::StrictEquality,
        self.undefined_expr(span),
        &self.builder,
      )
    } else {
      Expression::new_binary_expression(
        span,
        value,
        BinaryOperator::Equality,
        Expression::new_null_literal(span, &self.builder),
        &self.builder,
      )
    }
  }

  /// Encodes a payload of type `payload_ty` as an `Option` value
  /// (ADR-0015): the identity when the payload cannot be empty;
  /// otherwise an empty payload (`undefined`, or a marker `n`)
  /// becomes marker `n + 1` so `Some(None)` never collapses into
  /// `None`. `make` rebuilds the payload expression per use; it
  /// must be cheap and side-effect free (a temporary, a parameter,
  /// or a rebuilt pure path).
  pub fn encode_some_expr(
    &self,
    span: Span,
    payload_ty: &togi_types::Type,
    make: impl FnMut() -> Expression<'a>,
  ) -> Expression<'a> {
    if !payload_ty.may_be_empty() {
      let mut make = make;
      return make();
    }
    let mut make = make;
    if let Some(max) = payload_ty.none_marker_max() {
      let mut alternate = make();
      for level in (1 ..= max).rev() {
        alternate = self.conditional_expr(
          span,
          self.is_none_level_expr(span, make(), level),
          self.none_symbol_expr(span, level + 1),
          alternate,
        );
      }
      let is_null = self.empty_payload_test(span, payload_ty, make());
      self.conditional_expr(span, is_null, self.none_symbol_expr(span, 1), alternate)
    } else {
      let is_null = self.empty_payload_test(span, payload_ty, make());
      let deeper = {
        let depth = Expression::new_binary_expression(
          span,
          self.none_depth_expr(span, &mut make),
          BinaryOperator::Addition,
          self.lower_number(span, "1"),
          &self.builder,
        );
        self.none_symbol_dynamic_expr(span, depth)
      };
      self.conditional_expr(
        span,
        is_null,
        self.none_symbol_expr(span, 1),
        self.conditional_expr(
          span,
          self.is_none_symbol_expr(span, &mut make),
          deeper,
          make(),
        ),
      )
    }
  }

  /// Decodes an encoded `Option<T>` value to the encoded `T`
  /// (ADR-0015): the identity when `T` cannot be empty; otherwise
  /// a marker `n` shifts down one level (marker 1 is the empty
  /// `T`: `undefined`, except an `Extern` payload whose empty
  /// marker is JS `null`), the mirror image of
  /// [`Self::encode_some_expr`].
  pub fn decode_option_expr(
    &self,
    span: Span,
    payload_ty: &togi_types::Type,
    make: impl FnMut() -> Expression<'a>,
  ) -> Expression<'a> {
    if !payload_ty.may_be_empty() {
      let mut make = make;
      return make();
    }
    let mut make = make;
    match payload_ty.none_marker_max() {
      Some(max) => {
        let mut alternate = make();
        for level in (1 ..= max + 1).rev() {
          let shifted = if level == 1 {
            self.undefined_expr(span)
          } else {
            self.none_symbol_expr(span, level - 1)
          };
          alternate = self.conditional_expr(
            span,
            self.is_none_level_expr(span, make(), level),
            shifted,
            alternate,
          );
        }
        alternate
      },
      None => self.conditional_expr(
        span,
        self.is_none_symbol_expr(span, &mut make),
        self.conditional_expr(
          span,
          Expression::new_binary_expression(
            span,
            self.none_depth_expr(span, &mut make),
            BinaryOperator::StrictEquality,
            self.lower_number(span, "1"),
            &self.builder,
          ),
          // An `Extern` payload's empty marker stands for JS
          // `null` (its absence spelling in the shadow type), not
          // `undefined`: `Some(null)` must round-trip as `null`.
          if payload_ty.is_extern() {
            Expression::new_null_literal(span, &self.builder)
          } else {
            self.undefined_expr(span)
          },
          self.none_symbol_dynamic_expr(
            span,
            Expression::new_binary_expression(
              span,
              self.none_depth_expr(span, &mut make),
              BinaryOperator::Subtraction,
              self.lower_number(span, "1"),
              &self.builder,
            ),
          ),
        ),
        make(),
      ),
    }
  }

  /// Rebuilds a side-effect-free expression (identifier, literal,
  /// or a member/index chain of them) from its shape; `None` for
  /// anything that must be evaluated only once.
  pub fn rebuild_pure(&self, span: Span, expr: &Expression<'a>) -> Option<Expression<'a>> {
    match expr {
      Expression::Identifier(reference) => {
        let name = reference.name.as_str().to_owned();
        Some(self.ident_expr(span, &name))
      },
      Expression::StringLiteral(literal) => Some(Expression::new_string_literal(
        span,
        self.alloc(literal.value.as_str()?),
        None,
        &self.builder,
      )),
      Expression::NumericLiteral(literal) =>
        Some(self.lower_number(span, &literal.value.to_string())),
      Expression::BooleanLiteral(literal) => Some(Expression::new_boolean_literal(
        span,
        literal.value,
        &self.builder,
      )),
      Expression::NullLiteral(_) => Some(Expression::new_null_literal(span, &self.builder)),
      Expression::StaticMemberExpression(member) => {
        let object = self.rebuild_pure(span, &member.object)?;
        let property = member.property.name.as_str().to_owned();
        Some(self.member_expr(span, object, &property))
      },
      Expression::ComputedMemberExpression(member) => {
        let object = self.rebuild_pure(span, &member.object)?;
        let index = self.rebuild_pure(span, &member.expression)?;
        Some(Expression::new_computed_member_expression(
          span,
          object,
          index,
          false,
          &self.builder,
        ))
      },
      Expression::UnaryExpression(unary) => {
        let argument = self.rebuild_pure(span, &unary.argument)?;
        Some(Expression::new_unary_expression(
          span,
          unary.operator,
          argument,
          &self.builder,
        ))
      },
      _ => None,
    }
  }

  /// Encodes an already-lowered `Some` payload expression whose
  /// type may be empty: pure shapes rebuild per use, anything else
  /// is evaluated once into a temporary in `sink` first.
  pub fn encode_some_value(
    &mut self,
    span: Span,
    payload_ty: &togi_types::Type,
    value: Expression<'a>,
    sink: &mut Vec<Statement<'a>>,
  ) -> Expression<'a> {
    if !payload_ty.may_be_empty() || self.rebuild_pure(span, &value).is_none() {
      if !payload_ty.may_be_empty() {
        return value;
      }
      let temp = self.fresh_temp();
      sink.push(self.variable_statement(span, VariableDeclarationKind::Const, &temp, Some(value)));
      return self.encode_some_expr(span, payload_ty, || self.ident_expr(span, &temp));
    }
    self.encode_some_expr(span, payload_ty, || {
      self
        .rebuild_pure(span, &value)
        .unwrap_or_else(|| self.undefined_expr(span))
    })
  }

  pub fn field_key(target: &ConstructorTarget, index: usize) -> String {
    if target.kind == ConstructorKind::Variant
      && target.fields.len() == 1
      && target.fields[0].is_none()
    {
      return "value".to_owned();
    }
    target
      .fields
      .get(index)
      .cloned()
      .flatten()
      .unwrap_or_else(|| index.to_string())
  }
}
