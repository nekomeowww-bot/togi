use super::{
  BTreeMap,
  BTreeSet,
  CallArg,
  Checker,
  ConstructorKind,
  Expr,
  ExprId,
  INT_EXPECTED_CODE,
  IssueAt,
  JsxAttribute,
  MAX_DEPTH,
  NO_FIELD_CODE,
  NO_METHOD_CODE,
  ResolvedExpr,
  TYPE_MISMATCH_CODE,
  Type,
  TypeData,
  TypeIssue,
  UnaryOp,
  method_suggestion,
};

impl Checker<'_> {
  pub(super) fn infer(&mut self, id: ExprId, expected: Option<&Type>) -> Type {
    if self.depth > MAX_DEPTH {
      return Type::extern_();
    }
    let Some(expr) = self.body.exprs.get(id.index()).cloned() else {
      return Type::unknown();
    };
    self.depth += 1;
    let (result, handled) = self.infer_inner(id, &expr, expected);
    self.depth -= 1;
    self.check_safe_int_literal(id, &expr, expected);
    self.expr_types.insert(id, result.clone());
    if !handled
      && let Some(expected_ty) = expected
      && !self.assignable(expected_ty, &result)
    {
      self.mismatch(IssueAt::Expr(id), expected_ty, &result);
    }
    result
  }

  /// ADR-0017: an integer literal outside the safe range
  /// (`-(2^53 - 1)..=2^53 - 1`) in an `Int` position is a compile
  /// error — JavaScript would silently round it. Checked here, on
  /// the whole (possibly negated) literal, against the expected type.
  pub(super) fn check_safe_int_literal(
    &mut self,
    id: ExprId,
    expr: &Expr,
    expected: Option<&Type>,
  ) {
    let Some(expected_ty) = expected else {
      return;
    };
    if !matches!(self.resolve(expected_ty).data(), TypeData::Int) {
      return;
    }
    let text = match expr {
      Expr::NumberLiteral(text) => Some(text.as_str()),
      Expr::Unary {
        op: UnaryOp::Negate | UnaryOp::Plus,
        arg,
      } => match self.body.exprs.get(arg.index()) {
        Some(Expr::NumberLiteral(text)) => Some(text.as_str()),
        _ => None,
      },
      _ => None,
    };
    let Some(text) = text else {
      return;
    };
    if !exceeds_safe_integer(text) {
      return;
    }
    let already = self.issues.iter().any(|issue| {
      issue.code == INT_EXPECTED_CODE && matches!(issue.at, IssueAt::Expr(at) if at == id)
    });
    if !already {
      self.issues.push(TypeIssue::new(
        INT_EXPECTED_CODE,
        format!(
          "integer literal `{text}` exceeds the safe integer range (Number.MAX_SAFE_INTEGER = 9007199254740991)"
        ),
        IssueAt::Expr(id),
      ));
    }
  }

  /// Whether the callee at `callee` is the path `Ref::new` with no
  /// resolution classification of its own (a user-defined `Ref::new`
  /// method records one and wins).
  pub(super) fn is_ref_new_path(&mut self, callee: ExprId) -> bool {
    if self.resolved_exprs.contains_key(&callee) {
      return false;
    }
    let segments = self.path_segments(callee);
    segments.len() == 2 && segments[0] == "Ref" && segments[1] == "new"
  }

  /// Whether the callee at `callee` is the path `Int::from` with no
  /// resolution classification of its own (a user-defined
  /// `Int::from` method records one and wins).
  pub(super) fn is_int_from_path(&mut self, callee: ExprId) -> bool {
    if self.resolved_exprs.contains_key(&callee) {
      return false;
    }
    let segments = self.path_segments(callee);
    segments.len() == 2 && segments[0] == "Int" && segments[1] == "from"
  }

  #[allow(
    clippy::too_many_lines,
    reason = "the expression dispatch, with scoped forms split out"
  )]
  pub(super) fn infer_inner(
    &mut self,
    id: ExprId,
    expr: &Expr,
    expected: Option<&Type>,
  ) -> (Type, bool) {
    // A qualified method path used as a value (`Shape::area`): the
    // method's function type, `self` included.
    if let Some(ResolvedExpr::Method(target)) = self.resolved_exprs.get(&id).cloned()
      && !matches!(expr, Expr::Call { .. })
    {
      let Some(method) = self.method_decl_of(&target) else {
        return (Type::extern_(), true);
      };
      if method.file != self.file && !target.exported {
        self.issues.push(TypeIssue::new(
          NO_METHOD_CODE,
          format!("`{}` has no method `{}`", target.type_name, target.method),
          IssueAt::Expr(id),
        ));
        return (Type::extern_(), true);
      }
      let fn_ty = self.instantiate_method(&method, None, None);
      let arity = match fn_ty.data() {
        TypeData::Function { params, .. } => params
          .len()
          .saturating_sub(usize::from(method.signature.has_self)),
        _ => 0,
      };
      self.record_method_value(id, &method, None, arity);
      return (fn_ty, false);
    }
    // A classified constructor used as a value.
    if let Some(ResolvedExpr::Constructor(target)) = self.resolved_exprs.get(&id).cloned()
      && !matches!(expr, Expr::Call { .. })
    {
      let target = if let Some(candidates) = self.expr_candidates.get(&id).cloned() {
        let name = target.name.as_str();
        let chosen = self.choose_variant(&candidates, expected, IssueAt::Expr(id), name);
        self.expr_choices.insert(id, chosen.clone());
        chosen
      } else {
        target
      };
      let segments = self.path_segments(id);
      let ty = self.constructor_value_type(&target, &segments, expected);
      if target.kind == ConstructorKind::Some
        && let TypeData::Function { params, .. } = ty.data()
        && let Some(payload) = params.first()
      {
        let payload = payload.clone();
        self.some_payloads.insert(id, payload);
      }
      return (ty, false);
    }
    // An effect operation used as a value: its function type carries
    // the effect's row, so calling it later performs the effect.
    if let Some(ResolvedExpr::Operation(target)) = self.resolved_exprs.get(&id).cloned()
      && !matches!(expr, Expr::Call { .. })
    {
      let origin_file = togi_db::package_file(self.db, self.package, target.module.clone());
      if origin_file.is_some_and(|file| file != self.file) && !target.exported {
        self.issues.push(TypeIssue::new(
          NO_METHOD_CODE,
          format!(
            "`{}` has no operation `{}`",
            target.effect, target.operation
          ),
          IssueAt::Expr(id),
        ));
        return (Type::extern_(), true);
      }
      if target.ctl {
        self.effect_uses.push((
          id,
          "not supported yet: using a ctl operation as a value".to_owned(),
        ));
      }
      return (
        self.operation_type(&target).unwrap_or_else(Type::extern_),
        false,
      );
    }
    if let Some(ResolvedExpr::Number(_)) = self.resolved_exprs.get(&id) {
      return (Type::number(), false);
    }
    // A derived associated function used as a value
    // (`User::encode` handed to a higher-order function).
    if let Some(ResolvedExpr::Derived(target)) = self.resolved_exprs.get(&id).cloned()
      && !matches!(expr, Expr::Call { .. })
    {
      let ty = self.derived_fn_type(&target, id);
      return (ty, false);
    }
    // The `inspect` built-in used as a value.
    if matches!(
      self.resolved_exprs.get(&id),
      Some(ResolvedExpr::InspectBuiltin)
    ) && !matches!(expr, Expr::Call { .. })
    {
      let ty = Type::function(vec![self.fresh(), Type::string()], Type::unit());
      return (ty, false);
    }
    // `Map::new` / `Set::new` as a value: a nullary constructor of
    // the native collection, its type arguments still to be pinned.
    if let Some(ResolvedExpr::BuiltinNew(name)) = self.resolved_exprs.get(&id).cloned()
      && !matches!(expr, Expr::Call { .. })
    {
      let result = if name == "Map" {
        let key = self.fresh();
        let value = self.fresh();
        Type::map(key, value)
      } else {
        Type::set(self.fresh())
      };
      return (Type::function(Vec::new(), result), false);
    }
    // The built-in `Int::from(n: Number) -> Option<Int>` (ADR-0017):
    // pure (no `Js` effect), accepting `Number` or `Int` (an `Int`
    // fits a `Number` parameter).
    if let Expr::Call { callee, args, .. } = expr
      && self.is_int_from_path(*callee)
    {
      if args.len() == 1 {
        match &args[0] {
          CallArg::Positional(arg_id) => {
            let _ = self.infer(*arg_id, Some(&Type::number()));
          },
          CallArg::Named { value, .. } => {
            let _ = self.infer(*value, Some(&Type::number()));
          },
          CallArg::Spread(arg_id) => {
            let _ = self.infer(*arg_id, None);
            self.issues.push(TypeIssue::new(
              TYPE_MISMATCH_CODE,
              "`Int::from` does not accept a spread argument; pass a single `Number` value instead"
                .to_owned(),
              IssueAt::Expr(*arg_id),
            ));
          },
        }
      } else {
        self.issues.push(TypeIssue::new(
          TYPE_MISMATCH_CODE,
          format!("expected 1 argument, found {}", args.len()),
          IssueAt::Expr(id),
        ));
        for arg in args {
          match arg {
            CallArg::Positional(arg_id)
            | CallArg::Named { value: arg_id, .. }
            | CallArg::Spread(arg_id) => {
              let _ = self.infer(*arg_id, None);
            },
          }
        }
      }
      return (Type::option(Type::int()), false);
    }
    // The built-in `Ref::new(value: T) -> Ref<T>`: pure (no `Js`
    // effect); the resulting cell is an ordinary immutable binding
    // whose `get`/`set`/`update` methods mutate through it.
    if let Expr::Call { callee, args, .. } = expr
      && self.is_ref_new_path(*callee)
    {
      if args.len() == 1 {
        match &args[0] {
          CallArg::Positional(arg_id) | CallArg::Named { value: arg_id, .. } => {
            let arg_ty = self.infer(*arg_id, None);
            return (Type::ref_(arg_ty), false);
          },
          CallArg::Spread(arg_id) => {
            let _ = self.infer(*arg_id, None);
            self.issues.push(TypeIssue::new(
              TYPE_MISMATCH_CODE,
              "`Ref::new` does not accept a spread argument; pass a single value instead"
                .to_owned(),
              IssueAt::Expr(*arg_id),
            ));
            return (Type::ref_(self.fresh()), false);
          },
        }
      }
      self.issues.push(TypeIssue::new(
        TYPE_MISMATCH_CODE,
        format!("expected 1 argument, found {}", args.len()),
        IssueAt::Expr(id),
      ));
      for arg in args {
        match arg {
          CallArg::Positional(arg_id)
          | CallArg::Named { value: arg_id, .. }
          | CallArg::Spread(arg_id) => {
            let _ = self.infer(*arg_id, None);
          },
        }
      }
      return (Type::ref_(self.fresh()), false);
    }
    // `Ref::new` used as a value: its (pure) function type.
    if matches!(expr, Expr::Path(_)) && self.is_ref_new_path(id) {
      let inner = self.fresh();
      return (
        Type::function(vec![inner.clone()], Type::ref_(inner)),
        false,
      );
    }
    // `Int::from` used as a value: its (pure) function type.
    if matches!(expr, Expr::Path(_)) && self.is_int_from_path(id) {
      return (
        Type::function(vec![Type::number()], Type::option(Type::int())),
        false,
      );
    }
    if let Some(result) = self.infer_simple(expr, expected) {
      return result;
    }
    if let Some(result) = self.infer_postfix(id, expr, expected) {
      return result;
    }
    match expr {
      Expr::Name(name) => {
        // A bare-package `@togi` interface import (ADR-0028) carries
        // its real function type (params/return/effect row); a local
        // or same-module binding of the same name still wins.
        let pkg_ty = if self.scopes.iter().any(|scope| scope.contains_key(name))
          || self.tree.items.iter().any(
            |item| matches!(item, togi_hir::Item::Function(f) if f.name == *name && !f.is_method()),
          ) {
          None
        } else {
          self.tree.items.iter().find_map(|item| {
            let togi_hir::Item::Import(import) = item else {
              return None;
            };
            let binding = import.bindings.iter().find(|b| b.local == *name)?;
            if binding.kind != togi_hir::ImportBindingKind::Named {
              return None;
            }
            let source = import.source.as_deref()?;
            crate::pkg_interface::bare_pkg_fn_type(self.db, self.package, source, &binding.imported)
          })
        };
        // Instantiate a generic `@togi` package function's parameters
        // (`fn id<T>(x: T) -> T`) with fresh inference variables, so
        // `id(21)` infers `T = Int` instead of mismatching the rigid `T`.
        let pkg_ty = pkg_ty.map(|ty| {
          let mut owners = BTreeSet::new();
          collect_param_owners(&ty, &mut owners);
          if owners.is_empty() {
            ty
          } else {
            let mut map: BTreeMap<(String, u32), Type> = BTreeMap::new();
            let mut out = ty.clone();
            for owner in &owners {
              out = self.instantiate_with(&mut map, owner, &out);
            }
            out
          }
        });
        let ty = pkg_ty
          .or_else(|| self.lookup(name))
          .unwrap_or_else(|| self.fresh());
        (ty, false)
      },
      Expr::Path(_) => (Type::extern_(), false),
      Expr::Array(elems) => self.infer_array(elems, expected),
      Expr::Tuple(elems) => self.infer_tuple(elems, expected),
      Expr::Record { fields } => self.infer_record(id, fields, expected),
      Expr::Template { exprs, .. } => (self.infer_template(exprs), false),
      Expr::If {
        condition,
        then_branch,
        else_branch,
      } => self.infer_if(condition, *then_branch, *else_branch, expected),
      Expr::Pipe { left, right } => {
        let result = self.infer_pipe(id, *left, *right, expected);
        (result, false)
      },
      Expr::New { callee, args } => (self.infer_new(id, *callee, args, expected), true),
      Expr::Match { subject, arms } => self.infer_match(id, *subject, arms, expected),
      Expr::Handle { expr, clauses } => self.infer_handle(id, *expr, clauses, expected),
      Expr::Call {
        callee,
        args,
        type_args,
        ..
      } => {
        let result = self.infer_call(id, *callee, args, type_args, expected);
        if self.call_definitely_async(id) {
          self.pending_async.insert(id);
        }
        (result, false)
      },
      Expr::Closure {
        params,
        return_type,
        effects,
        body,
      } => {
        let ty = self.infer_closure(
          id,
          params,
          *return_type,
          effects.as_deref(),
          *body,
          expected,
        );
        (ty, true)
      },
      Expr::Jsx {
        tag,
        attributes,
        children,
      } => {
        // A JSX element/fragment is a `Jsx` (ADR-0018); its tag,
        // attribute and child expressions are checked normally so their
        // effects (e.g. `Js`/`Log`) propagate. A component tag is an
        // implicit call of the component function with the props, so
        // its effect row is performed here exactly as a direct call's
        // would be (unless an enclosing `handle` handles it), and its
        // attributes are checked against the component's props type
        // (see `jsx_props_fields`) when that type is known.
        let (component_row, props, component_display) =
          if let togi_hir::JsxTag::Component(tag_expr) = tag {
            let tag_ty = self.infer(*tag_expr, None);
            let resolved = self.resolve(&tag_ty);
            let row = resolved.effect_row();
            let props = self.jsx_props_fields(*tag_expr, &resolved);
            let display = self
              .path_segments(*tag_expr)
              .last()
              .cloned()
              .unwrap_or_else(|| "component".to_owned());
            (row, props, display)
          } else {
            (None, None, String::new())
          };
        let mut provided: BTreeSet<String> = BTreeSet::new();
        let mut has_spread = false;
        for attribute in attributes {
          match attribute {
            JsxAttribute::Spread(value) => {
              has_spread = true;
              provided.clear();
              let _ = self.infer(*value, None);
            },
            JsxAttribute::Field { key, value } => {
              // `key` is the runtime's third argument, never a prop.
              if key == "key" {
                let _ = self.infer(*value, None);
                continue;
              }
              provided.insert(key.clone());
              let field_ty = props.as_ref().and_then(|(fields, _)| {
                fields
                  .iter()
                  .find(|(name, _)| name == key)
                  .map(|(_, ty)| ty.clone())
              });
              match (props.as_ref(), field_ty) {
                (_, Some(field_ty)) => {
                  let _ = self.infer(*value, Some(&field_ty));
                },
                (Some((fields, open)), None) if key == "children" => {
                  let _ = (fields, open);
                  let _ = self.infer(*value, None);
                },
                (Some((fields, false)), None) => {
                  let field_names: Vec<String> =
                    fields.iter().map(|(name, _)| name.clone()).collect();
                  let suggestion = method_suggestion(key, &field_names);
                  let suffix =
                    suggestion.map_or_else(String::new, |s| format!("; did you mean `{s}`?"));
                  let listing = field_names
                    .iter()
                    .map(|name| format!("`{name}`"))
                    .collect::<Vec<_>>()
                    .join(", ");
                  self.issues.push(TypeIssue::new(
                    NO_FIELD_CODE,
                    format!(
                      "`{component_display}` has no prop `{key}`{suffix}; its props are {listing}"
                    ),
                    IssueAt::Expr(*value),
                  ));
                  let _ = self.infer(*value, None);
                },
                _ => {
                  let _ = self.infer(*value, None);
                },
              }
            },
          }
        }
        if !children.is_empty() {
          provided.insert("children".to_owned());
        }
        for child in children {
          self.infer(*child, None);
        }
        if let Some((fields, _)) = &props
          && !has_spread
        {
          let missing: Vec<String> = fields
            .iter()
            .filter(|(name, ty)| !provided.contains(name) && !self.resolve(ty).may_be_empty())
            .map(|(name, _)| name.clone())
            .collect();
          if !missing.is_empty() {
            let listing = missing
              .iter()
              .map(|name| format!("`{name}`"))
              .collect::<Vec<_>>()
              .join(", ");
            let plural = if missing.len() == 1 { "prop" } else { "props" };
            self.issues.push(TypeIssue::new(
              NO_FIELD_CODE,
              format!("`{component_display}` is missing required {plural} {listing}"),
              IssueAt::Expr(id),
            ));
          }
        }
        if let Some(row) = component_row {
          self.call_rows.insert(id, row.clone());
          self.add_row(&row, id);
        }
        (Type::jsx(), false)
      },
      Expr::Block { statements, tail } => self.infer_block(statements, *tail, expected),
      // The simple shapes above are handled by `infer_simple`;
      // this arm keeps the match exhaustive (and covers Unsupported).
      _ => (Type::extern_(), true),
    }
  }
}

