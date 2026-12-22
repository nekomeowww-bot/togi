use super::{
  BinaryOp,
  Checker,
  ExprId,
  IssueAt,
  TYPE_MISMATCH_CODE,
  Type,
  TypeData,
  TypeIssue,
  UnaryOp,
};

impl Checker<'_> {
  pub(super) fn unary_result(&mut self, op: UnaryOp, operand: &Type, at_id: ExprId) -> Type {
    let pruned = self.resolve(operand);
    match op {
      UnaryOp::Not => {
        self.check_bool(at_id, operand);
        Type::bool_()
      },
      UnaryOp::Negate | UnaryOp::Plus => match pruned.data() {
        TypeData::Int | TypeData::Number | TypeData::BigInt => pruned.clone(),
        TypeData::Extern => Type::extern_(),
        // (`Unknown` falls through to the mismatch arm: ADR-0004.)
        TypeData::Var(id) => {
          let id = *id;
          let int_ty = Type::int();
          let _ = self.bind_var(id, &int_ty);
          int_ty
        },
        _ => {
          let number_ty = Type::number();
          self.mismatch(IssueAt::Expr(at_id), &number_ty, &pruned);
          Type::extern_()
        },
      },
    }
  }

  pub(super) fn binary_result(
    &mut self,
    op: BinaryOp,
    left: &Type,
    right: &Type,
    right_id: ExprId,
    left_id: ExprId,
    diagnose: bool,
  ) -> Type {
    let left_pruned = self.resolve(left);
    let right_pruned = self.resolve(right);
    match op {
      BinaryOp::And | BinaryOp::Or => {
        self.check_bool(left_id, left);
        self.check_bool(right_id, right);
        Type::bool_()
      },
      BinaryOp::Equal | BinaryOp::NotEqual => {
        if diagnose {
          self.check_equality(left, right, right_id);
        }
        Type::bool_()
      },
      BinaryOp::LessThan
      | BinaryOp::GreaterThan
      | BinaryOp::LessOrEqual
      | BinaryOp::GreaterOrEqual => {
        if diagnose {
          self.check_comparable(left, right, right_id);
        }
        Type::bool_()
      },
      arithmetic @ (BinaryOp::Add
      | BinaryOp::Subtract
      | BinaryOp::Multiply
      | BinaryOp::Divide
      | BinaryOp::Remainder
      | BinaryOp::Power) => self.arithmetic_result(
        arithmetic,
        &left_pruned,
        &right_pruned,
        left_id,
        right_id,
        diagnose,
      ),
    }
  }

  /// ADR-0025: `==` needs two operands of the same type (modulo the
  /// `Int`/`Number` qualifier), and never works on a generic type
  /// parameter — generic code must take a comparison function.
  /// `Extern` (the interim JavaScript hole) and `Never` pass silently;
  /// inference variables bind to the other side.
  pub(super) fn check_equality(&mut self, left: &Type, right: &Type, right_id: ExprId) {
    let left_pruned = self.resolve(left);
    let right_pruned = self.resolve(right);
    if left_pruned.is_extern()
      || right_pruned.is_extern()
      || left_pruned.is_never()
      || right_pruned.is_never()
    {
      return;
    }
    for side in [&left_pruned, &right_pruned] {
      if let TypeData::Param { name, .. } = side.data() {
        self.issues.push(TypeIssue::new(
          TYPE_MISMATCH_CODE,
          format!("`==` cannot compare values of generic type `{name}`"),
          IssueAt::Expr(right_id),
        ));
        return;
      }
    }
    if matches!(left_pruned.data(), TypeData::Var(_))
      || matches!(right_pruned.data(), TypeData::Var(_))
    {
      let (left_pruned, right_pruned) = (left_pruned.clone(), right_pruned.clone());
      let _ = self.assignable(&left_pruned, &right_pruned);
      return;
    }
    // ADR-0004: an undecoded `Unknown` cannot be compared to a
    // concrete value (nested `Unknown` inside an otherwise equal
    // shape, e.g. `Some(None) == Some(None)`, still passes below).
    if left_pruned.is_unknown() ^ right_pruned.is_unknown() {
      let expected = if left_pruned.is_unknown() {
        &right_pruned
      } else {
        &left_pruned
      };
      self.issues.push(TypeIssue::new(
        TYPE_MISMATCH_CODE,
        format!(
          "expected {}, found Unknown (cannot compare an undecoded `Unknown`; decode it first)",
          expected.print_abbreviated(),
        ),
        IssueAt::Expr(right_id),
      ));
      return;
    }
    let numeric = |ty: &Type| matches!(ty.data(), TypeData::Int | TypeData::Number);
    if numeric(&left_pruned) && numeric(&right_pruned) {
      return;
    }
    if left_pruned == right_pruned || Self::equality_compatible(&left_pruned, &right_pruned, 0) {
      // A user nominal type compares structurally only with
      // `#[derive(Eq)]` (ADR-0009); without it `==` would be
      // reference equality, which togi does not offer. Core
      // `Option`/`Result`/`Array`/`Tuple`/record values compare
      // structurally by construction in codegen.
      let nominal = match (left_pruned.data(), right_pruned.data()) {
        (TypeData::Nominal { decl, name, .. }, _) | (_, TypeData::Nominal { decl, name, .. }) =>
          Some((decl, name)),
        _ => None,
      };
      if let Some((decl, name)) = nominal
        && decl.module != "core"
        && !self.nominal_derives_eq(decl)
      {
        self.issues.push(TypeIssue::new(
          TYPE_MISMATCH_CODE,
          format!("`==` on `{name}` requires `#[derive(Eq)]` on its declaration"),
          IssueAt::Expr(right_id),
        ));
      }
      if left_pruned != right_pruned {
        // Bind inference variables nested inside composite types
        // (e.g. `Option<x>` against `Option<Int>`) where they line up.
        let (left, right) = (left_pruned.clone(), right_pruned.clone());
        if !self.assignable_snapshot(&left, &right) {
          let _ = self.assignable_snapshot(&right, &left);
        }
      }
      return;
    }
    if Self::literal_kind(&left_pruned).is_some() || Self::literal_kind(&right_pruned).is_some() {
      let kinds = |ty: &Type| -> Vec<Option<&'static str>> {
        match ty.data() {
          TypeData::Union(members) => members.iter().map(Self::literal_kind).collect(),
          _ => vec![Self::literal_kind(ty)],
        }
      };
      let left_kinds = kinds(&left_pruned);
      let right_kinds = kinds(&right_pruned);
      let base_kind = |ty: &Type| match ty.data() {
        TypeData::Str => Some("String"),
        TypeData::Int | TypeData::Number => Some("number"),
        TypeData::Bool => Some("Bool"),
        _ => None,
      };
      let left_literal: Vec<&str> = left_kinds.iter().flatten().copied().collect();
      let right_literal: Vec<&str> = right_kinds.iter().flatten().copied().collect();
      let compatible = left_literal
        .iter()
        .any(|kind| right_literal.contains(kind) || base_kind(&right_pruned) == Some(*kind))
        || right_literal
          .iter()
          .any(|kind| left_literal.contains(kind) || base_kind(&left_pruned) == Some(*kind));
      if compatible {
        return;
      }
    }
    self.mismatch(IssueAt::Expr(right_id), &left_pruned, &right_pruned);
  }

  /// Whether two (already resolved) types can be the same type for
  /// `==`, treating a nested `Unknown`/inference variable/`Extern`/
  /// `Never` as compatible with anything. This lets `Some(None) ==
  /// Some(None)` (both `Option<Option<Unknown>>`) and
  /// `Some(Some(3)) == Some(None)` type-check: the bare `None`
  /// payload's type is `Unknown`, nested inside an otherwise equal
  /// shape. Structural shapes must line up component-wise.
  pub(super) fn equality_compatible(left: &Type, right: &Type, depth: usize) -> bool {
    if depth > 64 {
      return left == right;
    }
    if left == right {
      return true;
    }
    let wildcard = |ty: &Type| {
      ty.is_extern() || ty.is_never() || ty.is_unknown() || matches!(ty.data(), TypeData::Var(_))
    };
    if wildcard(left) || wildcard(right) {
      return true;
    }
    match (left.data(), right.data()) {
      (TypeData::Int | TypeData::Number, TypeData::Int | TypeData::Number) => true,
      (TypeData::Array(e), TypeData::Array(f))
      | (TypeData::Set(e), TypeData::Set(f))
      | (TypeData::Promise(e), TypeData::Promise(f)) => Self::equality_compatible(e, f, depth + 1),
      (TypeData::Map(ek, ev), TypeData::Map(fk, fv)) =>
        Self::equality_compatible(ek, fk, depth + 1) && Self::equality_compatible(ev, fv, depth + 1),
      (TypeData::Tuple(es), TypeData::Tuple(fs)) =>
        es.len() == fs.len()
          && es
            .iter()
            .zip(fs.iter())
            .all(|(e, f)| Self::equality_compatible(e, f, depth + 1)),
      (TypeData::Record { fields: ef, .. }, TypeData::Record { fields: ff, .. }) =>
        ef.len() == ff.len()
          && ef.iter().all(|(name, field_ty)| {
            ff.iter()
              .find(|(other_name, _)| other_name == name)
              .is_some_and(|(_, other_ty)| Self::equality_compatible(field_ty, other_ty, depth + 1))
          }),
      (
        TypeData::Nominal {
          decl: ed, args: ea, ..
        },
        TypeData::Nominal {
          decl: fd, args: fa, ..
        },
      ) =>
        ed == fd
          && ea.len() == fa.len()
          && ea
            .iter()
            .zip(fa.iter())
            .all(|(e, f)| Self::equality_compatible(e, f, depth + 1)),
      (
        TypeData::Function {
          params: ep,
          ret: er,
          ..
        },
        TypeData::Function {
          params: fp,
          ret: fr,
          ..
        },
      ) =>
        ep.len() == fp.len()
          && ep
            .iter()
            .zip(fp.iter())
            .all(|(e, f)| Self::equality_compatible(e, f, depth + 1))
          && Self::equality_compatible(er, fr, depth + 1),
      (TypeData::Union(es), TypeData::Union(fs)) =>
        es.len() == fs.len()
          && es.iter().all(|e| {
            fs.iter()
              .any(|f| Self::equality_compatible(e, f, depth + 1))
          }),
      _ => false,
    }
  }

  /// The base kind of a literal type text (`'x'` → `String`, `1` →
  /// `number`, `true` → `Bool`).
  pub(super) fn literal_kind(ty: &Type) -> Option<&'static str> {
    match ty.data() {
      TypeData::Literal(text) =>
        if text.starts_with('\'') || text.starts_with('"') {
          Some("String")
        } else if text == "true" || text == "false" {
          Some("Bool")
        } else {
          Some("number")
        },
      _ => None,
    }
  }

  /// Unifies one more branch type into an accumulated branch type for
  /// `if`/`match`/array literals without an expected type: a genuine
  /// disagreement is a mismatch at this branch, while compatible
  /// types widen (`Int` with `Number` gives `Number`).
  pub(super) fn unify_branch(&mut self, at: ExprId, acc: &Type, other: &Type) -> Type {
    let joined = self.join_types(acc, other);
    let acc_pruned = self.resolve(acc);
    let other_pruned = self.resolve(other);
    let lenient = |ty: &Type| {
      ty.is_extern() || ty.is_never() || ty.is_unknown() || matches!(ty.data(), TypeData::Var(_))
    };
    if lenient(&acc_pruned)
      || lenient(&other_pruned)
      || self.assignable_snapshot(&acc_pruned, &other_pruned)
      || self.assignable_snapshot(&other_pruned, &acc_pruned)
    {
      return joined;
    }
    self.mismatch(IssueAt::Expr(at), &acc_pruned, &other_pruned);
    joined
  }

  pub(super) fn check_comparable(&mut self, left: &Type, right: &Type, right_id: ExprId) {
    let left_pruned = self.resolve(left);
    let right_pruned = self.resolve(right);
    let numeric = |ty: &Type| {
      matches!(
        ty.data(),
        TypeData::Int | TypeData::Number | TypeData::BigInt
      )
    };
    if left_pruned.is_extern() || right_pruned.is_extern() {
      return;
    }
    if numeric(&left_pruned) && numeric(&right_pruned) {
      return;
    }
    if matches!(left_pruned.data(), TypeData::Str) && matches!(right_pruned.data(), TypeData::Str) {
      return;
    }
    if matches!(left_pruned.data(), TypeData::Var(_))
      || matches!(right_pruned.data(), TypeData::Var(_))
    {
      return;
    }
    // ADR-0004: an undecoded `Unknown` is not comparable.
    if left_pruned.is_unknown() || right_pruned.is_unknown() {
      let bad = if left_pruned.is_unknown() {
        &left_pruned
      } else {
        &right_pruned
      };
      let expected = if left_pruned.is_unknown() {
        &right_pruned
      } else {
        &left_pruned
      };
      self.mismatch(IssueAt::Expr(right_id), expected, bad);
      return;
    }
    // #46: ordering a rigid generic parameter is unchecked by the
    // same-type shortcut below (`T < T` has equal operand types).
    for side in [&left_pruned, &right_pruned] {
      if matches!(side.data(), TypeData::Param { .. }) {
        let number_ty = Type::number();
        self.mismatch(IssueAt::Expr(right_id), &number_ty, side);
        return;
      }
    }
    if left_pruned.data() == right_pruned.data() {
      return;
    }
    self.mismatch(IssueAt::Expr(right_id), &left_pruned, &right_pruned);
  }

  pub(super) fn type_class(ty: &Type) -> &'static str {
    match ty.data() {
      TypeData::Int => "Int",
      TypeData::Number => "Number",
      TypeData::BigInt => "BigInt",
      TypeData::Str => "String",
      TypeData::Bool => "Bool",
      TypeData::Var(_) => "var",
      TypeData::Extern => "Extern",
      TypeData::Unknown => "Unknown",
      TypeData::Never => "Never",
      _ => "other",
    }
  }
}
