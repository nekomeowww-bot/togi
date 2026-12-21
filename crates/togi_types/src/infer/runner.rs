use super::{
  BTreeMap,
  BTreeSet,
  BindingType,
  Body,
  BodyTypes,
  Checker,
  Db,
  DeclKey,
  EFFECT_NAME_CLASH_CODE,
  EffectFrame,
  EffectRow,
  ExprId,
  FxHashSet,
  IssueAt,
  Item,
  ItemId,
  MISSING_AWAIT_CODE,
  Package,
  PatternId,
  RECURSIVE_INFERENCE_CODE,
  SourceFile,
  Type,
  TypeIssue,
  UNHANDLED_EFFECT_CODE,
  collect_function_rows,
  contract_impure_form,
  effect_name_clash,
  item_signature,
};

impl<'a> Checker<'a> {
  pub(super) fn new(
    db: &'a dyn Db,
    package: Package,
    file: SourceFile,
    item: ItemId,
    body: &Body,
  ) -> Self {
    let tree = togi_hir::module_item_tree(db, file);
    let signature = item_signature(db, package, file, item);
    let resolved = togi_hir::resolve_body(db, package, file, item);
    Self {
      db,
      package,
      file,
      item_id: item,
      body: body.clone(),
      tree,
      signature,
      resolved_exprs: resolved.exprs.into_iter().collect(),
      resolved_patterns: resolved.patterns.into_iter().collect(),
      expr_candidates: resolved.expr_candidates.into_iter().collect(),
      pattern_candidates: resolved.pattern_candidates.into_iter().collect(),
      expr_choices: BTreeMap::new(),
      pattern_choices: BTreeMap::new(),
      exhaustive_matches: BTreeSet::new(),
      propagates: BTreeMap::new(),
      propagate_checks: Vec::new(),
      intrinsic_calls: BTreeMap::new(),
      some_payloads: BTreeMap::new(),
      decode_calls: BTreeMap::new(),
      method_calls: BTreeMap::new(),
      method_values: BTreeMap::new(),
      useful_active: FxHashSet::default(),
      subs: BTreeMap::new(),
      next_var: 0,
      row_subs: BTreeMap::new(),
      next_row_var: 0,
      instantiate_row_vars: BTreeMap::new(),
      effect_frames: Vec::new(),
      pending_async: BTreeSet::new(),
      call_rows: BTreeMap::new(),
      effect_uses: Vec::new(),
      handle_effects: BTreeMap::new(),
      ctl_handle_effects: BTreeMap::new(),
      effect_mismatch_extra: None,
      scc_overrides: None,
      scopes: vec![BTreeMap::new()],
      scope_binding_marks: Vec::new(),
      owned_scope_depths: Vec::new(),
      dead_binding_ranges: Vec::new(),
      issues: Vec::new(),
      expr_types: BTreeMap::new(),
      pattern_types: BTreeMap::new(),
      param_patterns: body
        .params
        .iter()
        .filter_map(|param| param.pattern)
        .collect(),
      bindings: Vec::new(),
      return_stack: Vec::new(),
      depth: 0,
      module_lets: BTreeMap::new(),
      sccs: None,
    }
  }

  /// Seeds the outermost scope with the function's parameters (their
  /// signature types; a missing annotation is a fresh variable so the
  /// body can still be checked) and reports `togi/recursive-inference`
  /// for a private function in a recursive call-graph cycle, whose
  /// return type cannot be inferred (ADR-0003). Exported functions
  /// already get `togi/missing-return-type` from their signature, so
  /// they are exempt. Returns the parameter variables in declaration
  /// order (their pruned types feed the `togi/missing-annotation` fix).
  pub(super) fn seed_function_params(&mut self) -> Vec<Type> {
    let mut param_vars: Vec<Type> = Vec::new();
    for param in self.signature.params.clone() {
      let ty = param.ty.unwrap_or_else(|| self.fresh());
      if let Some(scope) = self.scopes.first_mut() {
        scope.insert(param.name, ty.clone());
      }
      param_vars.push(ty);
    }
    if self.signature.return_type.is_none()
      && !self.signature.exported
      && self.in_same_cyclic_scc(self.item_id)
    {
      let name = self.signature.name.clone();
      self.issues.push(TypeIssue::new(
        RECURSIVE_INFERENCE_CODE,
        format!("function `{name}` is recursive and needs a return type"),
        IssueAt::Item,
      ));
    }
    param_vars
  }

