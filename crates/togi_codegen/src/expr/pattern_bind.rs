use oxc_ast::ast::{Expression, Statement, VariableDeclarationKind};
use togi_hir::{
  self,
  ArrayPatternElement,
  Body,
  BodySourceMap,
  Pattern,
  PatternId,
  ResolvedPattern,
};

use crate::{
  emitter::{Emitter, span_of},
  patterns::{PathSeg, array_layout},
};

impl<'a> Emitter<'a> {
  /// The leaf bindings of a pattern, each with the access path it extracts
  /// from: used to merge an or-pattern's alternatives, whose bindings for
  /// one name may come from different paths.
  #[allow(
    clippy::too_many_lines,
    reason = "one arm per pattern form, mirroring emit_pattern_bindings"
  )]
  pub fn collect_leaf_binds(
    &self,
    body: &Body,
    pattern: PatternId,
    path: &mut Vec<PathSeg>,
    out: &mut Vec<(String, bool, Vec<PathSeg>)>,
    depth: usize,
  ) {
    if depth > 512 {
      return;
    }
    match body.pattern(pattern).clone() {
      Pattern::Bind { name, mutable } | Pattern::Identifier { name, mutable }
        if name != "_" && !self.pattern_is_ctor(pattern) =>
      {
        out.push((name, mutable, path.clone()));
      },
      Pattern::Tuple(elements) =>
        for (index, element) in elements.into_iter().enumerate() {
          path.push(PathSeg::Index(index));
          self.collect_leaf_binds(body, element, path, out, depth + 1);
          path.pop();
        },
      Pattern::Array(elements) => {
        let (pre, post, rest_at) = array_layout(&elements);
        for (index, element) in elements.into_iter().enumerate() {
          match element {
            ArrayPatternElement::Pattern(sub) => {
              if rest_at.is_some() && index > pre {
                path.push(PathSeg::IndexFromEnd(post + pre + 1 - index));
              } else {
                path.push(PathSeg::Index(index));
              }
              self.collect_leaf_binds(body, sub, path, out, depth + 1);
              path.pop();
            },
            ArrayPatternElement::Rest(Some(sub)) => {
              path.push(PathSeg::Slice {
                start: pre,
                trailing: post,
              });
              self.collect_leaf_binds(body, sub, path, out, depth + 1);
              path.pop();
            },
            ArrayPatternElement::Rest(None) => {},
          }
        }
      },
      Pattern::Or(alternatives) =>
        if let Some(first) = alternatives.first().copied() {
          self.collect_leaf_binds(body, first, path, out, depth + 1);
        },
      Pattern::Record { fields, .. } =>
        for field in fields {
          path.push(PathSeg::Key(field.key));
          self.collect_leaf_binds(body, field.pattern, path, out, depth + 1);
          path.pop();
        },
      Pattern::Identifier { .. } =>
        if let Some(ResolvedPattern::Constructor(info)) = self.resolved_pattern(pattern).cloned() {
          let seg = self.some_decode_seg(pattern, &info.target);
          if let Some(seg) = seg.clone() {
            path.push(seg);
          }
          for field in info.fields {
            if let Some(key) = &field.key {
              path.push(PathSeg::Key(key.clone()));
              self.collect_leaf_binds(body, field.pattern, path, out, depth + 1);
              path.pop();
            } else {
              self.collect_leaf_binds(body, field.pattern, path, out, depth + 1);
            }
          }
          if seg.is_some() {
            path.pop();
          }
        },
      Pattern::PathVariant { fields, .. } => match self.resolved_pattern(pattern).cloned() {
        Some(ResolvedPattern::Constructor(info)) => {
          let seg = self.some_decode_seg(pattern, &info.target);
          if let Some(seg) = seg.clone() {
            path.push(seg);
          }
          for field in info.fields {
            if let Some(key) = &field.key {
              path.push(PathSeg::Key(key.clone()));
              self.collect_leaf_binds(body, field.pattern, path, out, depth + 1);
              path.pop();
            } else {
              self.collect_leaf_binds(body, field.pattern, path, out, depth + 1);
            }
          }
          if seg.is_some() {
            path.pop();
          }
        },
        Some(ResolvedPattern::TypeTest) =>
          if let Some(first) = fields.first() {
            self.collect_leaf_binds(body, first.pattern, path, out, depth + 1);
          },
        _ => {},
      },
      Pattern::Bind { .. }
      | Pattern::Wildcard
      | Pattern::Rest
      | Pattern::Literal(_)
      | Pattern::Range { .. }
      | Pattern::Unsupported { .. } => {},
    }
  }

  /// Emits an or-pattern's bindings: every name is declared once, then
  /// assigned from the alternative that matched (its test decides, in
  /// order), so alternatives extracting one name from different paths
  /// (`Ok(x) | Err(x)`) bind correctly.
  pub fn emit_or_bindings(
    &mut self,
    body: &Body,
    map: &BodySourceMap,
    pattern: PatternId,
    base_js: &str,
    path: &mut Vec<PathSeg>,
    sink: &mut Vec<Statement<'a>>,
  ) {
    let span = span_of(map.pattern_range(pattern));
    let Pattern::Or(alternatives) = body.pattern(pattern).clone() else {
      return;
    };
    if let [only] = alternatives.as_slice() {
      self.emit_pattern_bindings(body, map, *only, base_js, path, sink);
      return;
    }
    let mut per_alt: Vec<Vec<(String, bool, Vec<PathSeg>)>> = Vec::new();
    let mut names: Vec<String> = Vec::new();
    for alternative in &alternatives {
      let mut binds = Vec::new();
      let mut alt_path = path.clone();
      self.collect_leaf_binds(body, *alternative, &mut alt_path, &mut binds, 0);
      for (name, _, _) in &binds {
        if !names.contains(name) {
          names.push(name.clone());
        }
      }
      per_alt.push(binds);
    }
    for name in &names {
      let js = self.bind_here(name);
      sink.push(self.variable_statement(span, VariableDeclarationKind::Let, &js, None));
      let mut assignments: Vec<(Option<Expression<'a>>, Vec<PathSeg>)> = Vec::new();
      for (alternative, binds) in alternatives.iter().zip(&per_alt) {
        if let Some((_, _, bind_path)) = binds.iter().find(|(bound, _, _)| bound == name) {
          let test = self.pattern_test(body, map, *alternative, base_js, &mut path.clone(), 0);
          assignments.push((test, bind_path.clone()));
        }
      }
      let mut else_sink: Vec<Statement<'a>> = Vec::new();
      for (test, bind_path) in assignments.into_iter().rev() {
        let assign = self.assign_to(span, &js, self.path_expr(span, base_js, &bind_path));
        else_sink = match test {
          Some(test) => vec![Statement::new_if_statement(
            span,
            test,
            self.block_statement(span, vec![assign]),
            (!else_sink.is_empty()).then(|| self.else_statement(span, else_sink)),
            &self.builder,
          )],
          None => vec![assign],
        };
      }
      sink.extend(else_sink);
    }
  }

  /// Emits the bindings of `pattern` extracted from the subject at
  /// `base_js` (through `path`), in the current scope.
  #[allow(
    clippy::too_many_lines,
    reason = "one arm per pattern form, mirroring collect_leaf_binds"
  )]
  pub fn emit_pattern_bindings(
    &mut self,
    body: &Body,
    map: &BodySourceMap,
    pattern: PatternId,
    base_js: &str,
    path: &mut Vec<PathSeg>,
    sink: &mut Vec<Statement<'a>>,
  ) {
    let span = span_of(map.pattern_range(pattern));
    match body.pattern(pattern).clone() {
      Pattern::Bind { name, mutable } | Pattern::Identifier { name, mutable }
        if !self.pattern_is_ctor(pattern) =>
      {
        if name == "_" {
          return;
        }
        let js = self.bind_here(&name);
        let kind = if mutable {
          VariableDeclarationKind::Let
        } else {
          VariableDeclarationKind::Const
        };
        let value = self.path_expr(span, base_js, path);
        // Value semantics (ADR-0006): a destructured record/struct
        // binding copies like an aliasing binding (`let p = props.p`
        // copies), so mutating it never clobbers the subject's nested
        // value; collections copy when `mut`, as for parameters.
        let clone_kind = self
          .pattern_types
          .get(&pattern.0)
          .and_then(|ty| self.clone_kind_of_type(ty));
        let value = match clone_kind {
          Some(clone_kind) if clone_kind == crate::stmt::CollectionClone::Record || mutable => {
            let source = self.fresh_temp();
            sink.push(self.variable_statement(
              span,
              VariableDeclarationKind::Const,
              &source,
              Some(value),
            ));
            let cloned = self.clone_collection(span, clone_kind, self.ident_expr(span, &source));
            let not_null = Expression::new_binary_expression(
              span,
              self.ident_expr(span, &source),
              oxc_ast::ast::BinaryOperator::Inequality,
              Expression::new_null_literal(span, &self.builder),
              &self.builder,
            );
            Expression::new_conditional_expression(
              span,
              not_null,
              cloned,
              self.ident_expr(span, &source),
              &self.builder,
            )
          },
          _ => value,
        };
        sink.push(self.variable_statement(span, kind, &js, Some(value)));
      },
      Pattern::Tuple(elements) =>
        for (index, element) in elements.into_iter().enumerate() {
          path.push(PathSeg::Index(index));
          self.emit_pattern_bindings(body, map, element, base_js, path, sink);
          path.pop();
        },
      Pattern::Array(elements) => {
        let (pre, post, rest_at) = array_layout(&elements);
        for (index, element) in elements.into_iter().enumerate() {
          match element {
            ArrayPatternElement::Pattern(sub) => {
              if rest_at.is_some() && index > pre {
                path.push(PathSeg::IndexFromEnd(post + pre + 1 - index));
              } else {
                path.push(PathSeg::Index(index));
              }
              self.emit_pattern_bindings(body, map, sub, base_js, path, sink);
              path.pop();
            },
            ArrayPatternElement::Rest(Some(sub)) => {
              path.push(PathSeg::Slice {
                start: pre,
                trailing: post,
              });
              self.emit_pattern_bindings(body, map, sub, base_js, path, sink);
              path.pop();
            },
            ArrayPatternElement::Rest(None) => {},
          }
        }
      },
      Pattern::Or(_) => {
        self.emit_or_bindings(body, map, pattern, base_js, path, sink);
      },
      Pattern::Record { fields, .. } =>
        for field in fields {
          path.push(PathSeg::Key(field.key));
          self.emit_pattern_bindings(body, map, field.pattern, base_js, path, sink);
          path.pop();
        },
      Pattern::Identifier { .. } => {
        if let Some(ResolvedPattern::Constructor(info)) = self.resolved_pattern(pattern).cloned() {
          let seg = self.some_decode_seg(pattern, &info.target);
          if let Some(seg) = seg.clone() {
            path.push(seg);
          }
          for field in info.fields {
            if let Some(key) = &field.key {
              path.push(PathSeg::Key(key.clone()));
              self.emit_pattern_bindings(body, map, field.pattern, base_js, path, sink);
              path.pop();
            } else {
              self.emit_pattern_bindings(body, map, field.pattern, base_js, path, sink);
            }
          }
          if seg.is_some() {
            path.pop();
          }
        }
      },
      Pattern::PathVariant { fields, .. } => match self.resolved_pattern(pattern).cloned() {
        Some(ResolvedPattern::Constructor(info)) => {
          let seg = self.some_decode_seg(pattern, &info.target);
          if let Some(seg) = seg.clone() {
            path.push(seg);
          }
          for field in info.fields {
            if let Some(key) = &field.key {
              path.push(PathSeg::Key(key.clone()));
              self.emit_pattern_bindings(body, map, field.pattern, base_js, path, sink);
              path.pop();
            } else {
              self.emit_pattern_bindings(body, map, field.pattern, base_js, path, sink);
            }
          }
          if seg.is_some() {
            path.pop();
          }
        },
        Some(ResolvedPattern::TypeTest) =>
          if let Some(first) = fields.first() {
            self.emit_pattern_bindings(body, map, first.pattern, base_js, path, sink);
          },
        _ => {},
      },
      Pattern::Bind { .. }
      | Pattern::Wildcard
      | Pattern::Rest
      | Pattern::Literal(_)
      | Pattern::Range { .. }
      | Pattern::Unsupported { .. } => {},
    }
  }
}
