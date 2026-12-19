use std::{
  collections::{BTreeMap, BTreeSet},
  fmt::Write as _,
};

use oxc_ast::ast::{Expression, Statement, VariableDeclarationKind};
use oxc_span::Span;
use togi_db::{Db, Package};
use togi_hir::{
  self,
  ArrayPatternElement,
  Body,
  BodySourceMap,
  CallArg,
  ConstructorKind,
  ConstructorTarget,
  ExprId,
  Pattern,
  PatternId,
  ResolvedPattern,
};

use crate::{
  derive::{decl_derives_kind, derived_js_name, js_key, js_prop, js_sq},
  emitter::{Emitter, span_of},
  patterns::{PathSeg, array_layout},
};

/// The JS expression decoding `expr` to `ty` as a `Result` object
/// (`{ ok: true, value }` / `{ ok: false, error }`, ADR-0009):
/// runtime type/tag/field checks for primitives, `Option`, arrays,
/// tuples, records and results inline; `Type$decode(...)` calls for
/// derived nominals; pass-through for everything else.
#[allow(clippy::too_many_lines, reason = "one arm per decoded type shape")]
#[allow(
  clippy::too_many_arguments,
  reason = "the codec context (imports, cached-none tracking) bundled like the other generators"
)]
pub fn decode_expr(
  db: &dyn Db,
  package: Package,
  ty: &togi_types::Type,
  expr: &str,
  label: &str,
  current: &str,
  imports: &mut BTreeMap<String, BTreeSet<String>>,
  none_prefix: &str,
  none_levels: &mut BTreeSet<usize>,
) -> String {
  let err = |what: &str| {
    format!(
      "{{ ok: false, error: {} }}",
      js_sq(&format!("expected {label} to be {what}"))
    )
  };
  let check =
    |cond: String, what: &str| format!("({cond} ? {{ ok: true, value: {expr} }} : {})", err(what));
  match ty.data() {
    togi_types::TypeData::Int => check(
      format!("typeof {expr} === 'number' && Number.isSafeInteger({expr})"),
      "Int",
    ),
    togi_types::TypeData::Number => check(format!("typeof {expr} === 'number'"), "Number"),
    togi_types::TypeData::Str => check(format!("typeof {expr} === 'string'"), "String"),
    togi_types::TypeData::Bool => check(format!("typeof {expr} === 'boolean'"), "Bool"),
    togi_types::TypeData::BigInt => check(format!("typeof {expr} === 'bigint'"), "BigInt"),
    togi_types::TypeData::Unit => check(format!("{expr} === undefined || {expr} === null"), "()"),
    togi_types::TypeData::Map(_key, value) => {
      let inner = decode_expr(
        db,
        package,
        value,
        "_v",
        label,
        current,
        imports,
        none_prefix,
        none_levels,
      );
      format!(
        "(typeof {expr} !== 'object' || {expr} === null || Array.isArray({expr}) ? {} : ((_ds) => _ds.every((_d) => _d.ok) ? {{ ok: true, value: new Map(Object.entries({expr}).map(([_k, _v], _i) => [_k, _ds[_i].value])) }} : _ds.find((_d) => !_d.ok))(Object.entries({expr}).map(([_k, _v]) => {inner})))",
        err("Map")
      )
    },
    togi_types::TypeData::Set(elem) => {
      let inner = decode_expr(
        db,
        package,
        elem,
        "_v",
        label,
        current,
        imports,
        none_prefix,
        none_levels,
      );
      format!(
        "(!Array.isArray({expr}) ? {} : ((_ds) => _ds.every((_d) => _d.ok) ? {{ ok: true, value: new Set(_ds.map((_d) => _d.value)) }} : _ds.find((_d) => !_d.ok))({expr}.map((_v) => {inner})))",
        err("Set")
      )
    },
    togi_types::TypeData::Array(elem) => {
      let inner = decode_expr(
        db,
        package,
        elem,
        "_v",
        label,
        current,
        imports,
        none_prefix,
        none_levels,
      );
      format!(
        "(!Array.isArray({expr}) ? {} : ((_ds) => _ds.every((_d) => _d.ok) ? {{ ok: true, value: _ds.map((_d) => _d.value) }} : _ds.find((_d) => !_d.ok))({expr}.map((_v) => {inner})))",
        err("Array")
      )
    },
    togi_types::TypeData::Tuple(elems) => {
      let parts: Vec<String> = elems
        .iter()
        .enumerate()
        .map(|(index, elem)| {
          decode_expr(
            db,
            package,
            elem,
            &format!("{expr}[{index}]"),
            label,
            current,
            imports,
            none_prefix,
            none_levels,
          )
        })
        .collect();
      format!(
        "(!Array.isArray({expr}) || {expr}.length !== {} ? {} : ((_ds) => _ds.every((_d) => _d.ok) ? {{ ok: true, value: _ds.map((_d) => _d.value) }} : _ds.find((_d) => !_d.ok))([{}]))",
        elems.len(),
        err("tuple"),
        parts.join(", ")
      )
    },
    togi_types::TypeData::Record { fields, .. } => {
      if fields.is_empty() {
        return check(
          format!("typeof {expr} === 'object' && {expr} !== null"),
          "object",
        );
      }
      let parts: Vec<String> = fields
        .iter()
        .map(|(name, field_ty)| {
          decode_expr(
            db,
            package,
            field_ty,
            &js_prop(expr, name),
            &format!("{label}.{name}"),
            current,
            imports,
            none_prefix,
            none_levels,
          )
        })
        .collect();
      let values: Vec<String> = fields
        .iter()
        .enumerate()
        .map(|(index, (name, _))| format!("{}: _ds[{index}].value", js_key(name)))
        .collect();
      format!(
        "(typeof {expr} !== 'object' || {expr} === null ? {} : ((_ds) => _ds.every((_d) => _d.ok) ? {{ ok: true, value: {{ {} }} }} : _ds.find((_d) => !_d.ok))([{}]))",
        err("object"),
        values.join(", "),
        parts.join(", ")
      )
    },
    togi_types::TypeData::Nominal { decl, args, .. }
      if decl.module == "core" && decl.name == "Option" =>
    {
      let inner_ty = args
        .first()
        .cloned()
        .unwrap_or_else(togi_types::Type::unknown);
      if inner_ty.may_be_empty() {
        let inner = decode_expr(
          db,
          package,
          &inner_ty,
          &format!("{expr}.some"),
          label,
          current,
          imports,
          none_prefix,
          none_levels,
        );
        none_levels.insert(1);
        format!(
          "({expr} === undefined || {expr} === null ? {{ ok: true, value: undefined }} : (typeof {expr} !== 'object' || {expr} === null || !('some' in {expr}) ? {} : ((_d) => _d.ok ? {{ ok: true, value: (_d.value === undefined ? {none_prefix}1 : (typeof _d.value === 'symbol' && Symbol.keyFor(_d.value) !== undefined && Symbol.keyFor(_d.value).startsWith('togi.none:') ? Symbol.for('togi.none:' + (parseInt(Symbol.keyFor(_d.value).slice(10), 10) + 1)) : _d.value)) }} : _d)({inner})))",
          err("Option")
        )
      } else {
        let inner = decode_expr(
          db,
          package,
          &inner_ty,
          expr,
          label,
          current,
          imports,
          none_prefix,
          none_levels,
        );
        format!(
          "({expr} === undefined || {expr} === null ? {{ ok: true, value: undefined }} : {inner})"
        )
      }
    },
    togi_types::TypeData::Nominal { decl, args, .. }
      if decl.module == "core" && decl.name == "Result" =>
    {
      let ok_ty = args
        .first()
        .cloned()
        .unwrap_or_else(togi_types::Type::unknown);
      let err_ty = args
        .get(1)
        .cloned()
        .unwrap_or_else(togi_types::Type::unknown);
      let ok_code = decode_expr(
        db,
        package,
        &ok_ty,
        &format!("{expr}.value"),
        label,
        current,
        imports,
        none_prefix,
        none_levels,
      );
      let err_code = decode_expr(
        db,
        package,
        &err_ty,
        &format!("{expr}.error"),
        label,
        current,
        imports,
        none_prefix,
        none_levels,
      );
      format!(
        "(typeof {expr} !== 'object' || {expr} === null || typeof {expr}.ok !== 'boolean' ? {} : {expr}.ok ? ((_d) => _d.ok ? {{ ok: true, value: _d.value }} : _d)({ok_code}) : ((_d) => _d.ok ? {{ ok: false, error: _d.value }} : _d)({err_code}))",
        err("Result")
      )
    },
    togi_types::TypeData::Nominal { decl, .. } if decl.module != "core" => {
      if decl_derives_kind(db, package, decl, "decode") {
        let js_name = derived_js_name(decl, "decode", current, imports);
        format!("{js_name}({expr})")
      } else {
        format!("{{ ok: true, value: {expr} }}")
      }
    },
    _ => format!("{{ ok: true, value: {expr} }}"),
  }
}