  /// Checks `#[invariant(...)]` clauses on `while` loops (ADR-0029):
  /// each must be a pure `Bool` expression, exactly like a
  /// `#[requires(...)]` clause (same diagnostics:
  /// `togi/type-mismatch` for a non-`Bool` invariant,
  /// `togi/contract-effect` for an impure one). The effect frame,
  /// pending-async set and deferred `?` checks are snapshotted and
  /// restored around each clause, so an invariant's effects never
  /// join the body's own row.
  ///
  /// Called after the body's statements and tail have been processed,
  /// so the scope still holds the parameters and the body's own
  /// top-level `let`s — the closest available approximation to the
  /// scope at each loop statement (resolution itself already checks
  /// names in the exact loop scope). A name that only exists in an
  /// exited block or closure scope falls back to a fresh variable,
  /// as an ordinary unresolved name does during inference; the
  /// `Bool` expectation still catches non-`Bool` invariants there.
  pub(super) fn check_loop_invariants(&mut self) {
    if self.body.loop_invariants.is_empty() {
      return;
    }
    let bool_ty = Type::bool_();
    for invariant in self.body.loop_invariants.clone() {
      let frame_before = self.effect_frames.clone();
      let pending_before = self.pending_async.clone();
      let propagates_before = self.propagate_checks.len();
      let effect_uses_before = self.effect_uses.len();
      let impure_form = contract_impure_form(&self.body, invariant.expr);
      let _ = self.infer(invariant.expr, Some(&bool_ty));
      let frame_after = self.effect_frames.first().cloned().unwrap_or_default();
      let frame_before_head = frame_before.first().cloned().unwrap_or_default();
      let performed_effects = frame_after.effects.len() > frame_before_head.effects.len()
        || frame_after.vars.len() > frame_before_head.vars.len();
      let impure = impure_form
        || performed_effects
        || self.propagate_checks.len() > propagates_before
        || self.effect_uses.len() > effect_uses_before;
      self.effect_frames = frame_before;
      self.pending_async = pending_before;
      self.propagate_checks.truncate(propagates_before);
      if impure {
        self.issues.push(TypeIssue::new(
          "togi/contract-effect",
          "`#[invariant(...)]` loop invariant must be pure: specifications \
           may not perform effects",
          IssueAt::Expr(invariant.expr),
        ));
      }
    }
  }

