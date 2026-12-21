use oxc_ast::ast::{
  ArrowFunctionBody,
  BinaryOperator,
  Expression,
  LogicalOperator,
  Statement,
  UnaryOperator,
};
use oxc_span::Span;
use togi_hir::{self, BinaryOp, Body, BodySourceMap, Expr, ExprId};

use crate::{
  derive::eq::{EqOperand, EqShape},
  emitter::{Emitter, span_of},
};

impl<'a> Emitter<'a> {
  /// Structural equality for `#[derive(Eq)]` values (ADR-0009):
  /// discriminant tag plus each field recursively, `SameValueZero` on
  /// numbers. Types without a derived shape fall back to `===`.
  #[allow(
    clippy::match_same_arms,
    reason = "the Int arm documents ADR-0025's plain-=== rule for Int"
  )]
  pub fn eq_expr(
    &mut self,
    span: Span,
    ty: &togi_types::Type,
    l: &EqOperand,
    r: &EqOperand,
    depth: usize,
  ) -> Expression<'a> {
    use togi_types::TypeData;
    if depth > 64 {
      return self.strict_eq_expr(span, l, r);
    }
    match ty.data() {
      // ADR-0025: an `Int` excludes `NaN`, so both-`Int` equality
      // is plain `===`; a general `Number` keeps SameValueZero.
      TypeData::Int => self.strict_eq_expr(span, l, r),
      TypeData::Number => self.same_value_zero_expr(span, l, r),
      TypeData::Nominal { decl, args, .. } if decl.module == "core" && decl.name == "Option" => {
        let inner = args
          .first()
          .cloned()
          .unwrap_or_else(togi_types::Type::unknown);
        self.eq_option_expr(span, &inner, l, r, depth)
      },
      TypeData::Nominal { decl, args, .. } if decl.module == "core" && decl.name == "Result" => {
        let ok_ty = args
          .first()
          .cloned()
          .unwrap_or_else(togi_types::Type::unknown);
        let err_ty = args
          .get(1)
          .cloned()
          .unwrap_or_else(togi_types::Type::unknown);
        self.eq_result_expr(span, &ok_ty, &err_ty, l, r, depth)
      },
      TypeData::Nominal { .. } => self.eq_nominal_expr(span, ty, l, r, depth),
      TypeData::Array(elem) => {
        let elem = (**elem).clone();
        self.eq_array_expr(span, &elem, l, r, depth)
      },
      TypeData::Tuple(elems) => self.eq_tuple_expr(span, elems, l, r, depth),
      TypeData::Record { fields, .. } => self.eq_record_expr(span, fields, l, r, depth),
      TypeData::Set(elem) => {
        let elem = (**elem).clone();
        self.eq_set_expr(span, &elem, l, r, depth)
      },
      TypeData::Map(key_ty, value_ty) => {
        let key_ty = (**key_ty).clone();
        let value_ty = (**value_ty).clone();
        self.eq_map_expr(span, &key_ty, &value_ty, l, r, depth)
      },
      _ => self.strict_eq_expr(span, l, r),
    }
  }

  fn eq_option_expr(
    &mut self,
    span: Span,
    inner: &togi_types::Type,
    l: &EqOperand,
    r: &EqOperand,
    depth: usize,
  ) -> Expression<'a> {
    let both_none = self.and_all(span, vec![
      Expression::new_binary_expression(
        span,
        self.eq_operand_expr(span, l),
        BinaryOperator::StrictEquality,
        self.undefined_expr(span),
        &self.builder,
      ),
      Expression::new_binary_expression(
        span,
        self.eq_operand_expr(span, r),
        BinaryOperator::StrictEquality,
        self.undefined_expr(span),
        &self.builder,
      ),
    ]);
    let both_some = self.and_all(span, vec![
      Expression::new_binary_expression(
        span,
        self.eq_operand_expr(span, l),
        BinaryOperator::StrictInequality,
        self.undefined_expr(span),
        &self.builder,
      ),
      Expression::new_binary_expression(
        span,
        self.eq_operand_expr(span, r),
        BinaryOperator::StrictInequality,
        self.undefined_expr(span),
        &self.builder,
      ),
    ]);
    let inner_eq = self.eq_expr(span, inner, l, r, depth + 1);
    let both_some_eq = Expression::new_logical_expression(
      span,
      both_some,
      LogicalOperator::And,
      inner_eq,
      &self.builder,
    );
    Expression::new_logical_expression(
      span,
      both_none,
      LogicalOperator::Or,
      both_some_eq,
      &self.builder,
    )
  }

  fn eq_result_expr(
    &mut self,
    span: Span,
    ok_ty: &togi_types::Type,
    err_ty: &togi_types::Type,
    l: &EqOperand,
    r: &EqOperand,
    depth: usize,
  ) -> Expression<'a> {
    let ok_eq = Expression::new_binary_expression(
      span,
      self.member_expr(span, self.eq_operand_expr(span, l), "ok"),
      BinaryOperator::StrictEquality,
      self.member_expr(span, self.eq_operand_expr(span, r), "ok"),
      &self.builder,
    );
    let value_eq = self.eq_expr(
      span,
      ok_ty,
      &EqOperand::Field(Box::new(l.clone()), "value".to_owned()),
      &EqOperand::Field(Box::new(r.clone()), "value".to_owned()),
      depth + 1,
    );
    let error_eq = self.eq_expr(
      span,
      err_ty,
      &EqOperand::Field(Box::new(l.clone()), "error".to_owned()),
      &EqOperand::Field(Box::new(r.clone()), "error".to_owned()),
      depth + 1,
    );
    let branch = self.conditional_expr(
      span,
      self.member_expr(span, self.eq_operand_expr(span, l), "ok"),
      value_eq,
      error_eq,
    );
    self.and_all(span, vec![ok_eq, branch])
  }

  fn eq_nominal_expr(
    &mut self,
    span: Span,
    ty: &togi_types::Type,
    l: &EqOperand,
    r: &EqOperand,
    depth: usize,
  ) -> Expression<'a> {
    let Some(shape) = self.eq_shape_for(ty) else {
      return self.strict_eq_expr(span, l, r);
    };
    let generic_params = match &shape {
      EqShape::Struct { generic_params, .. } | EqShape::Enum { generic_params, .. } =>
        generic_params.clone(),
    };
    let togi_types::TypeData::Nominal { decl, args, .. } = ty.data() else {
      return self.strict_eq_expr(span, l, r);
    };
    let decl = decl.clone();
    let args = args.clone();
    // Compare through the recursive `Type$eq` helper emitted in the
    // declaring module (`derive/eq_helper.rs`), never by inlining the
    // shape here: inlining a recursive shape expands without bound.
    // A generic declaration's helper takes one trailing comparator
    // per type parameter; the comparator for the concrete argument
    // is an arrow over this same structural equality, so e.g.
    // `Box<Array<Int>>` still compares its field element-wise.
    let js_name = format!("{}${}", decl.name, "eq");
    let callee = self.method_fn_expr(span, &js_name, &decl.module);
    let mut call_args = vec![self.eq_operand_expr(span, l), self.eq_operand_expr(span, r)];
    for (index, _) in generic_params.iter().enumerate() {
      let arg_ty = args
        .get(index)
        .cloned()
        .unwrap_or_else(togi_types::Type::unknown);
      let x = self.fresh_temp();
      let y = self.fresh_temp();
      let body = self.eq_expr(
        span,
        &arg_ty,
        &EqOperand::Name(x.clone()),
        &EqOperand::Name(y.clone()),
        depth + 1,
      );
      let formal = self.formal_params(&[x, y], &[], span);
      call_args.push(Expression::new_arrow_function_expression(
        span,
        false,
        None,
        formal,
        None,
        ArrowFunctionBody::from(body),
        &self.builder,
      ));
    }
    self.call_expr(span, callee, call_args)
  }

  fn eq_array_expr(
    &mut self,
    span: Span,
    elem: &togi_types::Type,
    l: &EqOperand,
    r: &EqOperand,
    depth: usize,
  ) -> Expression<'a> {
    let length_eq = Expression::new_binary_expression(
      span,
      self.member_expr(span, self.eq_operand_expr(span, l), "length"),
      BinaryOperator::StrictEquality,
      self.member_expr(span, self.eq_operand_expr(span, r), "length"),
      &self.builder,
    );
    let elem_name = self.fresh_temp();
    let index_name = self.fresh_temp();
    let body = self.eq_expr(
      span,
      elem,
      &EqOperand::Name(elem_name.clone()),
      &EqOperand::IndexName(Box::new(r.clone()), index_name.clone()),
      depth + 1,
    );
    let formal = self.formal_params(&[elem_name, index_name], &[], span);
    let arrow = Expression::new_arrow_function_expression(
      span,
      false,
      None,
      formal,
      None,
      ArrowFunctionBody::from(body),
      &self.builder,
    );
    let every = self.call_expr(
      span,
      self.member_expr(span, self.eq_operand_expr(span, l), "every"),
      vec![arrow],
    );
    self.and_all(span, vec![length_eq, every])
  }

  fn eq_tuple_expr(
    &mut self,
    span: Span,
    elems: &[togi_types::Type],
    l: &EqOperand,
    r: &EqOperand,
    depth: usize,
  ) -> Expression<'a> {
    if elems.is_empty() {
      return Expression::new_boolean_literal(span, true, &self.builder);
    }
    let mut parts = Vec::new();
    for (index, elem_ty) in elems.iter().enumerate() {
      parts.push(self.eq_expr(
        span,
        elem_ty,
        &EqOperand::Index(Box::new(l.clone()), index),
        &EqOperand::Index(Box::new(r.clone()), index),
        depth + 1,
      ));
    }
    self.and_all(span, parts)
  }

  fn eq_record_expr(
    &mut self,
    span: Span,
    fields: &[(String, togi_types::Type)],
    l: &EqOperand,
    r: &EqOperand,
    depth: usize,
  ) -> Expression<'a> {
    if fields.is_empty() {
      return Expression::new_boolean_literal(span, true, &self.builder);
    }
    let mut parts = Vec::new();
    for (name, field_ty) in fields {
      parts.push(self.eq_expr(
        span,
        field_ty,
        &EqOperand::Field(Box::new(l.clone()), name.clone()),
        &EqOperand::Field(Box::new(r.clone()), name.clone()),
        depth + 1,
      ));
    }
    self.and_all(span, parts)
  }

  fn eq_set_expr(
    &mut self,
    span: Span,
    elem: &togi_types::Type,
    l: &EqOperand,
    r: &EqOperand,
    depth: usize,
  ) -> Expression<'a> {
    let size_eq = Expression::new_binary_expression(
      span,
      self.member_expr(span, self.eq_operand_expr(span, l), "size"),
      BinaryOperator::StrictEquality,
      self.member_expr(span, self.eq_operand_expr(span, r), "size"),
      &self.builder,
    );
    let elem_name = self.fresh_temp();
    let body = if Self::eq_primitive_ty(elem) {
      self.call_expr(
        span,
        self.member_expr(span, self.eq_operand_expr(span, r), "has"),
        vec![self.ident_expr(span, &elem_name)],
      )
    } else {
      let other_name = self.fresh_temp();
      let inner = self.eq_expr(
        span,
        elem,
        &EqOperand::Name(elem_name.clone()),
        &EqOperand::Name(other_name.clone()),
        depth + 1,
      );
      let some_arrow = self.one_param_arrow(span, &other_name, inner);
      self.call_expr(
        span,
        self.member_expr(span, self.spread_operand_expr(span, r), "some"),
        vec![some_arrow],
      )
    };
    let every_arrow = self.one_param_arrow(span, &elem_name, body);
    let every = self.call_expr(
      span,
      self.member_expr(span, self.spread_operand_expr(span, l), "every"),
      vec![every_arrow],
    );
    self.and_all(span, vec![size_eq, every])
  }

  fn eq_map_expr(
    &mut self,
    span: Span,
    key_ty: &togi_types::Type,
    value_ty: &togi_types::Type,
    l: &EqOperand,
    r: &EqOperand,
    depth: usize,
  ) -> Expression<'a> {
    let size_eq = Expression::new_binary_expression(
      span,
      self.member_expr(span, self.eq_operand_expr(span, l), "size"),
      BinaryOperator::StrictEquality,
      self.member_expr(span, self.eq_operand_expr(span, r), "size"),
      &self.builder,
    );
    let entry_name = self.fresh_temp();
    let key_op = EqOperand::Index(Box::new(EqOperand::Name(entry_name.clone())), 0);
    let value_op = EqOperand::Index(Box::new(EqOperand::Name(entry_name.clone())), 1);
    let body = if Self::eq_primitive_ty(key_ty) {
      let has = self.call_expr(
        span,
        self.member_expr(span, self.eq_operand_expr(span, r), "has"),
        vec![self.eq_operand_expr(span, &key_op)],
      );
      let value_eq = self.eq_expr(
        span,
        value_ty,
        &value_op,
        &EqOperand::Call(
          Box::new(r.clone()),
          "get".to_owned(),
          Box::new(key_op.clone()),
        ),
        depth + 1,
      );
      self.and_all(span, vec![has, value_eq])
    } else {
      let other_name = self.fresh_temp();
      let other_key = EqOperand::Index(Box::new(EqOperand::Name(other_name.clone())), 0);
      let other_value = EqOperand::Index(Box::new(EqOperand::Name(other_name.clone())), 1);
      let key_eq = self.eq_expr(span, key_ty, &key_op, &other_key, depth + 1);
      let value_eq = self.eq_expr(span, value_ty, &value_op, &other_value, depth + 1);
      let some_arrow = self.one_param_arrow(
        span,
        &other_name,
        self.and_all(span, vec![key_eq, value_eq]),
      );
      self.call_expr(
        span,
        self.member_expr(span, self.spread_operand_expr(span, r), "some"),
        vec![some_arrow],
      )
    };
    let every_arrow = self.one_param_arrow(span, &entry_name, body);
    let every = self.call_expr(
      span,
      self.member_expr(span, self.spread_operand_expr(span, l), "every"),
      vec![every_arrow],
    );
    self.and_all(span, vec![size_eq, every])
  }

  pub fn lower_equality(
    &mut self,
    id: ExprId,
    body: &Body,
    map: &BodySourceMap,
    sink: &mut Vec<Statement<'a>>,
  ) -> Expression<'a> {
    let span = span_of(map.expr_range(id));
    let Expr::Binary { op, left, right } = body.expr(id).clone() else {
      return Expression::new_null_literal(span, &self.builder);
    };
    let negated = op == BinaryOp::NotEqual;
    if Self::is_non_nan_literal(body, left) || Self::is_non_nan_literal(body, right) {
      let l = self.lower_expr(body, map, left, sink);
      let r = self.lower_expr(body, map, right, sink);
      let operator = if negated {
        BinaryOperator::StrictInequality
      } else {
        BinaryOperator::StrictEquality
      };
      return Expression::new_binary_expression(span, l, operator, r, &self.builder);
    }
    let mut prepare = |emitter: &mut Self, id: ExprId| -> String {
      if emitter.is_simple_name(body, id) {
        match body.exprs.get(id.index()) {
          Some(Expr::Name(name)) => emitter.lookup(name),
          _ => String::new(),
        }
      } else {
        let temp = emitter.fresh_temp();
        let temp_span = span_of(map.expr_range(id));
        sink.push(emitter.declare_temp(temp_span, &temp));
        emitter.assign_expr_to(id, &temp, body, map, sink);
        temp
      }
    };
    let l = prepare(self, left);
    let r = prepare(self, right);
    let structural_ty = [
      self.expr_types.get(&left.0).cloned(),
      self.expr_types.get(&right.0).cloned(),
    ]
    .into_iter()
    .flatten()
    .find(|ty| self.needs_structural_eq(ty));
    if let Some(ty) = structural_ty {
      let equality = self.eq_expr(span, &ty, &EqOperand::Name(l), &EqOperand::Name(r), 0);
      return if negated {
        Expression::new_unary_expression(span, UnaryOperator::LogicalNot, equality, &self.builder)
      } else {
        equality
      };
    }
    // ADR-0025: when both sides are `Int` (which excludes `NaN`),
    // plain `===`/`!==` suffices — no SameValueZero fallback.
    let both_int = self
      .expr_types
      .get(&left.0)
      .is_some_and(togi_types::Type::is_int)
      && self
        .expr_types
        .get(&right.0)
        .is_some_and(togi_types::Type::is_int);
    if both_int {
      let operator = if negated {
        BinaryOperator::StrictInequality
      } else {
        BinaryOperator::StrictEquality
      };
      return Expression::new_binary_expression(
        span,
        self.ident_expr(span, &l),
        operator,
        self.ident_expr(span, &r),
        &self.builder,
      );
    }
    let eq = Expression::new_binary_expression(
      span,
      self.ident_expr(span, &l),
      BinaryOperator::StrictEquality,
      self.ident_expr(span, &r),
      &self.builder,
    );
    let l_nan = Expression::new_binary_expression(
      span,
      self.ident_expr(span, &l),
      BinaryOperator::StrictInequality,
      self.ident_expr(span, &l),
      &self.builder,
    );
    let r_nan = Expression::new_binary_expression(
      span,
      self.ident_expr(span, &r),
      BinaryOperator::StrictInequality,
      self.ident_expr(span, &r),
      &self.builder,
    );
    let both_nan =
      Expression::new_logical_expression(span, l_nan, LogicalOperator::And, r_nan, &self.builder);
    let either =
      Expression::new_logical_expression(span, eq, LogicalOperator::Or, both_nan, &self.builder);
    if negated {
      Expression::new_unary_expression(span, UnaryOperator::LogicalNot, either, &self.builder)
    } else {
      either
    }
  }
}
