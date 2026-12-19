use super::{
  BTreeMap,
  BTreeSet,
  Checker,
  EXCESS_FIELD_CODE,
  ExprId,
  IssueAt,
  NO_FIELD_CODE,
  RecordField,
  TYPE_MISMATCH_CODE,
  Type,
  TypeData,
  TypeIssue,
};

impl Checker<'_> {
  pub(super) fn infer_record(
    &mut self,
    id: ExprId,
    fields: &[RecordField],
    expected: Option<&Type>,
  ) -> (Type, bool) {
    let expected_resolved = expected.map(|ty| self.resolve(ty));
    let expected_record = expected_resolved
      .as_ref()
      .and_then(|pruned| match pruned.data() {
        TypeData::Record { .. } => Some(pruned.clone()),
        _ => None,
      });
    let is_record_expected = matches!(
      expected.as_ref().map(|ty| self.prune(ty)),
      Some(ref ty) if matches!(ty.data(), TypeData::Record { .. })
    );
    let expected_fields: BTreeMap<String, Type> = expected_record
      .as_ref()
      .and_then(|ty| match ty.data() {
        TypeData::Record { fields, .. } => Some(
          fields
            .iter()
            .map(|(name, field_ty)| (name.clone(), field_ty.clone()))
            .collect(),
        ),
        _ => None,
      })
      .unwrap_or_default();
    let mut lowered: Vec<(String, Type)> = Vec::new();
    let mut has_spread = false;
    for field in fields {
      match field {
        RecordField::Field { key, value } => {
          let field_expected = expected_fields.get(key).cloned();
          if let Some(expected_ty) = &field_expected {
            let _ = self.infer(*value, Some(expected_ty));
          } else {
            if is_record_expected {
              self.issues.push(TypeIssue::new(
                EXCESS_FIELD_CODE,
                format!("unknown field `{key}` in record literal"),
                IssueAt::Expr(*value),
              ));
            }
            let _ = self.infer(*value, None);
          }
          if let Some((_, existing)) = lowered.iter_mut().find(|(name, _)| name == key) {
            *existing = self
              .expr_types
              .get(value)
              .cloned()
              .unwrap_or_else(Type::unknown);
          } else {
            lowered.push((
              key.clone(),
              self
                .expr_types
                .get(value)
                .cloned()
                .unwrap_or_else(Type::unknown),
            ));
          }
        },
        RecordField::Spread(spread_id) => {
          has_spread = true;
          let _ = self.infer(*spread_id, None);
        },
      }
    }
    let record_ty = Type::record(lowered);
    // A fresh literal missing a field the expected record type
    // declares (a spread may supply it): the named missing-field
    // error, instead of silence — this literal is not re-checked
    // against the expected type below.
    if let Some(expected_ty) = &expected_record {
      self.check_record_missing(id, &record_ty, expected_ty, &expected_fields, has_spread);
    }
    // A record literal where a struct is expected: suggest the
    // constructor instead of a bare mismatch (ADR-0021).
    if let Some(expected_ty) = &expected_resolved
      && let Some((name, constructor)) = self.nominal_struct_constructor(expected_ty)
    {
      let expected_ty = expected_ty.clone();
      self.issues.push(TypeIssue::new(
        TYPE_MISMATCH_CODE,
        format!(
          "expected {}, found {}; construct a {name} with `{constructor}`",
          expected_ty.print_abbreviated(),
          record_ty.print_abbreviated(),
        ),
        IssueAt::Expr(id),
      ));
      return (record_ty, true);
    }
    (record_ty, expected_record.is_some())
  }

  /// Reports `togi/no-field` for each field `expected` declares
  /// that the fresh literal `record_ty` does not provide (a spread
  /// in the literal may supply them).
  pub(super) fn check_record_missing(
    &mut self,
    id: ExprId,
    record_ty: &Type,
    expected: &Type,
    expected_fields: &BTreeMap<String, Type>,
    has_spread: bool,
  ) {
    if has_spread {
      return;
    }
    let provided: BTreeSet<&str> = match record_ty.data() {
      TypeData::Record { fields, .. } => fields.iter().map(|(name, _)| name.as_str()).collect(),
      _ => BTreeSet::new(),
    };
    let missing: Vec<String> = expected_fields
      .keys()
      .filter(|name| !provided.contains(name.as_str()))
      .cloned()
      .collect();
    if missing.is_empty() {
      return;
    }
    let listing = missing
      .iter()
      .map(|name| format!("`{name}`"))
      .collect::<Vec<_>>()
      .join(", ");
    let plural = if missing.len() == 1 {
      "field"
    } else {
      "fields"
    };
    self.issues.push(TypeIssue::new(
      NO_FIELD_CODE,
      format!(
        "record literal is missing {plural} {listing} (expected by `{}`)",
        expected.print_abbreviated()
      ),
      IssueAt::Expr(id),
    ));
  }
}