  #[allow(
    clippy::too_many_lines,
    reason = "the whole-body driver: seed, statements, tail, prune"
  )]
  pub(super) fn run(&mut self) -> BodyTypes {
    self.effect_frames.push(EffectFrame::default());
    let is_function = matches!(
      self.tree.items.get(self.item_id.index()),
      Some(Item::Function(_))
    );
    let expected_ret: Option<Type> = if is_function {
      Some(
        self
          .signature
          .return_type
          .clone()
          .unwrap_or_else(|| self.fresh()),
      )
    } else {
      None
    };
    if let Some(ret) = &expected_ret {
      self.return_stack.push(ret.clone());
    }
    let param_vars = if is_function {
      self.seed_function_params()
    } else {
      Vec::new()
    };
    if is_function {
      self.check_contracts();
      self.check_refinements();
      self.check_termination();
    }
    self.hoist_local_fns(&self.body.statements.clone());
    for statement in self.body.statements.clone() {
      self.process_statement(&statement);
    }
    let mut return_type = expected_ret.clone();
    if let Some(tail) = self.body.tail {
      if is_function && self.signature.return_type.is_some() {
        let issue_count_before_tail = self.issues.len();
        let tail_ty = self.infer(tail, expected_ret.as_ref());
        if let Some(expected_ty) = &expected_ret {
          self.annotate_unit_tail_hint(issue_count_before_tail, tail, expected_ty, &tail_ty);
        }
      } else {
        let tail_ty = self.infer(tail, None);
        if is_function {
          let ret = expected_ret.unwrap_or_else(Type::unknown);
          let _ = self.assignable(&ret, &tail_ty);
        }
      }
    }
    self.check_loop_invariants();
    // Deferred `?` checks run now that inferred return variables
    // have settled, and before anything is pruned for the result.
    self.check_propagates();
    // Effects: every definitely-async call not awaited is reported,
    // and the performed row is settled against the declaration rule
    // (exported functions must declare their row; top-level code may
    // perform only the natives).
    let performed_at: BTreeMap<DeclKey, ExprId> = self
      .effect_frames
      .first()
      .map_or_else(BTreeMap::new, |frame| frame.performed_at.clone());
    let performed_raw = self
      .effect_frames
      .first()
      .map_or_else(EffectRow::empty, |frame| EffectRow {
        effects: frame.effects.clone(),
        vars: frame.vars.clone(),
      });
    let performed = self.prune_row(&performed_raw);
    for id in std::mem::take(&mut self.pending_async) {
      self.issues.push(TypeIssue::new(
        MISSING_AWAIT_CODE,
        "this call definitely performs `Async`, so it must be followed by `.await`".to_owned(),
        IssueAt::Expr(id),
      ));
    }
    let is_top_level = matches!(
      self.tree.items.get(self.item_id.index()),
      Some(Item::TopLevel(_) | Item::ExportDefault(_))
    );
    if is_top_level {
      for app in &performed.effects {
        if app.is_native() {
          continue;
        }
        let at = performed_at
          .get(&app.decl)
          .map_or(IssueAt::Item, |id| IssueAt::Expr(*id));
        self.issues.push(TypeIssue::new(
          UNHANDLED_EFFECT_CODE,
          format!(
            "top-level code performs `{}`; handle it with `handle` or move it into a function",
            app.display()
          ),
          at,
        ));
      }
    }
    if is_function && !performed.is_empty() {
      self.check_declared_row(&performed);
    }
    if is_function {
      if let Some(ret) = &return_type {
        let pruned = self.prune(ret);
        return_type = Some(pruned);
      }
    } else {
      return_type = None;
    }
    let expr_types: Vec<(ExprId, Type)> = self
      .body
      .exprs
      .iter()
      .enumerate()
      .map(|(index, _)| {
        let id = ExprId(u32::try_from(index).unwrap_or(u32::MAX));
        (
          id,
          self
            .expr_types
            .get(&id)
            .map_or_else(Type::unknown, |ty| self.prune(ty)),
        )
      })
      .collect();
    let pattern_types = self
      .body
      .patterns
      .iter()
      .enumerate()
      .map(|(index, _)| {
        let id = PatternId(u32::try_from(index).unwrap_or(u32::MAX));
        (
          id,
          self
            .pattern_types
            .get(&id)
            .map_or_else(Type::unknown, |ty| self.prune(ty)),
        )
      })
      .collect();
    let bindings = self
      .bindings
      .iter()
      .map(|(name, ty, pattern)| BindingType {
        name: name.clone(),
        ty: self.prune(ty),
        pattern: *pattern,
      })
      .collect();
    let param_types: Vec<Type> = param_vars.iter().map(|ty| self.prune(ty)).collect();
    // Effect-name clashes (ADR-0007): two different effects sharing
    // one name make a row unusable as a handlers object. Reported
    // once per clashing name per body, at the first place the row
    // appears (performed site, declared row, then expression and
    // parameter types in order).
    {
      let mut candidates: Vec<(String, DeclKey, DeclKey, IssueAt)> = Vec::new();
      let mut consider = |row: &EffectRow, at: IssueAt| -> () {
        if let Some((name, first, second)) = effect_name_clash(row)
          && !candidates.iter().any(|(seen, _, _, _)| seen == &name)
        {
          candidates.push((name, first, second, at));
        }
      };
      if let Some((_, _, second)) = effect_name_clash(&performed) {
        let at = performed_at
          .get(&second)
          .map_or(IssueAt::Item, |id| IssueAt::Expr(*id));
        consider(&performed, at);
      }
      if let Some(declared) = &self.signature.effects {
        consider(declared, IssueAt::Item);
      }
      for (id, ty) in &expr_types {
        let mut rows = Vec::new();
        collect_function_rows(ty, &mut rows);
        for row in &rows {
          consider(row, IssueAt::Expr(*id));
        }
      }
      for (index, ty) in param_types.iter().enumerate() {
        let mut rows = Vec::new();
        collect_function_rows(ty, &mut rows);
        for row in &rows {
          consider(
            row,
            IssueAt::Param(u16::try_from(index).unwrap_or(u16::MAX)),
          );
        }
      }
      for (name, first, second, at) in candidates {
        self.issues.push(TypeIssue::new(
          EFFECT_NAME_CLASH_CODE,
          format!(
            "two different effects are both named `{name}` (`{}`, `{}`) in one row; handlers are keyed by effect name",
            first.module, second.module
          ),
          at,
        ));
      }
    }
    BodyTypes {
      expr_types,
      pattern_types,
      bindings,
      return_type,
      param_types,
      issues: std::mem::take(&mut self.issues),
      expr_ctors: self
        .expr_choices
        .iter()
        .map(|(id, t)| (*id, t.clone()))
        .collect(),
      pattern_ctors: self
        .pattern_choices
        .iter()
        .map(|(id, info)| (*id, info.clone()))
        .collect(),
      exhaustive_matches: self.exhaustive_matches.iter().copied().collect(),
      propagates: self
        .propagates
        .iter()
        .map(|(id, kind)| (*id, *kind))
        .collect(),
      intrinsic_calls: self
        .intrinsic_calls
        .iter()
        .map(|(id, call)| (*id, call.clone()))
        .collect(),
      some_payloads: self
        .some_payloads
        .iter()
        .map(|(id, ty)| (*id, self.prune(ty)))
        .collect(),
      decode_calls: self
        .decode_calls
        .iter()
        .map(|(id, ty)| (*id, self.prune(ty)))
        .collect(),
      method_calls: self
        .method_calls
        .iter()
        .map(|(id, call)| (*id, call.clone()))
        .collect(),
      method_values: self
        .method_values
        .iter()
        .map(|(id, value)| (*id, value.clone()))
        .collect(),
      effect_row: Some(performed),
      effect_uses: std::mem::take(&mut self.effect_uses),
      handle_effects: std::mem::take(&mut self.handle_effects)
        .into_iter()
        .collect(),
      ctl_handle_effects: std::mem::take(&mut self.ctl_handle_effects)
        .into_iter()
        .collect(),
    }
  }
}
