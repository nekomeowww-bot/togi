use std::collections::BTreeSet;

use oxc_allocator::ArenaVec;
use oxc_ast::ast::{
  ArrayExpressionElement,
  Expression,
  ObjectPropertyKind,
  PropertyKey,
  SpreadElement,
  Statement,
};
use togi_hir::{self, Body, BodySourceMap, Expr, ExprId, JsxAttribute, JsxTag};

use crate::emitter::{Emitter, is_valid_ident, span_of};

/// The local name for a JSX runtime helper: the conventional `_jsx` /
/// `_jsxs` / `_Fragment` spelling, suffixed (`_jsx$1`, …) when a user
/// name in this module already claims it.
pub fn jsx_helper_name(preferred: &str, all_user_names: &BTreeSet<String>) -> String {
  if !all_user_names.contains(preferred) {
    return preferred.to_owned();
  }
  let mut suffix = 1_u32;
  loop {
    let candidate = format!("{preferred}${suffix}");
    if !all_user_names.contains(&candidate) {
      return candidate;
    }
    suffix += 1;
  }
}

impl<'a> Emitter<'a> {
  /// A JSX element/fragment as a call of the standard automatic JSX
  /// runtime (ADR-0018): `_jsx(tag, props)` / `_jsxs(tag, props)` with
  /// `key` as the third argument, `children` inside props (a single
  /// child directly, two or more as an array — which selects `jsxs`).
  /// No custom helper is invented: the runtime is `react/jsx-runtime`.
  #[allow(
    clippy::too_many_lines,
    reason = "one function builds the tag, props (incl. key/children) and the runtime call"
  )]
  pub fn lower_jsx_expr(
    &mut self,
    body: &Body,
    map: &BodySourceMap,
    id: ExprId,
    sink: &mut Vec<Statement<'a>>,
  ) -> Expression<'a> {
    let span = span_of(map.expr_range(id));
    let Expr::Jsx {
      tag,
      attributes,
      children,
    } = body.expr(id).clone()
    else {
      return Expression::new_null_literal(span, &self.builder);
    };
    let tag_expr = match &tag {
      JsxTag::Intrinsic(name) =>
        Expression::new_string_literal(span, self.alloc(name), None, &self.builder),
      JsxTag::Component(component) => {
        let needs_evidence = self.expr_needs_evidence(*component);
        let saved_callee = self.callee.replace(*component);
        let value = self.lower_expr(body, map, *component, sink);
        self.callee = saved_callee;
        if needs_evidence {
          self.evidence_forwarding_arrow(span, *component, value)
        } else {
          value
        }
      },
      JsxTag::Fragment => {
        self.fragment_used = true;
        self.ident_expr(span, &self.fragment_helper.clone())
      },
    };
    let mut properties = ArenaVec::new_in(&self.builder);
    let mut key_expr: Option<Expression<'a>> = None;
    for attribute in &attributes {
      match attribute {
        JsxAttribute::Spread(value_id) => {
          let attr_span = span_of(map.expr_range(*value_id));
          let value = self.lower_expr(body, map, *value_id, sink);
          properties.push(ObjectPropertyKind::SpreadProperty(SpreadElement::boxed(
            attr_span,
            value,
            &self.builder,
          )));
        },
        JsxAttribute::Field {
          key,
          value: value_id,
        } => {
          let attr_span = span_of(map.expr_range(*value_id));
          let value = self.lower_expr(body, map, *value_id, sink);
          if key == "key" {
            key_expr = Some(value);
            continue;
          }
          let property_key = if is_valid_ident(key) {
            PropertyKey::new_static_identifier(attr_span, self.ident(key), &self.builder)
          } else {
            PropertyKey::new_static_string_literal(attr_span, self.alloc(key), None, &self.builder)
          };
          properties.push(ObjectPropertyKind::ObjectProperty(
            oxc_ast::ast::ObjectProperty::boxed(
              attr_span,
              property_key,
              value,
              false,
              &self.builder,
            ),
          ));
        },
      }
    }
    if children.len() == 1 {
      let child = children[0];
      let child_span = span_of(map.expr_range(child));
      let value = self.lower_expr(body, map, child, sink);
      properties.push(ObjectPropertyKind::ObjectProperty(
        oxc_ast::ast::ObjectProperty::boxed(
          child_span,
          PropertyKey::new_static_identifier(child_span, self.ident("children"), &self.builder),
          value,
          false,
          &self.builder,
        ),
      ));
    } else if children.len() > 1 {
      let mut elements = ArenaVec::new_in(&self.builder);
      let mut first_span = span;
      for (index, child) in children.iter().enumerate() {
        let child_span = span_of(map.expr_range(*child));
        if index == 0 {
          first_span = child_span;
        }
        let value = self.lower_expr(body, map, *child, sink);
        elements.push(ArrayExpressionElement::from(value));
      }
      let array = Expression::new_array_expression(first_span, elements, &self.builder);
      properties.push(ObjectPropertyKind::ObjectProperty(
        oxc_ast::ast::ObjectProperty::boxed(
          first_span,
          PropertyKey::new_static_identifier(first_span, self.ident("children"), &self.builder),
          array,
          false,
          &self.builder,
        ),
      ));
    }
    let props = Expression::new_object_expression(span, properties, &self.builder);
    let (helper, used) = if children.len() > 1 {
      (self.jsxs_helper.clone(), &mut self.jsxs_used)
    } else {
      (self.jsx_helper.clone(), &mut self.jsx_used)
    };
    *used = true;
    let mut args = vec![tag_expr, props];
    if let Some(key_expr) = key_expr {
      args.push(key_expr);
    }
    self.call_expr(span, self.ident_expr(span, &helper), args)
  }
}
