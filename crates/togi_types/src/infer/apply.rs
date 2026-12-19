use super::{
  ArgContext,
  ArgRef,
  BTreeSet,
  Checker,
  EffectRow,
  Expr,
  ExprId,
  HirTypeId,
  IssueAt,
  Item,
  ItemId,
  SourceFile,
  TYPE_MISMATCH_CODE,
  Type,
  TypeData,
  TypeIssue,
  contains_unknown,
  fn_effect_row,
  fn_return_type,
  is_pure_extern_callee,
  item_signature,
  native_js_app,
};

impl Checker<'_> {
  /// Resolves a turbofish call (`id::<String>(…)`) to its function's
  /// signature with the written type arguments pinned. `None` when the
  /// callee is no plain (local or imported) function — the generic
  /// path then applies (methods on nominal types arrive in ticket 05).
  pub(super) fn apply_turbofish(
    &mut self,
    call_id: ExprId,
    callee: ExprId,
    arg_refs: &[ArgRef],
    type_args: &[HirTypeId],
  ) -> Option<Type> {
    let segments = self.path_segments(callee);
    let (sig, origin_item) = self.resolve_callee_signature(&segments)?;
    if type_args.len() != sig.generic_params.len() {
      let expected = sig.generic_params.len();
      self.issues.push(TypeIssue::new(
        TYPE_MISMATCH_CODE,
        format!(
          "expected {expected} type argument{}, found {}",
          if expected == 1 { "" } else { "s" },
          type_args.len()
        ),
        IssueAt::Expr(call_id),
      ));
      return None;
    }
    let given: Vec<Type> = type_args
      .iter()
      .map(|id| self.body_type(*id, false, IssueAt::Expr(call_id)))
      .collect();
    let inferred_ret = origin_item.and_then(|(origin_file, item)| {
      if sig.return_type.is_some() {
        None
      } else {
        fn_return_type(self.db, self.package, origin_file, item)
          .filter(|ret| !contains_unknown(ret))
      }
    });
    let row = origin_item.and_then(|(origin_file, item)| {
      if sig.effects.is_some() {
        None
      } else {
        Some(fn_effect_row(self.db, self.package, origin_file, item))
      }
    });
    let fn_ty = self.instantiate_signature(&sig, inferred_ret.as_ref(), row.as_ref(), Some(&given));
    self.expr_types.insert(callee, fn_ty.clone());
    let context = ArgContext::from_signature(&sig, sig.name.clone());
    Some(self.apply_function(call_id, callee, &fn_ty, arg_refs, Some(&context)))
  }

  /// The signature a plain callee path names: a same-module function
  /// (with its item, for inferred returns), an imported function, or a
  /// namespace-qualified imported function. A locally bound name
  /// shadows all of these and resolves to `None`.
  pub(super) fn resolve_callee_signature(
    &self,
    segments: &[String],
  ) -> Option<(crate::signatures::FnSignature, Option<(SourceFile, ItemId)>)> {
    let first = segments.first()?;
    if self.scopes.iter().any(|scope| scope.contains_key(first)) {
      return None;
    }
    match segments {
      [name] => {
        for item in &self.tree.items {
          if let Item::Function(fn_item) = item
            && fn_item.name == *name
            && !fn_item.is_method()
          {
            let sig = item_signature(self.db, self.package, self.file, fn_item.id);
            return Some((sig, Some((self.file, fn_item.id))));
          }
        }
        self.imported_signature(name)
      },
      [namespace, exported] => {
        let module = crate::signatures::namespace_module(
          self.db,
          self.package,
          &self.tree,
          self.file,
          namespace,
        )?;
        let (origin_file, origin_name) = crate::signatures::export_origin(
          self.db,
          self.package,
          module,
          exported,
          &mut BTreeSet::new(),
        )?;
        let origin_tree = togi_hir::module_item_tree(self.db, origin_file);
        for item in &origin_tree.items {
          if let Item::Function(fn_item) = item
            && fn_item.name == origin_name
            && !fn_item.is_method()
          {
            let sig = item_signature(self.db, self.package, origin_file, fn_item.id);
            return Some((sig, Some((origin_file, fn_item.id))));
          }
        }
        None
      },
      _ => None,
    }
  }

  pub(super) fn apply_function(
    &mut self,
    call_id: ExprId,
    callee: ExprId,
    callee_ty: &Type,
    arg_refs: &[ArgRef],
    context: Option<&ArgContext>,
  ) -> Type {
    let pruned = self.resolve(callee_ty);
    match pruned.data().clone() {
      TypeData::Function {
        params,
        ret,
        effects: row,
      } => {
        self.call_rows.insert(call_id, row.clone());
        let has_spread = arg_refs.iter().any(|arg| arg.spread);
        if !has_spread && params.len() != arg_refs.len() {
          self.issues.push(TypeIssue::new(
            TYPE_MISMATCH_CODE,
            format!(
              "expected {} arguments, found {}",
              params.len(),
              arg_refs.len()
            ),
            IssueAt::Expr(call_id),
          ));
        }
        for (index, arg) in arg_refs.iter().enumerate() {
          if arg.spread {
            let _ = self.infer(arg.expr, None);
          } else if let Some(expected) = params.get(index) {
            let expected = expected.clone();
            let before = self.issues.len();
            let found = self.infer(arg.expr, Some(&expected));
            self.capture_argument_mismatch(arg.expr, &expected, &found);
            // Label a mismatch at this argument with the parameter
            // it was checked against, when the callee's signature
            // names it: "expected String, found Int (parameter
            // `name` of `greet`)".
            if let Some(context) = context
              && let Some(param) = context.params.get(index)
            {
              for issue in &mut self.issues[before ..] {
                if issue.at == IssueAt::Expr(arg.expr)
                  && issue.code == TYPE_MISMATCH_CODE
                  && issue.message.starts_with("expected ")
                {
                  issue.message = format!(
                    "{} (parameter `{param}` of `{}`)",
                    issue.message, context.callee
                  );
                }
              }
            }
          } else {
            let _ = self.infer(arg.expr, None);
          }
        }
        // The callee's row is performed by the call (after argument
        // checking, so row variables the arguments pinned are read
        // in their bound form).
        self.add_row(&row, call_id);
        (*ret).clone()
      },
      TypeData::Var(id) => {
        let params: Vec<Type> = arg_refs.iter().map(|_| self.fresh()).collect();
        let ret = self.fresh();
        let fn_ty = Type::function(params, ret.clone());
        let _ = self.bind_var(id, &fn_ty);
        for arg in arg_refs {
          let _ = self.infer(arg.expr, None);
        }
        ret
      },
      // ADR-0004: `Unknown` is deliberately not this arm — an
      // undecoded value cannot be called; it falls through to the
      // type-mismatch arm below. `Extern` keeps the interim hole.
      TypeData::Extern => {
        for arg in arg_refs {
          let _ = self.infer(arg.expr, None);
        }
        // Every call on an `Extern` value performs `Js`, except the
        // pure built-in list (one table: `is_pure_extern_callee`).
        if pruned.is_extern() && !is_pure_extern_callee(&self.path_segments(callee)) {
          self.add_effect(native_js_app(), call_id);
        }
        self.call_rows.insert(call_id, EffectRow::empty());
        Type::extern_()
      },
      _ => {
        for arg in arg_refs {
          let _ = self.infer(arg.expr, None);
        }
        self.issues.push(TypeIssue::new(
          TYPE_MISMATCH_CODE,
          format!("expected a function, found {}", pruned.print_abbreviated()),
          IssueAt::Expr(callee),
        ));
        Type::extern_()
      },
    }
  }

  /// Reports a synthetic `_` capture (`$capture => …`) passed where a
  /// non-function is expected: the capture lifted the innermost call
  /// argument, so it can never satisfy this parameter — and a
  /// closure's expected-type check is otherwise skipped, leaving
  /// only a confusing downstream mismatch. Names the trap and the
  /// two spellings that mean what the writer most likely meant.
  pub(super) fn capture_argument_mismatch(&mut self, arg: ExprId, expected: &Type, found: &Type) {
    let is_capture = matches!(
      self.body.exprs.get(arg.index()),
      Some(Expr::Closure { params, .. })
        if params.len() == 1 && params[0].name == "$capture" && params[0].ty.is_none()
    );
    if !is_capture {
      return;
    }
    let expected_pruned = self.resolve(expected);
    let found_pruned = self.resolve(found);
    let expected_is_function = matches!(
      expected_pruned.data(),
      TypeData::Function { .. } | TypeData::Var(_) | TypeData::Extern | TypeData::Unknown
    );
    if !expected_is_function && matches!(found_pruned.data(), TypeData::Function { .. }) {
      self.issues.push(TypeIssue::new(
        TYPE_MISMATCH_CODE,
        format!(
          "expected {}, found {} from a `_` capture; a `_` lifts \
           only the innermost call argument, so this capture is \
           the argument to the inner call, not the outer one — \
           write an explicit arrow `x => f(..., x.field)` or \
           compose it with the outer call as `_.field >> f(..., _)`",
          expected_pruned.print_abbreviated(),
          found_pruned.print_abbreviated(),
        ),
        IssueAt::Expr(arg),
      ));
    }
  }
}