/// Rewrites the `self` binding in an invariant expression (`#[invariant(...)]`,
/// ADR-0029) to `target`, leaving string literals untouched. The derived
/// functions are emitted as strings after the main program is printed
/// (no `Emitter` is in scope there), so this is a lexical rewrite of
/// the (JS-shaped) invariant source rather than a re-lowering.
pub fn translate_invariant(inv_text: &str, target: &str) -> String {
  let chars: Vec<char> = inv_text.chars().collect();
  let is_ident = |c: char| c.is_alphanumeric() || c == '_' || c == '$';
  let mut out = String::new();
  let mut i = 0_usize;
  let mut quote: Option<char> = None;
  while i < chars.len() {
    let c = chars[i];
    if let Some(q) = quote {
      out.push(c);
      if c == '\\' && i + 1 < chars.len() {
        out.push(chars[i + 1]);
        i += 2;
        continue;
      }
      if c == q {
        quote = None;
      }
      i += 1;
      continue;
    }
    if c == '\'' || c == '"' || c == '`' {
      quote = Some(c);
      out.push(c);
      i += 1;
      continue;
    }
    if chars[i ..].starts_with(&['s', 'e', 'l', 'f'])
      && (i == 0 || !is_ident(chars[i - 1]))
      && chars.get(i + 4).is_none_or(|next| !is_ident(*next))
    {
      out.push_str(target);
      i += 4;
      continue;
    }
    out.push(c);
    i += 1;
  }
  out
}

