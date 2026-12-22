use super::{BinaryOp, Checker, ExprId, IssueAt, Type, TypeData};

impl Checker<'_> {
  pub(super) fn arithmetic_result(
    &mut self,
    op: BinaryOp,
    left: &Type,
    right: &Type,
    left_id: ExprId,
    right_id: ExprId,
    diagnose: bool,
  ) -> Type {
    let is_var = |ty: &Type| matches!(ty.data(), TypeData::Var(_));
    let var_id = |ty: &Type| match ty.data() {
      TypeData::Var(id) => Some(*id),
      _ => None,
    };
    if left.is_extern() || right.is_extern() {
      return Type::extern_();
    }
    if left.is_never() || right.is_never() {
      return Type::never();
    }
    // ADR-0004: an undecoded `Unknown` value fits no arithmetic —
    // decode it into a concrete type first. (`Extern` above keeps
    // passing through the interim hole unchanged.) Inputs arrive
    // resolved, so an unbound inference variable is still a `Var`
    // here and binds below; only a genuine `Unknown` is rejected.
    if left.is_unknown() || right.is_unknown() {
      if diagnose {
        let expected = if op == BinaryOp::Add
          && (matches!(left.data(), TypeData::Str) || matches!(right.data(), TypeData::Str))
        {
          Type::string()
        } else {
          Type::number()
        };
        for (side, side_id) in [(left, left_id), (right, right_id)] {
          if side.is_unknown() {
            self.mismatch(IssueAt::Expr(side_id), &expected, side);
          }
        }
      }
      return Type::extern_();
    }
    // String concatenation with `+`: both sides must be strings (a
    // variable binds to String; `Extern` passes through the interim
    // hole, while `Unknown` was already rejected above, ADR-0004).
    if op == BinaryOp::Add
      && (matches!(left.data(), TypeData::Str) || matches!(right.data(), TypeData::Str))
    {
      if let Some(id) = var_id(left) {
        let string_ty = Type::string();
        let _ = self.bind_var(id, &string_ty);
      }
      if let Some(id) = var_id(right) {
        let string_ty = Type::string();
        let _ = self.bind_var(id, &string_ty);
      }
      if diagnose {
        let string_ty = Type::string();
        for (side, side_id) in [(left, left_id), (right, right_id)] {
          if !matches!(
            side.data(),
            TypeData::Str | TypeData::Var(_) | TypeData::Extern | TypeData::Never
          ) {
            self.mismatch(IssueAt::Expr(side_id), &string_ty, side);
          }
        }
      }
      return Type::string();
    }
    let (left_class, right_class) = (Self::type_class(left), Self::type_class(right));
    // Bind a lone variable to the other operand's kind (or `Int`).
    if is_var(left) && !is_var(right) {
      let target = match right_class {
        "Number" => Type::number(),
        "BigInt" => Type::big_int(),
        _ => Type::int(),
      };
      if let Some(id) = var_id(left) {
        let _ = self.bind_var(id, &target);
      }
      return Self::arithmetic_with_kind(op, right_class);
    }
    if is_var(right) && !is_var(left) {
      let target = match left_class {
        "Number" => Type::number(),
        "BigInt" => Type::big_int(),
        _ => Type::int(),
      };
      if let Some(id) = var_id(right) {
        let _ = self.bind_var(id, &target);
      }
      return Self::arithmetic_with_kind(op, left_class);
    }
    if is_var(left) && is_var(right) {
      let int_ty = Type::int();
      if let Some(id) = var_id(left) {
        let _ = self.bind_var(id, &int_ty);
      }
      if let Some(id) = var_id(right) {
        let _ = self.bind_var(id, &int_ty);
      }
      return Self::arithmetic_with_kind(op, "Int");
    }
    self.arithmetic_concrete(op, left, right, (left_id, right_id), diagnose)
  }

  pub(super) fn arithmetic_concrete(
    &mut self,
    op: BinaryOp,
    left: &Type,
    right: &Type,
    ids: (ExprId, ExprId),
    diagnose: bool,
  ) -> Type {
    let (left_id, right_id) = ids;
    let (left_class, right_class) = (Self::type_class(left), Self::type_class(right));
    let numeric = |kind: &str| matches!(kind, "Int" | "Number" | "BigInt");
    // ADR-0004: unreachable via `arithmetic_result` (which rejects
    // `Unknown` first), but kept sound for any direct caller.
    if left_class == "Unknown" || right_class == "Unknown" {
      if diagnose {
        let number_ty = Type::number();
        if left_class == "Unknown" {
          self.mismatch(IssueAt::Expr(left_id), &number_ty, left);
        }
        if right_class == "Unknown" {
          self.mismatch(IssueAt::Expr(right_id), &number_ty, right);
        }
      }
      return Type::extern_();
    }
    if numeric(left_class) && numeric(right_class) {
      if (left_class == "BigInt") != (right_class == "BigInt") {
        if diagnose {
          if left_class == "BigInt" {
            self.mismatch(IssueAt::Expr(right_id), left, right);
          } else {
            self.mismatch(IssueAt::Expr(left_id), right, left);
          }
        }
        return Type::big_int();
      }
      if left_class == "BigInt" {
        return Type::big_int();
      }
      if matches!(op, BinaryOp::Divide | BinaryOp::Power)
        || left_class == "Number"
        || right_class == "Number"
      {
        return Type::number();
      }
      return Type::int();
    }
    if diagnose {
      // #46: every non-numeric operand is diagnosed, including the
      // "other" class (a rigid generic `T`, an `Option`, a tuple):
      // arithmetic promises a numeric (or String-concat, handled in
      // `arithmetic_result`) operand, and `Extern` results must not
      // silently satisfy an `Int` return. `Var`/`Extern`/`Never`
      // never reach here as concrete operands.
      let number_ty = Type::number();
      for (side, side_id, class) in [(left, left_id, left_class), (right, right_id, right_class)] {
        if !numeric(class) && !matches!(class, "var" | "Extern" | "Never") {
          self.mismatch(IssueAt::Expr(side_id), &number_ty, side);
        }
      }
    }
    Type::extern_()
  }

  pub(super) fn arithmetic_with_kind(op: BinaryOp, kind: &str) -> Type {
    match kind {
      "BigInt" => Type::big_int(),
      // A Number operand poisons Int arithmetic to Number (ADR-0017);
      // `/` and `**` always give Number off Int.
      "Number" => Type::number(),
      _ =>
        if matches!(op, BinaryOp::Divide | BinaryOp::Power) {
          Type::number()
        } else {
          Type::int()
        },
    }
  }
}
