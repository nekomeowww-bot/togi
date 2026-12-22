use super::{
  Checker,
  ConstructorKind,
  ConstructorTarget,
  ExprId,
  FieldSig,
  IssueAt,
  NON_EXHAUSTIVE_MATCH_CODE,
  Pat,
  PatternId,
  REFUTABLE_PARAMETER_CODE,
  Type,
  TypeData,
  TypeIssue,
  UNREACHABLE_ARM_CODE,
  pat_contains_opaque,
  print_pat,
};

impl Checker<'_> {
  /// A parameter pattern must match every value of the parameter
  /// type (`togi/refutable-parameter`): normalized with the match
  /// exhaustiveness machinery, the pattern is refutable when `_` is
  /// still useful against it. Subjects the analysis cannot read
  /// (still a variable after binding, `Unknown`/`Extern`, or a
  /// normalized pattern containing an opaque test) are not reported.
  pub(super) fn check_refutable_parameter(&mut self, pattern: PatternId, subject: &Type) {
    self.check_irrefutable(pattern, subject, "parameter");
  }

  /// #47: the same irrefutability requirement for a `for` element
  /// pattern or a plain `let` pattern (a refutable `let` needs an
  /// `else` block; see `check_refutable_parameter`).
  pub(super) fn check_irrefutable(&mut self, pattern: PatternId, subject: &Type, kind: &str) {
    let subject = self.resolve(subject);
    if matches!(
      subject.data(),
      TypeData::Var(_) | TypeData::Unknown | TypeData::Extern | TypeData::Never
    ) {
      return;
    }
    let normalized = self.normalize_pattern(pattern, &subject, 0);
    if pat_contains_opaque(&normalized) {
      return;
    }
    let useful = self.useful(
      &[vec![normalized]],
      &[Pat::Wildcard],
      std::slice::from_ref(&subject),
      &[0],
      0,
    );
    if useful.is_some() {
      let message = match kind {
        "for" =>
          "refutable `for` pattern: a `for` pattern must match every element of its iterable"
            .to_owned(),
        "let" => "refutable `let` pattern: a `let` pattern must match every value of its type; \
           use `let … else` or `match` for a pattern that can fail"
          .to_owned(),
        _ => "refutable parameter pattern: a parameter pattern must match every value of its type"
          .to_owned(),
      };
      self.issues.push(TypeIssue::new(
        REFUTABLE_PARAMETER_CODE,
        message,
        IssueAt::Pattern(pattern),
      ));
    }
  }

  /// Exhaustiveness and unreachable-arm analysis for one `match`
  /// (ticket 03), over the patterns normalized against the subject
  /// type. The analysis is Maranget's usefulness algorithm (as in
  /// rustc's `pattern_analysis`): a pattern vector `q` is *useful*
  /// against a matrix of earlier rows when some value matches `q`
  /// but no row. The match is exhaustive when `_` is not useful
  /// against the unguarded arms; an arm is unreachable when its
  /// pattern is not useful against the earlier unguarded arms (a
  /// guarded arm's pattern counts for reachability, never coverage).
  /// Subjects with no enumerable constructors (`Unknown`, `Extern`,
  /// `String`, `Number`, …) are exhaustive only through a catch-all
  /// arm: the witness `_` is then the missing pattern. `Extern` and
  /// `Unknown` subjects additionally never record the match as
  /// proven exhaustive, so codegen keeps their runtime throw.
  pub(super) fn analyze_match(
    &mut self,
    match_id: ExprId,
    subject_ty: &Type,
    arms: &[togi_hir::MatchArm],
  ) {
    let subject = self.resolve(subject_ty);
    if matches!(subject.data(), TypeData::Never) {
      self.exhaustive_matches.insert(match_id);
      return;
    }
    // #47: an empty match (`match x { }`) covers nothing — the
    // coverage analysis below reports it as non-exhaustive with
    // the `_` witness, instead of passing check and throwing
    // `non-exhaustive match` at runtime. (A `Never` subject was
    // handled above and stays vacuously exhaustive.) A bracceless
    // fragment (`let x = match y`, a syntax error already) has no
    // `{` in its source range: leave it to the syntax diagnostic.
    if arms.is_empty() && !self.match_has_braces(match_id) {
      return;
    }
    let pats: Vec<Pat> = arms
      .iter()
      .map(|arm| self.normalize_pattern(arm.pattern, &subject, 0))
      .collect();
    // G3(b): an `Extern` subject whose arms are all `Option`
    // constructors reads as a nullable value (`T | null` from
    // JavaScript): analyze coverage against the `Option<Extern>`
    // domain so `Some`/`None` cover it instead of demanding a
    // catch-all. The subject stays open below (no proven-exhaustive
    // record), so codegen keeps its runtime shape test/throw.
    let open_subject = matches!(subject.data(), TypeData::Extern | TypeData::Unknown);
    let subject =
      if matches!(subject.data(), TypeData::Extern) && pats.iter().all(pat_is_option_ctor) {
        Type::option(Type::extern_())
      } else {
        subject
      };
    // Unreachable arms (a warning; emission continues).
    let mut prior: Vec<Vec<Pat>> = Vec::new();
    for (arm, pat) in arms.iter().zip(&pats) {
      if self
        .useful(
          &prior,
          std::slice::from_ref(pat),
          std::slice::from_ref(&subject),
          std::slice::from_ref(&0),
          0,
        )
        .is_none()
      {
        self.issues.push(TypeIssue::warning(
          UNREACHABLE_ARM_CODE,
          "unreachable match arm: earlier arms already match this pattern",
          IssueAt::Pattern(arm.pattern),
        ));
      }
      if arm.guard.is_none() {
        prior.push(vec![pat.clone()]);
      }
    }
    // Coverage by the unguarded arms, collecting up to three missing
    // witnesses for the diagnostic.
    let mut rows: Vec<Vec<Pat>> = arms
      .iter()
      .zip(&pats)
      .filter(|(arm, _)| arm.guard.is_none())
      .map(|(_, pat)| vec![pat.clone()])
      .collect();
    let mut witnesses: Vec<String> = Vec::new();
    for _ in 0 .. 3 {
      match self.useful(
        &rows,
        &[Pat::Wildcard],
        std::slice::from_ref(&subject),
        std::slice::from_ref(&0),
        0,
      ) {
        Some(witness) => {
          witnesses.push(print_pat(&witness[0]));
          rows.push(witness);
        },
        None => break,
      }
    }
    if witnesses.is_empty() {
      if !open_subject {
        self.exhaustive_matches.insert(match_id);
      }
    } else {
      let listing = witnesses
        .iter()
        .map(|witness| format!("`{witness}`"))
        .collect::<Vec<_>>()
        .join(", ");
      self.issues.push(TypeIssue::new(
        NON_EXHAUSTIVE_MATCH_CODE,
        format!(
          "non-exhaustive match: missing {listing}; add an arm for each missing pattern, or a `_` catch-all arm"
        ),
        IssueAt::Expr(match_id),
      ));
    }
  }

  /// Whether `pattern` contains a constructor (variant/struct
  /// `PathVariant` or record) sub-pattern (#47 for-loop check): the
  /// refutable shapes whose mismatch binds garbage, as opposed to
  /// array/tuple destructuring.
  pub(super) fn pattern_has_constructor(&self, pattern: PatternId, depth: usize) -> bool {
    if depth > 64 {
      return false;
    }
    match self.body.patterns.get(pattern.index()) {
      Some(togi_hir::Pattern::PathVariant { .. } | togi_hir::Pattern::Record { .. }) => true,
      Some(togi_hir::Pattern::Tuple(subs)) => subs
        .iter()
        .any(|sub| self.pattern_has_constructor(*sub, depth + 1)),
      Some(togi_hir::Pattern::Array(elems)) => elems.iter().any(|elem| match elem {
        togi_hir::ArrayPatternElement::Pattern(sub)
        | togi_hir::ArrayPatternElement::Rest(Some(sub)) =>
          self.pattern_has_constructor(*sub, depth + 1),
        togi_hir::ArrayPatternElement::Rest(None) => false,
      }),
      Some(togi_hir::Pattern::Or(alts)) => alts
        .iter()
        .any(|alt| self.pattern_has_constructor(*alt, depth + 1)),
      Some(togi_hir::Pattern::Range { start, end, .. }) =>
        self.pattern_has_constructor(*start, depth + 1)
          || self.pattern_has_constructor(*end, depth + 1),
      _ => false,
    }
  }

  /// Whether the `match` expression at `match_id` was written with
  /// braces (`match x { }`) as opposed to a bracceless fragment a
  /// syntax error already covers (`let x = match y`).
  fn match_has_braces(&self, match_id: ExprId) -> bool {
    let with = togi_hir::function_body_with_source_map(self.db, self.file, self.item_id);
    let Some(range) = with.source_map.expr_ranges.get(match_id.index()) else {
      return false;
    };
    let text = self.file.text(self.db);
    let start = u32::from(range.start()) as usize;
    let end = u32::from(range.end()) as usize;
    text
      .get(start .. end)
      .is_some_and(|slice| slice.contains('{'))
  }

  /// The constructor information `target`'s fields carry in this
  /// pattern's context: declared fields with types instantiated by
  /// the subject's nominal arguments (or `Extern` when the subject
  /// names no such declaration).
  pub(super) fn target_field_sigs(
    &mut self,
    target: &ConstructorTarget,
    subject: &Type,
  ) -> Vec<FieldSig> {
    let expected_args: Vec<Type> = match self.resolve(subject).data() {
      TypeData::Nominal { args, .. } => args.clone(),
      _ => Vec::new(),
    };
    let variant = (target.kind == ConstructorKind::Variant).then_some(target.name.as_str());
    self.constructor_origin(target, &[]).map_or_else(
      || {
        target
          .fields
          .iter()
          .map(|name| FieldSig {
            name: name.clone(),
            ty: Type::extern_(),
          })
          .collect::<Vec<_>>()
      },
      |origin| self.constructor_fields(origin, variant, &expected_args).0,
    )
  }
}

/// Whether a normalized pattern is an `Option` constructor (`Some`
/// or `None`), possibly under an or-pattern (G3(b)).
fn pat_is_option_ctor(pat: &Pat) -> bool {
  match pat {
    Pat::Ctor(ctor) => {
      matches!(&ctor.id, super::CtorId::Core(name) if name == "Some" || name == "None")
    },
    Pat::Or(alternatives) => alternatives.iter().all(pat_is_option_ctor),
    _ => false,
  }
}