/// Collects the owners of every `TypeData::Param` occurring in `ty`
/// (including nested function types and effect-row arguments).
fn collect_param_owners(ty: &Type, owners: &mut BTreeSet<String>) {
  match ty.data() {
    TypeData::Param { owner, .. } => {
      owners.insert(owner.clone());
    },
    TypeData::Array(elem) | TypeData::Set(elem) | TypeData::Promise(elem) =>
      collect_param_owners(elem, owners),
    TypeData::Map(key, value) => {
      collect_param_owners(key, owners);
      collect_param_owners(value, owners);
    },
    TypeData::Tuple(elems) =>
      for elem in elems {
        collect_param_owners(elem, owners);
      },
    TypeData::Function {
      params,
      ret,
      effects,
    } => {
      for param in params {
        collect_param_owners(param, owners);
      }
      collect_param_owners(ret, owners);
      for app in &effects.effects {
        for arg in &app.args {
          collect_param_owners(arg, owners);
        }
      }
    },
    TypeData::Record { fields, .. } =>
      for (_, field_ty) in fields {
        collect_param_owners(field_ty, owners);
      },
    TypeData::Nominal { args, .. } | TypeData::Union(args) =>
      for arg in args {
        collect_param_owners(arg, owners);
      },
    _ => {},
  }
}

