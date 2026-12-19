use super::{
  BTreeMap,
  Checker,
  Expr,
  ExprId,
  IfCondition,
  IssueAt,
  NEEDLESS_AWAIT_CODE,
  Type,
  TypeData,
  TypeIssue,
  native_async_app,
  number_literal_type,
  type_mentions_extern,
};

impl Checker<'_> {
  /// The postfix shapes (`?`, `.try`, `.await`, `return`, `break`,
  /// member access), split out of `infer_inner` like `infer_simple`.
  pub(super) fn infer_postfix(
    &mut self,
    id: ExprId,
    expr: &Expr,
    expected: Option<&Type>,
  ) -> Option<(Type, bool)> {
    let result = match expr {
      Expr::Propagate(inner) => {
        let operand = self.infer(*inner, None);
        (self.propagate_result(id, *inner, &operand), false)
      },
      // ADR-0013: anything thrown becomes the `Unknown` error slot.
      Expr::Try(inner) => {
        let operand = self.infer(*inner, None);
        (Type::result(operand, Type::unknown()), false)
      },
      Expr::Await(inner) => {
        let operand = self.infer(*inner, None);
        let result = self.await_result(&operand);
        // The `.await` rule (ADR-0007): a definitely-async call must
        // be awaited (here it is), a `Promise`/`Extern` value may be,
        // anything else is needless. Awaiting performs `Async`.
        let was_pending = self.pending_async.remove(inner);
        let resolved = self.resolve(&operand);
        let awaitable = was_pending
          || matches!(resolved.data(), TypeData::Promise(_))
          || resolved.is_extern()
          || type_mentions_extern(&resolved);
        if awaitable {
          self.add_effect(native_async_app(), id);
        } else {
          self.issues.push(TypeIssue::new(
            NEEDLESS_AWAIT_CODE,
            format!(
              "`.await` on a value of type {}; only a Promise or a call that definitely performs `Async` needs `.await`",
              resolved.print_abbreviated()
            ),
            IssueAt::Expr(id),
          ));
        }
        (result, false)
      },
      Expr::StringLiteral(value) => expected.map_or_else(
        || (Type::string(), false),
        |expected_ty| {
          let candidate = format!("'{}'", value.replace('\\', "\\\\").replace('\'', "\\'"));
          self.literal_check(id, &candidate, &Type::string(), expected_ty);
          (Type::string(), true)
        },
      ),
      Expr::NumberLiteral(text) => {
        let base = number_literal_type(text);
        expected.map_or_else(
          || (number_literal_type(text), false),
          |expected_ty| {
            self.literal_check(id, text, &base, expected_ty);
            (base, true)
          },
        )
      },
      Expr::BooleanLiteral(value) => expected.map_or_else(
        || (Type::bool_(), false),
        |expected_ty| {
          self.literal_check(id, &value.to_string(), &Type::bool_(), expected_ty);
          (Type::bool_(), true)
        },
      ),
      Expr::Return(value) => {
        self.infer_return(*value);
        (Type::never(), true)
      },
      Expr::Break | Expr::Continue => (Type::never(), true),
      Expr::Member { object, name } => {
        let object_ty = self.infer(*object, None);
        // Access prefers a field over a same-named method; a method
        // with no field twin is a bound function value.
        self
          .member_method_value(id, *object, &object_ty, name)
          .map_or_else(
            || {
              let result = self.member_result(&object_ty, name);
              self.check_no_field(id, &object_ty, name);
              (result, false)
            },
            |ty| (ty, false),
          )
      },
      _ => return None,
    };
    Some(result)
  }

  /// The simple expression shapes, split out of `infer_inner` (which is
  /// a dispatch match) to keep each function navigable.
  pub(super) fn infer_simple(
    &mut self,
    expr: &Expr,
    expected: Option<&Type>,
  ) -> Option<(Type, bool)> {
    let result = match expr {
      Expr::Binary { op, left, right } => {
        let left_ty = self.infer(*left, None);
        let right_ty = self.infer(*right, None);
        (
          self.binary_result(*op, &left_ty, &right_ty, *right, *left, true),
          false,
        )
      },
      Expr::Unary { op, arg } => {
        let arg_ty = self.infer(*arg, None);
        let result = self.unary_result(*op, &arg_ty, *arg);
        (result, false)
      },
      Expr::Range { start, end, .. } => {
        // A range as a value is an `Array<Int>` needing `Int` bounds
        // (the `for` form lowers elsewhere and never reaches here).
        let start_ty = self.infer(*start, None);
        let end_ty = self.infer(*end, None);
        self.check_int(*start, &start_ty);
        self.check_int(*end, &end_ty);
        (Type::array(Type::int()), false)
      },
      Expr::Spread(inner) => {
        let ty = self.infer(*inner, None);
        (ty, false)
      },
      Expr::Index { object, index } => {
        let object_ty = self.infer(*object, None);
        let index_ty = self.infer(*index, None);
        let result = self.index_result(&object_ty, &index_ty, *index);
        (result, false)
      },
      Expr::Unsafe(inner) => {
        let ty = self.infer(*inner, expected);
        (ty, true)
      },
      _ => return None,
    };
    Some(result)
  }

  pub(super) fn infer_array(&mut self, elems: &[ExprId], expected: Option<&Type>) -> (Type, bool) {
    let expected_elem = expected.and_then(|ty| match self.resolve(ty).data() {
      TypeData::Array(elem) => Some((**elem).clone()),
      _ => None,
    });
    let mut joined: Option<Type> = None;
    for elem_id in elems {
      let elem = self.body.exprs.get(elem_id.index()).cloned();
      let elem_ty = match &elem {
        Some(Expr::Spread(inner)) => {
          let spread_ty = self.infer(*inner, None);
          self.iter_elem_type(&spread_ty)
        },
        _ => self.infer(*elem_id, expected_elem.as_ref()),
      };
      // Heterogeneous elements join to `Unknown` rather than error:
      // togi has no general unions yet, and mixed arrays handed to
      // JavaScript (`['a', 1]`, `[shape, item]`) are legitimate.
      joined = Some(joined.map_or_else(
        || elem_ty.clone(),
        |current| self.join_types(&current, &elem_ty),
      ));
    }
    let handled = expected_elem.is_some();
    let elem_ty = expected_elem.unwrap_or_else(|| joined.unwrap_or_else(|| self.fresh()));
    (Type::array(elem_ty), handled)
  }

  pub(super) fn infer_tuple(&mut self, elems: &[ExprId], expected: Option<&Type>) -> (Type, bool) {
    let expected_tuple = expected.and_then(|ty| match &self.resolve(ty).data() {
      TypeData::Tuple(elems) => Some(elems.clone()),
      _ => None,
    });
    let mut lowered = Vec::new();
    for (index, elem_id) in elems.iter().enumerate() {
      let elem_expected = expected_tuple
        .as_ref()
        .and_then(|elems| elems.get(index).cloned());
      lowered.push(self.infer(*elem_id, elem_expected.as_ref()));
    }
    (Type::tuple(lowered), expected_tuple.is_some())
  }

  pub(super) fn infer_if(
    &mut self,
    condition: &IfCondition,
    then_branch: ExprId,
    else_branch: Option<ExprId>,
    expected: Option<&Type>,
  ) -> (Type, bool) {
    let mut result: Option<Type> = None;
    match condition {
      IfCondition::Expr(cond) => {
        let cond_ty = self.infer(*cond, None);
        self.check_bool(*cond, &cond_ty);
      },
      IfCondition::Let { pattern, value } => {
        let subject = self.infer(*value, None);
        self.scopes.push(BTreeMap::new());
        self.bind_pattern(*pattern, subject);
        let then_ty = self.infer(then_branch, expected);
        self.scopes.pop();
        result = Some(then_ty);
      },
    }
    if result.is_none() {
      let then_ty = self.infer(then_branch, expected);
      result = Some(then_ty);
    }
    if let Some(else_id) = else_branch {
      let else_ty = self.infer(else_id, expected);
      let then_ty = result.unwrap_or_else(Type::unit);
      result = Some(if expected.is_some() {
        self.join_types(&then_ty, &else_ty)
      } else {
        self.unify_branch(else_id, &then_ty, &else_ty)
      });
    }
    (result.unwrap_or_else(Type::unit), expected.is_some())
  }

  pub(super) fn infer_match(
    &mut self,
    match_id: ExprId,
    subject: ExprId,
    arms: &[togi_hir::MatchArm],
    expected: Option<&Type>,
  ) -> (Type, bool) {
    let subject_ty = self.infer(subject, None);
    // Branch disagreement is an error only for a concrete subject:
    // matching an `Unknown` is dynamic dispatch, whose arms may
    // legitimately produce different shapes (they join to `Unknown`).
    let strict = !matches!(
      self.resolve(&subject_ty).data(),
      TypeData::Unknown | TypeData::Extern | TypeData::Var(_) | TypeData::Never
    );
    let mut joined: Option<Type> = None;
    for arm in arms {
      self.scopes.push(BTreeMap::new());
      self.bind_pattern(arm.pattern, subject_ty.clone());
      if let Some(guard) = arm.guard {
        let guard_ty = self.infer(guard, None);
        self.check_bool(guard, &guard_ty);
      }
      let body_ty = self.infer(arm.body, expected);
      self.scopes.pop();
      joined = Some(joined.map_or_else(
        || body_ty.clone(),
        |current| {
          if expected.is_some() || !strict {
            self.join_types(&current, &body_ty)
          } else {
            self.unify_branch(arm.body, &current, &body_ty)
          }
        },
      ));
    }
    self.analyze_match(match_id, &subject_ty, arms);
    (joined.unwrap_or_else(Type::unit), expected.is_some())
  }

  pub(super) fn check_bool(&mut self, at_id: ExprId, ty: &Type) {
    let pruned = self.resolve(ty);
    match pruned.data() {
      TypeData::Bool | TypeData::Extern | TypeData::Unknown => {},
      TypeData::Var(id) => {
        let id = *id;
        let bool_ty = Type::bool_();
        let _ = self.bind_var(id, &bool_ty);
      },
      _ => {
        let bool_ty = Type::bool_();
        self.mismatch(IssueAt::Expr(at_id), &bool_ty, ty);
      },
    }
  }

  pub(super) fn index_result(
    &mut self,
    object_ty: &Type,
    index_ty: &Type,
    index_id: ExprId,
  ) -> Type {
    let pruned = self.resolve(object_ty);
    match pruned.data() {
      TypeData::Array(elem) => {
        self.check_int(index_id, index_ty);
        (**elem).clone()
      },
      TypeData::Tuple(elems) => {
        self.check_int(index_id, index_ty);
        let elems = elems.clone();
        match self.body.exprs.get(index_id.index()) {
          Some(Expr::NumberLiteral(text)) => {
            let clean: String = text.chars().filter(|ch| *ch != '_').collect();
            clean
              .parse::<usize>()
              .ok()
              .and_then(|index| elems.get(index).cloned())
              .unwrap_or_else(Type::extern_)
          },
          _ => Type::extern_(),
        }
      },
      TypeData::Str => Type::string(),
      TypeData::Map(_, value) => (**value).clone(),
      TypeData::Record { fields, .. } => {
        let fields = fields.clone();
        match self.body.exprs.get(index_id.index()) {
          Some(Expr::StringLiteral(key)) => fields
            .iter()
            .find(|(name, _)| name == key)
            .map_or_else(Type::extern_, |(_, ty)| ty.clone()),
          _ => Type::extern_(),
        }
      },
      TypeData::Var(id) => {
        let id = *id;
        let elem = self.fresh();
        let array_ty = Type::array(elem.clone());
        let _ = self.bind_var(id, &array_ty);
        elem
      },
      _ => Type::extern_(),
    }
  }
}