/// The `#[invariant(...)]` guard lines for a derived `Type$decode`
/// (ADR-0029): each clause failing yields `{ ok: false, error }`
/// naming the violated invariant, with `self` bound to `target`.
pub fn decode_invariant_guards(
  name: &str,
  invariants: &[String],
  target: &str,
  indent: &str,
) -> String {
  let mut out = String::new();
  for inv_text in invariants {
    let test = translate_invariant(inv_text, target);
    let error = js_sq(&format!("invariant violated on {name}: {inv_text}"));
    let _ = writeln!(
      out,
      "{indent}if (!({test})) {{\n{indent}  return {{ ok: false, error: {error} }};\n{indent}}}"
    );
  }
  out
}

impl<'a> Emitter<'a> {
  /// The classification recorded for pattern `id`, if any.
  pub fn resolved_pattern(&self, id: PatternId) -> Option<&ResolvedPattern> {
    self.pattern_resolved.get(&id.0)
  }

  /// The decode segment a `Some` pattern's payload needs
  /// (ADR-0015): when the payload type may be empty, bindings and
  /// nested tests read the decoded payload, not the raw subject.
  /// An opaque subject (`Unknown`/`Extern`, whose payload type is
  /// unknown) decodes against `Unknown`, marker depths unbounded.
  pub fn some_decode_seg(&self, pattern: PatternId, target: &ConstructorTarget) -> Option<PathSeg> {
    if target.kind != ConstructorKind::Some {
      return None;
    }
    let inner = self
      .pattern_types
      .get(&pattern.0)
      .and_then(togi_types::Type::option_inner)
      .unwrap_or_else(togi_types::Type::unknown);
    inner.may_be_empty().then_some(PathSeg::DecodeOption(inner))
  }

