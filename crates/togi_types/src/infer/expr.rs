use super::{
  BTreeSet,
  Checker,
  ConstructorKind,
  Expr,
  ExprId,
  IssueAt,
  JsxAttribute,
  MAX_DEPTH,
  NO_FIELD_CODE,
  NO_METHOD_CODE,
  ResolvedExpr,
  Type,
  TypeData,
  TypeIssue,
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
    self.expr_types.insert(id, result.clone());
    if !handled
      && let Some(expected_ty) = expected
      && !self.assignable(expected_ty, &result)
    {
      self.mismatch(IssueAt::Expr(id), expected_ty, &result);
    }
    result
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
    if let Some(result) = self.infer_simple(expr, expected) {
      return result;
    }
    if let Some(result) = self.infer_postfix(id, expr, expected) {
      return result;
    }
    match expr {
      Expr::Name(name) => {
        let ty = self.lookup(name).unwrap_or_else(|| self.fresh());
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
