use super::{
  AMBIGUOUS_OPERATION_CODE,
  ArgRef,
  BTreeMap,
  BTreeSet,
  CallArg,
  Checker,
  DeclKey,
  EFFECT_NAME_CLASH_CODE,
  Expr,
  ExprId,
  HandlerClause,
  IssueAt,
  MISSING_HANDLER_CLAUSE_CODE,
  ResolvedClause,
  TYPE_MISMATCH_CODE,
  Type,
  TypeIssue,
};

impl Checker<'_> {
  /// Types `handle expr { clauses }` (ADR-0007): the handled
  /// expression is checked with the handled effects available (they
  /// do not join the enclosing row), every operation of each handled
  /// effect must have a clause, clause bodies are ordinary code of
  /// the enclosing function (their effects join its row), and a
  /// `return` clause transforms the result. Codegen emits it by
  /// evidence passing (ADR-0007) from the recorded clause effects.
  #[allow(
    clippy::too_many_lines,
    reason = "clause resolution, coverage check, and clause-body typing in one pass"
  )]
  pub(super) fn infer_handle(
    &mut self,
    id: ExprId,
    expr: ExprId,
    clauses: &[HandlerClause],
    expected: Option<&Type>,
  ) -> (Type, bool) {
    let mut resolved: Vec<ResolvedClause> = Vec::new();
    let mut clause_effects: Vec<(String, String)> = Vec::new();
    let mut ctl_clause_effects: Vec<(String, String)> = Vec::new();
    let mut handled: Vec<DeclKey> = Vec::new();
    let mut missing_ops: Vec<String> = Vec::new();
    let mut return_clause: Option<&HandlerClause> = None;
    for clause in clauses {
      match clause {
        HandlerClause::Operation { name, params, body } => {
          if name == "Async" || name == "Js" {
            self.issues.push(TypeIssue::new(
              TYPE_MISMATCH_CODE,
              format!("`{name}` is a native effect and cannot be handled"),
              IssueAt::Expr(id),
            ));
            continue;
          }
          let candidates = self.effects_for_operation(name);
          if candidates.is_empty() {
            // Deferred until the handled expression is inferred
            // below, so the diagnostic can hint at the effects it
            // actually performs (a missing import is the usual
            // cause of an unknown operation here).
            missing_ops.push(name.clone());
            continue;
          }
          if candidates.len() > 1 {
            let listing = candidates
              .iter()
              .map(|(decl, _, _)| format!("{}::{name}", decl.name))
              .collect::<Vec<_>>()
              .join(", ");
            self.issues.push(TypeIssue::new(
              AMBIGUOUS_OPERATION_CODE,
              format!(
                "ambiguous operation `{name}` in handler clause: it belongs to several effects in scope ({listing})"
              ),
              IssueAt::Expr(id),
            ));
          }
          let (decl, _, _) = candidates[0].clone();
          clause_effects.push((decl.name.clone(), name.clone()));
          let Some(operation) = decl
            .operations
            .iter()
            .find(|operation| operation.name == *name)
            .cloned()
          else {
            continue;
          };
          if operation.ctl {
            ctl_clause_effects.push((decl.name.clone(), name.clone()));
          }
          if !handled.contains(&decl.decl) {
            handled.push(decl.decl.clone());
          }
          resolved.push(ResolvedClause {
            decl,
            operation,
            params: params.clone(),
            body: *body,
          });
        },
        HandlerClause::Return { .. } =>
          if return_clause.is_none() {
            return_clause = Some(clause);
          },
      }
    }
    if !clause_effects.is_empty() {
      self.handle_effects.insert(id, clause_effects);
    }
    if !ctl_clause_effects.is_empty() {
      self.ctl_handle_effects.insert(id, ctl_clause_effects);
    }
    // Two different effects sharing one name cannot both be handled
    // here: the handlers object is keyed by effect name (ADR-0007).
    for (index, first) in handled.iter().enumerate() {
      if let Some(second) = handled[index + 1 ..]
        .iter()
        .find(|second| second.name == first.name && *second != first)
      {
        self.issues.push(TypeIssue::new(
          EFFECT_NAME_CLASH_CODE,
          format!(
            "two different effects are both named `{}` (`{}`, `{}`) in one row; handlers are keyed by effect name",
            first.name, first.module, second.module
          ),
          IssueAt::Expr(id),
        ));
        break;
      }
    }
    // Every operation of each handled effect must be covered.
    let mut seen_effects: Vec<DeclKey> = Vec::new();
    for clause in &resolved {
      if seen_effects.contains(&clause.decl.decl) {
        continue;
      }
      seen_effects.push(clause.decl.decl.clone());
      for operation in &clause.decl.operations {
        if !resolved.iter().any(|candidate| {
          candidate.decl.decl == clause.decl.decl && candidate.operation.name == operation.name
        }) {
          self.issues.push(TypeIssue::new(
            MISSING_HANDLER_CLAUSE_CODE,
            format!(
              "handler for `{}` is missing a clause for operation `{}`",
              clause.decl.name, operation.name
            ),
            IssueAt::Expr(id),
          ));
        }
      }
    }
    let handled_set: BTreeSet<DeclKey> = handled.iter().cloned().collect();
    if let Some(frame) = self.effect_frames.last_mut() {
      frame.handled.push(handled_set.clone());
    }
    let effects_before = self
      .effect_frames
      .last()
      .map_or(0, |frame| frame.effects.len());
    let expr_ty = self.infer(expr, None);
    if let Some(frame) = self.effect_frames.last_mut() {
      frame.handled.pop();
    }
    for name in &missing_ops {
      let mut performed: Vec<String> = Vec::new();
      if let Some(frame) = self.effect_frames.last() {
        for app in &frame.effects[effects_before ..] {
          if !handled_set.contains(&app.decl) && !performed.contains(&app.name) {
            performed.push(app.name.clone());
          }
        }
      }
      let hint = if performed.is_empty() {
        String::new()
      } else {
        format!(
          "; hint: handled expression performs effect(s) {}; did you forget to import them?",
          performed.join(", ")
        )
      };
      self.issues.push(TypeIssue::new(
        TYPE_MISMATCH_CODE,
        format!("handler clause `{name}` names no operation of any effect in scope{hint}"),
        IssueAt::Expr(id),
      ));
    }
    // The result type `R` of the whole `handle`: the `return` clause's
    // result type when one is present (the expected type, else fresh),
    // else the expected type, else the handled expression's type. A
    // `ctl` clause body has type `R` (ADR-0016): `resume` — bound in
    // its scope as `fn(OpRet) -> R` — continues the computation and
    // yields the final `R`, while returning without calling it aborts
    // the `handle` with the clause's value.
    let return_ret_ty = return_clause.map(|_| expected.cloned().unwrap_or_else(|| self.fresh()));
    let handle_result_ty = return_ret_ty
      .clone()
      .unwrap_or_else(|| expected.cloned().unwrap_or_else(|| expr_ty.clone()));
    // Clause bodies: ordinary code of the enclosing function.
    // Each clause is a conditional path, so facts merge over
    // the handled expression's end state and every clause end
    // (may-style for taint/alias, must-agree for genuine/
    // provenance).
    let before_clauses = self.facts_snapshot();
    let mut clause_ends: Vec<super::FactsMap> = Vec::new();
    for clause in &resolved {
      self.restore_facts(before_clauses.clone());
      self.instantiate_row_vars.clear();
      let map = self.instantiate_params(&clause.decl.owner, &clause.decl.generic_params, &[]);
      let ret_ty = Self::subst_params(&map, &clause.operation.ret);
      self.scopes.push(BTreeMap::new());
      for (index, param) in clause.params.iter().enumerate() {
        let op_ty = clause
          .operation
          .params
          .get(index)
          .map_or_else(Type::unknown, |param_ty| Self::subst_params(&map, param_ty));
        let ty = param.ty.map_or(op_ty, |ty_id| {
          self.body_type(ty_id, true, IssueAt::Expr(clause.body))
        });
        if let Some(scope) = self.scopes.last_mut() {
          scope.insert(param.name.clone(), ty);
        }
      }
      if clause.operation.ctl
        && !clause.params.iter().any(|param| param.name == "resume")
        && let Some(scope) = self.scopes.last_mut()
      {
        scope.insert(
          "resume".to_owned(),
          Type::function(vec![ret_ty.clone()], handle_result_ty.clone()),
        );
      }
      // A clause written for fewer parameters than the operation has
      // still binds the rest (by position in the signature there are
      // none to name); extra written parameters are fresh above. An
      // `fn` clause body's type is the operation's return type; a
      // `ctl` clause body's type is the `handle` result `R`.
      let body_expected = if clause.operation.ctl {
        handle_result_ty.clone()
      } else {
        ret_ty
      };
      let _ = self.infer(clause.body, Some(&body_expected));
      clause_ends.push(self.facts_snapshot());
      self.scopes.pop();
    }
    self.restore_facts(before_clauses.clone());
    let result = match return_clause {
      Some(HandlerClause::Return { params, body }) => {
        let ret_ty =
          return_ret_ty.unwrap_or_else(|| expected.cloned().unwrap_or_else(|| self.fresh()));
        self.scopes.push(BTreeMap::new());
        for (index, param) in params.iter().enumerate() {
          let ty = if let Some(ty_id) = param.ty {
            self.body_type(ty_id, true, IssueAt::Expr(*body))
          } else if index == 0 {
            expr_ty.clone()
          } else {
            self.fresh()
          };
          if let Some(scope) = self.scopes.last_mut() {
            scope.insert(param.name.clone(), ty);
          }
        }
        let body_ty = self.infer(*body, Some(&ret_ty));
        clause_ends.push(self.facts_snapshot());
        self.scopes.pop();
        let _ = self.assignable(&ret_ty, &body_ty);
        ret_ty
      },
      _ => expr_ty,
    };
    clause_ends.push(before_clauses);
    self.restore_merged_facts(&clause_ends);
    (result, false)
  }

  pub(super) fn infer_pipe(
    &mut self,
    pipe_id: ExprId,
    left: ExprId,
    right: ExprId,
    expected: Option<&Type>,
  ) -> Type {
    let right_expr = self.body.exprs.get(right.index()).cloned();
    if let Some(Expr::Call {
      callee,
      args,
      type_args,
      ..
    }) = right_expr
    {
      let mut arg_refs = vec![ArgRef {
        expr: left,
        named: None,
        spread: false,
      }];
      for arg in &args {
        arg_refs.push(match arg {
          CallArg::Positional(id) => ArgRef {
            expr: *id,
            named: None,
            spread: false,
          },
          CallArg::Named { key, value: _ } => ArgRef {
            expr: match arg {
              CallArg::Named { value, .. } => *value,
              _ => left,
            },
            named: Some(key.clone()),
            spread: false,
          },
          CallArg::Spread(id) => ArgRef {
            expr: *id,
            named: None,
            spread: true,
          },
        });
      }
      let result = self.apply_call(right, callee, &arg_refs, &type_args, expected);
      if self.call_definitely_async(right) {
        self.pending_async.insert(pipe_id);
      }
      return result;
    }
    let arg_refs = [ArgRef {
      expr: left,
      named: None,
      spread: false,
    }];
    let result = self.apply_call(right, right, &arg_refs, &[], expected);
    if self.call_definitely_async(right) {
      self.pending_async.insert(pipe_id);
    }
    result
  }
}
