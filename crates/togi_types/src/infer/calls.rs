use super::{
  ArgContext,
  ArgRef,
  CallArg,
  Checker,
  ConstructorKind,
  Expr,
  ExprId,
  HirTypeId,
  IssueAt,
  ResolvedExpr,
  TYPE_MISMATCH_CODE,
  Type,
  TypeData,
  TypeIssue,
};

impl Checker<'_> {
  pub(super) fn infer_call(
    &mut self,
    call_id: ExprId,
    callee: ExprId,
    args: &[CallArg],
    type_args: &[HirTypeId],
    expected: Option<&Type>,
  ) -> Type {
    let arg_refs: Vec<ArgRef> = args
      .iter()
      .map(|arg| match arg {
        CallArg::Positional(id) => ArgRef {
          expr: *id,
          named: None,
          spread: false,
        },
        CallArg::Named { key, value } => ArgRef {
          expr: *value,
          named: Some(key.clone()),
          spread: false,
        },
        CallArg::Spread(id) => ArgRef {
          expr: *id,
          named: None,
          spread: true,
        },
      })
      .collect();
    self.apply_call(call_id, callee, &arg_refs, type_args, expected)
  }

  pub(super) fn apply_call(
    &mut self,
    call_id: ExprId,
    callee: ExprId,
    arg_refs: &[ArgRef],
    type_args: &[HirTypeId],
    expected: Option<&Type>,
  ) -> Type {
    if let Some(ResolvedExpr::Constructor(target)) = self.resolved_exprs.get(&callee).cloned() {
      // A bare variant several enums provide: the expected type of
      // the whole call is what chooses among the candidates
      // (ADR-0023); a qualified or unique constructor records no
      // candidates and is used as resolved.
      let target = if let Some(candidates) = self.expr_candidates.get(&callee).cloned() {
        let name = target.name.as_str();
        let chosen = self.choose_variant(&candidates, expected, IssueAt::Expr(callee), name);
        self.expr_choices.insert(callee, chosen.clone());
        chosen
      } else {
        target
      };
      let segments = self.path_segments(callee);
      let result = self.constructor_call(call_id, &target, &segments, arg_refs, expected);
      if target.kind == ConstructorKind::Some
        && let Some(inner) = result.option_inner()
      {
        self.some_payloads.insert(call_id, inner);
      }
      return result;
    }
    if let Some(ResolvedExpr::Never(_)) = self.resolved_exprs.get(&callee) {
      for arg in arg_refs {
        let _ = self.infer(arg.expr, None);
      }
      return Type::never();
    }
    // An effect operation call (`log(…)` performs `Log.log`).
    if let Some(ResolvedExpr::Operation(target)) = self.resolved_exprs.get(&callee).cloned() {
      return self.apply_operation(call_id, callee, &target, arg_refs);
    }
    // A qualified method path (`Shape::area(…)`).
    if let Some(ResolvedExpr::Method(target)) = self.resolved_exprs.get(&callee).cloned() {
      return self.apply_method_path(call_id, callee, &target, arg_refs, type_args);
    }
    // A derived associated function (`User::encode(…)`, ADR-0009).
    if let Some(ResolvedExpr::Derived(target)) = self.resolved_exprs.get(&callee).cloned() {
      return self.apply_derived(call_id, callee, &target, arg_refs);
    }
    // The `inspect(value, expected)` built-in (ADR-0032).
    if matches!(
      self.resolved_exprs.get(&callee),
      Some(ResolvedExpr::InspectBuiltin)
    ) {
      return self.apply_inspect(call_id, callee, arg_refs);
    }
    // The built-in associated constructors (`Map::new()` /
    // `Set::new()`, ADR-0024's native collections).
    if let Some(ResolvedExpr::BuiltinNew(name)) = self.resolved_exprs.get(&callee).cloned() {
      return self.apply_builtin_new(call_id, callee, &name, arg_refs, type_args);
    }
    // The built-in `decode::<T>(raw)` (ADR-0009's inline form): a bare
    // `decode` name resolution did not bind (a local or module-level
    // `decode` shadows it and takes the ordinary paths below).
    if let Some(result) = self.apply_decode_builtin(call_id, callee, arg_refs, type_args) {
      return result;
    }
    // A turbofish pins a generic function's type arguments instead of
    // inferring them from the arguments.
    if !type_args.is_empty()
      && let Some(result) = self.apply_turbofish(call_id, callee, arg_refs, type_args)
    {
      return result;
    }
    // A member callee: infer the receiver once. A user method on a
    // nominal receiver wins over the intrinsic and built-in tables
    // (and over a same-named field of function type, for calls); a
    // built-in collection member (the spec table) applies leniently
    // — JavaScript's optional trailing arguments may simply be absent.
    if let Some(Expr::Member { object, name }) = self.body.exprs.get(callee.index()).cloned() {
      let object_ty = self.infer(object, None);
      if let Some(result) = self.apply_method_member(
        call_id, callee, object, &name, &object_ty, arg_refs, type_args,
      ) {
        return result;
      }
      if let Some(result) =
        self.apply_intrinsic(call_id, callee, &name, &object_ty, arg_refs, expected)
      {
        return result;
      }
      if let Some(fn_ty) = self.member_function_type(&object_ty, &name) {
        self.expr_types.insert(callee, fn_ty.clone());
        return self.apply_builtin_member(call_id, &fn_ty, arg_refs);
      }
      self.check_no_field(callee, &object_ty, &name);
      let member_ty = self.member_result(&object_ty, &name);
      self.expr_types.insert(callee, member_ty.clone());
      return self.apply_function(call_id, callee, &member_ty, arg_refs, None);
    }
    // A directly applied closure: see `apply_direct_closure`.
    if type_args.is_empty()
      && let Some(result) = self.apply_direct_closure(call_id, callee, arg_refs, expected)
    {
      return result;
    }
    // A pipe reuses this with the left value already inferred; a plain
    // call infers the callee here.
    let segments = self.path_segments(callee);
    let context = self
      .resolve_callee_signature(&segments)
      .map(|(sig, _)| ArgContext::from_signature(&sig, sig.name.clone()));
    let callee_ty = self.infer(callee, None);
    self.apply_function(call_id, callee, &callee_ty, arg_refs, context.as_ref())
  }

  /// Applies a directly applied closure (`(x => …)(lhs)`, which is
  /// also how a pipe segment `lhs |> x => …` and a lifted segment
  /// `lhs |> _.method(…)` lower), when every parameter is
  /// unannotated and every argument is positional: infer the
  /// arguments first and hand their types to the closure as its
  /// expected parameter types, so the body is checked against known
  /// types. Inferring the closure first would leave an unannotated
  /// parameter unconstrained while its body is checked —
  /// `x.map(…)` on a fresh variable then defaults to `Option::map`.
  /// `None` (the caller falls back to the ordinary path) for any
  /// other callee or argument shape.
  pub(super) fn apply_direct_closure(
    &mut self,
    call_id: ExprId,
    callee: ExprId,
    arg_refs: &[ArgRef],
    expected: Option<&Type>,
  ) -> Option<Type> {
    if !arg_refs
      .iter()
      .all(|arg| arg.named.is_none() && !arg.spread)
    {
      return None;
    }
    let Expr::Closure {
      params,
      return_type,
      effects,
      body,
    } = self.body.exprs.get(callee.index()).cloned()?
    else {
      return None;
    };
    if !params.iter().all(|param| param.ty.is_none()) {
      return None;
    }
    let arg_tys: Vec<Type> = arg_refs
      .iter()
      .map(|arg| self.infer(arg.expr, None))
      .collect();
    if params.len() != arg_tys.len() {
      self.issues.push(TypeIssue::new(
        TYPE_MISMATCH_CODE,
        format!(
          "expected {} arguments, found {}",
          params.len(),
          arg_tys.len()
        ),
        IssueAt::Expr(call_id),
      ));
    }
    let ret_ty = expected.cloned().unwrap_or_else(|| self.fresh());
    let expected_fn = Type::function_with_effects(arg_tys, ret_ty, self.fresh_callback_row());
    let callee_ty = self.infer_closure(
      callee,
      &params,
      return_type,
      effects.as_deref(),
      body,
      Some(&expected_fn),
    );
    self.expr_types.insert(callee, callee_ty.clone());
    if let Some(row) = callee_ty.effect_row() {
      self.call_rows.insert(call_id, row.clone());
      self.add_row(&row, call_id);
    }
    Some(match callee_ty.data() {
      TypeData::Function { ret, .. } => (**ret).clone(),
      _ => Type::extern_(),
    })
  }
}