  /// The cache key of the decode at `path` under `base_js`:
  /// subject and segment spellings joined, payload types printed
  /// in togi syntax.
  pub fn decode_key(base_js: &str, path: &[PathSeg]) -> String {
    let mut key = String::from(base_js);
    for seg in path {
      key.push('|');
      match seg {
        PathSeg::Key(name) => {
          key.push('k');
          key.push_str(name);
        },
        PathSeg::Index(index) => {
          key.push('i');
          key.push_str(&index.to_string());
        },
        PathSeg::IndexFromEnd(offset) => {
          key.push('e');
          key.push_str(&offset.to_string());
        },
        PathSeg::Slice { start, trailing } => {
          key.push('s');
          key.push_str(&start.to_string());
          key.push(':');
          key.push_str(&trailing.to_string());
        },
        PathSeg::DecodeOption(payload_ty) => {
          key.push('d');
          key.push_str(&payload_ty.to_string());
        },
      }
    }
    key
  }

  /// Declares the decode at the end of `path` (whose last segment
  /// is a [`PathSeg::DecodeOption`]) into `sink` once, unless an
  /// earlier walk for the same subject already did: tests and
  /// bindings then read the temporary instead of rebuilding the
  /// decode chain at every use.
  pub fn declare_decode_at(
    &mut self,
    span: Span,
    base_js: &str,
    path: &[PathSeg],
    sink: &mut Vec<Statement<'a>>,
  ) {
    let key = Self::decode_key(base_js, path);
    if self.decode_temps.contains_key(&key) {
      return;
    }
    let Some(PathSeg::DecodeOption(payload_ty)) = path.last() else {
      return;
    };
    let payload_ty = payload_ty.clone();
    let prefix: Vec<PathSeg> = path[.. path.len() - 1].to_vec();
    let value =
      self.decode_option_expr(span, &payload_ty, || self.path_expr(span, base_js, &prefix));
    let temp = self.fresh_temp();
    sink.push(self.variable_statement(span, VariableDeclarationKind::Const, &temp, Some(value)));
    self.decode_temps.insert(key, temp);
  }

