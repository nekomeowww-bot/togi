use super::{
  ArgRef,
  Checker,
  EffectRow,
  EffectVar,
  ExprId,
  IntrinsicCall,
  IssueAt,
  TYPE_MISMATCH_CODE,
  Type,
  TypeData,
  TypeIssue,
};

impl Checker<'_> {
  /// Infers one argument of an intrinsic method call against its
  /// expected type; a missing or spread argument infers unchecked.
  pub(super) fn intrinsic_arg(
    &mut self,
    args: &[ArgRef],
    index: usize,
    expected: Option<&Type>,
  ) -> Type {
    match args.get(index) {
      Some(arg) if !arg.spread => self.infer(arg.expr, expected),
      Some(arg) => self.infer(arg.expr, None),
      None => expected.cloned().unwrap_or_else(|| self.fresh()),
    }
  }

  /// The payload type an expected `Option`/`Result` would pin for
  /// a method whose result is an `Option`/`Result` (the `U` in
  /// `map`/`andThen`), when the call site wrote one.
  pub(super) fn expected_inner(&self, expected: Option<&Type>, is_result: bool) -> Option<Type> {
    let expected = self.resolve(expected?);
    if is_result {
      expected.result_args().map(|(ok, _)| ok)
    } else {
      expected.option_inner()
    }
  }

  /// Types a call to an `Option`/`Result` intrinsic method
  /// (ADR-0024 names, the spec's list): the receiver's type picks
  /// the method table, `Option<T>` methods are separate from
  /// `Result<T, E>` ones, and the call is recorded for codegen's
  /// inline emission. `None` when the name is no intrinsic, when
  /// `map` belongs to a collection receiver, or when the receiver
  /// is `Extern` (the interim hole: an ordinary member call,
  /// unchecked), except the `isSome`/`isNone` predicates, which an
  /// `Extern` receiver takes as the G3 nullable-domain guards
  /// (`Option<Extern>`): recorded as intrinsics returning `Bool`,
  /// so codegen emits the loose `!= null`/`== null` test that is
  /// correct for a JavaScript `null` (and an `undefined` absence).
  /// An `Unknown` receiver is rejected instead
  /// (ADR-0004). A variable receiver binds to the table the
  /// method name (or an expected `Option`/`Result` result) calls
  /// for; an ambiguous method defaults to `Option`, as `?` does.
  #[allow(
    clippy::too_many_lines,
    reason = "receiver classification plus the two method tables' shared framing"
  )]
  pub(super) fn apply_intrinsic(
    &mut self,
    call_id: ExprId,
    callee: ExprId,
    name: &str,
    object_ty: &Type,
    arg_refs: &[ArgRef],
    expected: Option<&Type>,
  ) -> Option<Type> {
    const ZERO_ARG: [&str; 7] = ["isSome", "isNone", "isOk", "isErr", "ok", "err", "unwrap"];
    let is_intrinsic = matches!(
      name,
      "unwrapOr"
        | "unwrapOrElse"
        | "expect"
        | "map"
        | "andThen"
        | "orElse"
        | "okOr"
        | "mapErr"
        | "ok"
        | "err"
    ) || ZERO_ARG.contains(&name);
    if !is_intrinsic {
      return None;
    }
    let pruned = self.resolve(object_ty);
    let result_only = matches!(name, "isOk" | "isErr" | "ok" | "err" | "mapErr");
    let option_only = matches!(name, "isSome" | "isNone" | "okOr");
    let (is_result, ok_ty, err_ty): (bool, Type, Option<Type>) =
      if let Some(inner) = pruned.option_inner() {
        (false, inner, None)
      } else if let Some((ok, err)) = pruned.result_args() {
        (true, ok, Some(err))
      } else if matches!(pruned.data(), TypeData::Unknown) {
        // ADR-0004: an undecoded `Unknown` receiver has no
        // Option/Result methods — decode it into a concrete type
        // first instead of falling through to the unchecked hole.
        self.issues.push(TypeIssue::new(
          TYPE_MISMATCH_CODE,
          format!(
            "`{name}` is an Option/Result method, found {}",
            pruned.print_abbreviated()
          ),
          IssueAt::Expr(callee),
        ));
        for arg in arg_refs {
          let _ = self.infer(arg.expr, None);
        }
        return Some(Type::extern_());
      } else if matches!(pruned.data(), TypeData::Extern) && matches!(name, "isSome" | "isNone") {
        // G3(c): the predicate guards on a nullable extern value.
        (false, Type::extern_(), None)
      } else if matches!(pruned.data(), TypeData::Extern)
        || name == "map" && !matches!(pruned.data(), TypeData::Var(_))
      {
        // The opaque hole, and `map` on a collection receiver
        // (an ordinary JavaScript call, handled by the caller).
        return None;
      } else if let TypeData::Var(id) = pruned.data() {
        let id = *id;
        let from_expected = !result_only
          && matches!(name, "map" | "andThen" | "orElse")
          && expected.is_some_and(|ty| self.resolve(ty).result_args().is_some());
        let ok = self.fresh();
        if result_only || from_expected {
          let err = self.fresh();
          let _ = self.bind_var(id, &Type::result(ok.clone(), err.clone()));
          (true, ok, Some(err))
        } else {
          let _ = self.bind_var(id, &Type::option(ok.clone()));
          (false, ok, None)
        }
      } else {
        self.issues.push(TypeIssue::new(
          TYPE_MISMATCH_CODE,
          format!(
            "`{name}` is an Option/Result method, found {}",
            pruned.print_abbreviated()
          ),
          IssueAt::Expr(callee),
        ));
        for arg in arg_refs {
          let _ = self.infer(arg.expr, None);
        }
        return Some(Type::extern_());
      };
    self.intrinsic_calls.insert(call_id, IntrinsicCall {
      method: name.to_owned(),
      is_result,
    });
    if (option_only && is_result) || (result_only && !is_result) {
      let (owner, other) = if is_result {
        ("Result", "an Option")
      } else {
        ("Option", "a Result")
      };
      self.issues.push(TypeIssue::new(
        TYPE_MISMATCH_CODE,
        format!("`{name}` is a {owner} method, not {other} value"),
        IssueAt::Expr(callee),
      ));
      for arg in arg_refs {
        let _ = self.infer(arg.expr, None);
      }
      return Some(Type::extern_());
    }
    let arity = usize::from(!ZERO_ARG.contains(&name));
    if arg_refs.len() != arity {
      self.issues.push(TypeIssue::new(
        TYPE_MISMATCH_CODE,
        format!("expected {arity} arguments, found {}", arg_refs.len()),
        IssueAt::Expr(call_id),
      ));
    }
    let (param, ret) = if is_result {
      let err = err_ty.unwrap_or_else(Type::unknown);
      self.result_intrinsic(name, &ok_ty, &err, arg_refs, expected)
    } else {
      self.option_intrinsic(name, &ok_ty, arg_refs, expected)
    };
    // The intrinsic itself is pure (spec), but a callback it invokes
    // performs its own effects here.
    if let Some(param_ty) = &param
      && let Some(row) = self.resolve(param_ty).effect_row()
    {
      self.add_row(&row, call_id);
    }
    let params = param.map_or_else(Vec::new, |param| vec![param]);
    self
      .expr_types
      .insert(callee, Type::function(params, ret.clone()));
    Some(ret)
  }

  /// A fresh row variable row for an effect-polymorphic callback.
  pub(super) fn fresh_callback_row(&mut self) -> EffectRow {
    EffectRow {
      effects: Vec::new(),
      vars: vec![EffectVar::Var(self.fresh_row_var())],
    }
  }

  /// An intrinsic callback type: effect-polymorphic (a fresh row
  /// variable), like the built-in collection callbacks.
  pub(super) fn callback_type(&mut self, params: Vec<Type>, ret: Type) -> Type {
    let row = self.fresh_callback_row();
    Type::function_with_effects(params, ret, row)
  }

  /// The `Option<T>` intrinsic method tables: each arm infers the
  /// (at most one) argument against the type the method dictates
  /// and returns the argument type and the result type.
  pub(super) fn option_intrinsic(
    &mut self,
    name: &str,
    ok_ty: &Type,
    arg_refs: &[ArgRef],
    expected: Option<&Type>,
  ) -> (Option<Type>, Type) {
    match name {
      "unwrapOr" => {
        self.intrinsic_arg(arg_refs, 0, Some(ok_ty));
        (Some(ok_ty.clone()), ok_ty.clone())
      },
      "unwrapOrElse" => {
        let fn_ty = self.callback_type(Vec::new(), ok_ty.clone());
        self.intrinsic_arg(arg_refs, 0, Some(&fn_ty));
        (Some(fn_ty), ok_ty.clone())
      },
      "map" => {
        let out = self
          .expected_inner(expected, false)
          .unwrap_or_else(|| self.fresh());
        let fn_ty = self.callback_type(vec![ok_ty.clone()], out.clone());
        self.intrinsic_arg(arg_refs, 0, Some(&fn_ty));
        (Some(fn_ty), Type::option(out))
      },
      "andThen" => {
        let out = self
          .expected_inner(expected, false)
          .unwrap_or_else(|| self.fresh());
        let fn_ty = self.callback_type(vec![ok_ty.clone()], Type::option(out.clone()));
        self.intrinsic_arg(arg_refs, 0, Some(&fn_ty));
        (Some(fn_ty), Type::option(out))
      },
      "orElse" => {
        let fn_ty = self.callback_type(Vec::new(), Type::option(ok_ty.clone()));
        self.intrinsic_arg(arg_refs, 0, Some(&fn_ty));
        (Some(fn_ty), Type::option(ok_ty.clone()))
      },
      "expect" => {
        let message = Type::string();
        self.intrinsic_arg(arg_refs, 0, Some(&message));
        (Some(message), ok_ty.clone())
      },
      "okOr" => {
        let err = match expected {
          Some(ty) => self
            .resolve(ty)
            .result_args()
            .map_or_else(|| self.fresh(), |(_, err)| err),
          None => self.fresh(),
        };
        self.intrinsic_arg(arg_refs, 0, Some(&err));
        (Some(err.clone()), Type::result(ok_ty.clone(), err))
      },
      "isSome" | "isNone" => (None, Type::bool_()),
      _ => (None, ok_ty.clone()),
    }
  }

  /// The `Result<T, E>` intrinsic method tables: `map` transforms
  /// the `Ok` value, `mapErr` the error, `ok`/`err` project to
  /// `Option`, and the rest mirror `Option`'s payload rules.
  pub(super) fn result_intrinsic(
    &mut self,
    name: &str,
    ok_ty: &Type,
    err_ty: &Type,
    arg_refs: &[ArgRef],
    expected: Option<&Type>,
  ) -> (Option<Type>, Type) {
    match name {
      "unwrapOr" => {
        self.intrinsic_arg(arg_refs, 0, Some(ok_ty));
        (Some(ok_ty.clone()), ok_ty.clone())
      },
      "unwrapOrElse" => {
        let fn_ty = self.callback_type(vec![err_ty.clone()], ok_ty.clone());
        self.intrinsic_arg(arg_refs, 0, Some(&fn_ty));
        (Some(fn_ty), ok_ty.clone())
      },
      "map" => {
        let out = self
          .expected_inner(expected, true)
          .unwrap_or_else(|| self.fresh());
        let fn_ty = self.callback_type(vec![ok_ty.clone()], out.clone());
        self.intrinsic_arg(arg_refs, 0, Some(&fn_ty));
        (Some(fn_ty), Type::result(out, err_ty.clone()))
      },
      "mapErr" => {
        let out = expected
          .and_then(|ty| self.resolve(ty).result_args())
          .map_or_else(|| self.fresh(), |(_, err)| err);
        let fn_ty = self.callback_type(vec![err_ty.clone()], out.clone());
        self.intrinsic_arg(arg_refs, 0, Some(&fn_ty));
        (Some(fn_ty), Type::result(ok_ty.clone(), out))
      },
      "andThen" => {
        let out = self
          .expected_inner(expected, true)
          .unwrap_or_else(|| self.fresh());
        let fn_ty = self.callback_type(
          vec![ok_ty.clone()],
          Type::result(out.clone(), err_ty.clone()),
        );
        self.intrinsic_arg(arg_refs, 0, Some(&fn_ty));
        (Some(fn_ty), Type::result(out, err_ty.clone()))
      },
      "orElse" => {
        let out = expected
          .and_then(|ty| self.resolve(ty).result_args())
          .map_or_else(|| self.fresh(), |(_, err)| err);
        let fn_ty = self.callback_type(
          vec![err_ty.clone()],
          Type::result(ok_ty.clone(), out.clone()),
        );
        self.intrinsic_arg(arg_refs, 0, Some(&fn_ty));
        (Some(fn_ty), Type::result(ok_ty.clone(), out))
      },
      "expect" => {
        let message = Type::string();
        self.intrinsic_arg(arg_refs, 0, Some(&message));
        (Some(message), ok_ty.clone())
      },
      "ok" => (None, Type::option(ok_ty.clone())),
      "err" => (None, Type::option(err_ty.clone())),
      "isOk" | "isErr" => (None, Type::bool_()),
      _ => (None, ok_ty.clone()),
    }
  }
}