/// Whether an integer literal spelling denotes a magnitude beyond
/// `Number.MAX_SAFE_INTEGER` (9007199254740991). Fraction/exponent
/// spellings and `…n` (`BigInt`) literals are not integer literals.
fn exceeds_safe_integer(text: &str) -> bool {
  const MAX_SAFE: u128 = 9_007_199_254_740_991;
  let clean_full: String = text.chars().filter(|ch| *ch != '_').collect();
  let clean: String = clean_full
    .strip_prefix('-')
    .or_else(|| clean_full.strip_prefix('+'))
    .unwrap_or(&clean_full)
    .to_owned();
  if clean.ends_with('n') {
    return false;
  }
  let lower = clean.to_ascii_lowercase();
  let parsed = if let Some(hex) = lower.strip_prefix("0x") {
    u128::from_str_radix(hex, 16).ok()
  } else if let Some(bin) = lower.strip_prefix("0b") {
    u128::from_str_radix(bin, 2).ok()
  } else if let Some(oct) = lower.strip_prefix("0o") {
    u128::from_str_radix(oct, 8).ok()
  } else if clean.chars().all(|ch| ch.is_ascii_digit()) && !clean.is_empty() {
    clean.parse::<u128>().ok()
  } else {
    return false;
  };
  parsed.is_none_or(|value| value > MAX_SAFE)
}