  /// Walks `pattern` through `path`, declaring a temporary for
  /// every nested-`None` decode level it crosses (see
  /// [`Self::declare_decode_at`]), mirroring the paths
  /// [`Self::emit_pattern_bindings`] and the pattern tests read.
  #[allow(
    clippy::too_many_lines,
    reason = "one arm per pattern form, mirroring emit_pattern_bindings"
  )]
  pub fn declare_decode_temps(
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
      Pattern::Tuple(elements) =>
        for (index, element) in elements.into_iter().enumerate() {
          path.push(PathSeg::Index(index));
          self.declare_decode_temps(body, map, element, base_js, path, sink);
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
              self.declare_decode_temps(body, map, sub, base_js, path, sink);
              path.pop();
            },
            ArrayPatternElement::Rest(Some(sub)) => {
              path.push(PathSeg::Slice {
                start: pre,
                trailing: post,
              });
              self.declare_decode_temps(body, map, sub, base_js, path, sink);
              path.pop();
            },
            ArrayPatternElement::Rest(None) => {},
          }
        }
      },
      Pattern::Or(alternatives) =>
        for alternative in alternatives {
          let mut alt_path = path.clone();
          self.declare_decode_temps(body, map, alternative, base_js, &mut alt_path, sink);
        },
      Pattern::Record { fields, .. } =>
        for field in fields {
          path.push(PathSeg::Key(field.key));
          self.declare_decode_temps(body, map, field.pattern, base_js, path, sink);
          path.pop();
        },
      Pattern::Identifier { .. } | Pattern::PathVariant { .. } => {
        if let Some(ResolvedPattern::Constructor(info)) = self.resolved_pattern(pattern).cloned() {
          let seg = self.some_decode_seg(pattern, &info.target);
          if let Some(seg) = seg.clone() {
            path.push(seg);
            self.declare_decode_at(span, base_js, path, sink);
          }
          for field in info.fields {
            if let Some(key) = &field.key {
              path.push(PathSeg::Key(key.clone()));
              self.declare_decode_temps(body, map, field.pattern, base_js, path, sink);
              path.pop();
            } else {
              self.declare_decode_temps(body, map, field.pattern, base_js, path, sink);
            }
          }
          if seg.is_some() {
            path.pop();
          }
        } else if let Pattern::PathVariant { fields, .. } = body.pattern(pattern).clone()
          && matches!(
            self.resolved_pattern(pattern),
            Some(ResolvedPattern::TypeTest)
          )
          && let Some(first) = fields.first()
        {
          self.declare_decode_temps(body, map, first.pattern, base_js, path, sink);
        }
      },
      Pattern::Bind { .. }
      | Pattern::Wildcard
      | Pattern::Rest
      | Pattern::Literal(_)
      | Pattern::Range { .. }
      | Pattern::Unsupported { .. } => {},
    }
  }

  /// Whether pattern `id` was classified as a constructor pattern.
  pub fn pattern_is_ctor(&self, id: PatternId) -> bool {
    matches!(
      self.resolved_pattern(id),
      Some(ResolvedPattern::Constructor(_))
    )
  }

  /// Emits a classified constructor as a value: a nullary variant is
  /// its string (or `undefined` for `None`), anything else an inline
  /// arrow (ADR-0020/0021).
  pub fn ctor_value(
    &mut self,
    span: Span,
    target: &ConstructorTarget,
    id: Option<ExprId>,
  ) -> Expression<'a> {
    if target.fields.is_empty()
      && matches!(
        target.kind,
        ConstructorKind::Variant | ConstructorKind::None
      )
    {
      match target.kind {
        ConstructorKind::Variant =>
          Expression::new_string_literal(span, self.alloc(&target.name), None, &self.builder),
        _ => self.undefined_expr(span),
      }
    } else {
      let payload_ty = id.and_then(|id| self.some_payloads.get(&id.0).cloned());
      self.lower_constructor_value(span, target, payload_ty.as_ref())
    }
  }

  /// The synthetic helper name for decoding `ty` inline (the
  /// built-in `decode::<T>(…)`), allocating the next free
  /// `_togi_decode` name on first use: one helper per distinct `T`.
  pub fn decode_helper_name(&mut self, ty: &togi_types::Type) -> String {
    if let Some((name, _)) = self.decode_helpers.iter().find(|(_, seen)| seen == ty) {
      return name.clone();
    }
    let mut suffix = 0_u32;
    let name = loop {
      let candidate = if suffix == 0 {
        "_togi_decode".to_owned()
      } else {
        format!("_togi_decode${suffix}")
      };
      if !self.all_user_names.contains(&candidate)
        && !self
          .decode_helpers
          .iter()
          .any(|(seen, _)| seen == &candidate)
      {
        break candidate;
      }
      suffix += 1;
    };
    self.decode_helpers.push((name.clone(), ty.clone()));
    name
  }

  /// Lowers a built-in `decode::<T>(raw)` call (ADR-0009) to a call
  /// of the synthetic helper for `T`; `None` for any other call.
  pub fn try_lower_decode_call(
    &mut self,
    id: ExprId,
    span: Span,
    args: &[CallArg],
    body: &Body,
    map: &BodySourceMap,
    sink: &mut Vec<Statement<'a>>,
  ) -> Option<Expression<'a>> {
    let ty = self.decode_calls.get(&id.0).cloned()?;
    let helper = self.decode_helper_name(&ty);
    let arguments = self.lower_call_args(body, map, args, sink, None);
    Some(Expression::new_call_expression(
      span,
      self.ident_expr(span, &helper),
      None,
      arguments,
      false,
      &self.builder,
    ))
  }
}
