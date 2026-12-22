use super::{
  ArrayPatternElement,
  BRACE_FIELDS_CODE,
  BTreeMap,
  BTreeSet,
  ConstructorKind,
  ConstructorTarget,
  Diagnostic,
  Fix,
  FixSafety,
  NumberConstant,
  OR_PATTERN_CODE,
  PATTERN_FIELD_CODE,
  PathVariantField,
  Pattern,
  PatternId,
  ResolvedPattern,
  Resolver,
  TextEdit,
  TextRange,
  VariantPatternField,
  VariantPatternInfo,
  ctor_display,
  did_you_mean,
  field_runtime_key,
  index_of_pattern,
  is_pascal_case,
  matched_field,
  pattern_bind_name,
  pattern_binds,
};

impl Resolver<'_> {
  /// Binds a pattern with duplicate detection scoped to this one
  /// pattern (nested recursive calls share the tracking).
  pub(super) fn bind_pattern(&mut self, pattern: PatternId, test: bool) {
    if self.pattern_binds.is_some() {
      self.bind_pattern_inner(pattern, test);
      return;
    }
    self.pattern_binds = Some(BTreeMap::new());
    self.bind_pattern_inner(pattern, test);
    self.pattern_binds = None;
  }

  /// Binds a pattern's names and classifies its constructor uses on
  /// the way. In a *test* context (a match arm, `if let` / `while let`,
  /// a `let … else` pattern) a bare identifier that uniquely names a
  /// variant is that variant (binding nothing); in a plain binding
  /// context (`let Circle = 1`, a `for` variable) every identifier
  /// binds — a local binding shadows a constructor of the same name.
  #[allow(
    clippy::too_many_lines,
    reason = "one arm per pattern form, mirroring the HIR pattern enum"
  )]
  fn bind_pattern_inner(&mut self, pattern: PatternId, test: bool) {
    match self.body.patterns.get(index_of_pattern(pattern)).cloned() {
      Some(Pattern::Bind { name, mutable }) => self.bind_leaf(pattern, &name, mutable),
      Some(Pattern::Identifier { name, mutable }) => {
        if test && !mutable && name != "_" && !name.is_empty() {
          let candidates = self.env.variant_candidates(&name);
          if !candidates.is_empty() {
            self.record_pattern_candidates(pattern, &candidates);
            let target = candidates.into_iter().next().expect("candidates exist");
            self.record_pattern(
              pattern,
              ResolvedPattern::Constructor(VariantPatternInfo {
                target,
                fields: Vec::new(),
              }),
            );
            return;
          }
          // A PascalCase name never binds (ADR-0008/0022): with no variant
          // or constant behind it, it is an unknown variant, not a
          // catch-all. CamelCase names and `_` still bind below.
          if is_pascal_case(&name) {
            let range = self.pattern_range(pattern);
            self.unknown_variant(&name, range);
            return;
          }
        }
        self.bind_leaf(pattern, &name, mutable);
      },
      Some(Pattern::Tuple(elements)) =>
        for element in elements {
          self.bind_pattern(element, test);
        },
      Some(Pattern::Array(elements)) =>
        for element in elements {
          match element {
            ArrayPatternElement::Pattern(pattern) | ArrayPatternElement::Rest(Some(pattern)) =>
              self.bind_pattern(pattern, test),
            ArrayPatternElement::Rest(None) => {},
          }
        },
      Some(Pattern::Or(alternatives)) => {
        let range = self.pattern_range(pattern);
        let mut expected: Option<BTreeSet<String>> = None;
        // Each alternative starts from the names bound outside the
        // or-pattern, so alternatives binding the same name (the
        // required shape) are not duplicates of each other. The first
        // alternative's bindings become the pattern's bindings.
        let base = self.pattern_binds.clone().unwrap_or_default();
        let mut merged: Option<BTreeMap<String, TextRange>> = None;
        for alternative in &alternatives {
          self.pattern_binds = Some(base.clone());
          self.bind_pattern(*alternative, test);
          if merged.is_none() {
            merged.clone_from(&self.pattern_binds);
          }
          let classified: BTreeMap<PatternId, ResolvedPattern> =
            self.patterns.iter().cloned().collect();
          let binds: BTreeSet<String> = pattern_binds(
            self.body,
            *alternative,
            &classified,
            &self.map.pattern_ranges,
          )
          .into_iter()
          .map(|(name, _, _)| name)
          .collect();
          match &expected {
            None => expected = Some(binds),
            Some(first) if *first != binds => {
              let list = |names: &BTreeSet<String>| {
                if names.is_empty() {
                  "nothing".to_owned()
                } else {
                  names
                    .iter()
                    .map(|name| format!("`{name}`"))
                    .collect::<Vec<_>>()
                    .join(", ")
                }
              };
              self.diagnostics.push(Diagnostic::new(
                OR_PATTERN_CODE,
                format!(
                  "or-pattern alternatives must bind the same names (the first binds {}; this one binds {})",
                  list(first),
                  list(&binds)
                ),
                range,
              ));
            },
            Some(_) => {},
          }
        }
        self.pattern_binds = Some(merged.unwrap_or(base));
      },
      Some(Pattern::Range { start, end, .. }) => {
        self.bind_pattern(start, test);
        self.bind_pattern(end, test);
      },
      Some(Pattern::Record { fields, .. }) =>
        for field in fields {
          self.bind_pattern(field.pattern, test);
        },
      Some(Pattern::PathVariant {
        segments,
        fields,
        has_arguments,
        brace_fields,
        has_rest,
      }) => self.path_pattern(
        pattern,
        &segments,
        WrittenPath {
          fields: &fields,
          has_arguments,
          brace_fields,
          has_rest,
        },
        test,
      ),
      _ => {},
    }
  }
}

#[derive(Clone, Copy)]
pub(super) struct WrittenPath<'a> {
  pub(super) fields: &'a [PathVariantField],
  pub(super) has_arguments: bool,
  pub(super) brace_fields: bool,
  pub(super) has_rest: bool,
}

impl Resolver<'_> {
  /// Classifies a path pattern: a constructor pattern (fields bound
  /// through their assignments), a numeric constant, a type test
  /// (single-segment unknown), or unsupported (qualified unknown).
  pub(super) fn path_pattern(
    &mut self,
    pattern: PatternId,
    segments: &[String],
    written: WrittenPath<'_>,
    test: bool,
  ) {
    let WrittenPath {
      fields,
      has_arguments,
      brace_fields,
      has_rest,
    } = written;
    let range = self.pattern_range(pattern);
    if !has_arguments
      && segments.len() == 2
      && segments[0] == "Number"
      && (segments[1] == "NaN" || segments[1] == "Infinity")
    {
      let constant = if segments[1] == "NaN" {
        NumberConstant::NaN
      } else {
        NumberConstant::Infinity
      };
      self.record_pattern(pattern, ResolvedPattern::NumberConstant(constant));
      return;
    }
    let target = self.path_ctor_target(segments).or_else(|| match segments {
      [name] => self.env.struct_in_scope(name),
      _ => None,
    });
    if let Some(target) = target {
      self.check_pattern_braces(&target, brace_fields, has_rest, fields, range);
      let resolved_fields = self.assigned_fields(&target, fields, true, brace_fields);
      self.record_pattern(
        pattern,
        ResolvedPattern::Constructor(VariantPatternInfo {
          target,
          fields: resolved_fields,
        }),
      );
      for field in fields {
        self.bind_pattern(field.pattern, test);
      }

      return;
    }
    if let [name] = segments {
      let candidates = self.env.variant_candidates(name);
      if !candidates.is_empty() {
        self.record_pattern_candidates(pattern, &candidates);
        // With several candidates the field assignment (and its
        // diagnostics) belong to whichever variant inference chooses
        // by subject type; resolution assigns against the first only
        // so sub-patterns still bind, without reporting field errors
        // that may belong to another candidate.
        let diagnose = candidates.len() == 1;
        let target = candidates.into_iter().next().expect("candidates exist");
        if diagnose {
          self.check_pattern_braces(&target, brace_fields, has_rest, fields, range);
        }

        let resolved_fields = self.assigned_fields(&target, fields, diagnose, brace_fields);
        self.record_pattern(
          pattern,
          ResolvedPattern::Constructor(VariantPatternInfo {
            target,
            fields: resolved_fields,
          }),
        );
        for field in fields {
          self.bind_pattern(field.pattern, test);
        }

        return;
      }
      // A single-segment name that is no struct/variant is a
      // type-test pattern (`String(s)`, ADR-0019).
      if brace_fields && has_arguments {
        let name = segments.first().cloned().unwrap_or_default();
        let mut diagnostic = Diagnostic::new(
          BRACE_FIELDS_CODE,
          format!("`{name}` is a type test, so match it with parentheses: `{name}(…)`"),
          range,
        );
        if let Some(fix) = self.delimiter_fix(range, usize::from(range.start()), true, false) {
          diagnostic = diagnostic.with_fix(fix);
        }
        self.diagnostics.push(diagnostic);
      }
      self.record_pattern(pattern, ResolvedPattern::TypeTest);
      if let Some(first) = fields.first() {
        self.bind_pattern(first.pattern, test);
      }
    } else {
      // A qualified variant of an enum whose import failed is the link
      // diagnostic's cascade, not a second mistake.
      if !segments
        .first()
        .is_some_and(|first| self.env.failed_import_locals.contains(first))
      {
        self.diagnostics.push(Diagnostic::unsupported(
          "not supported yet: variant patterns with ::".to_owned(),
          range,
        ));
      }
      for field in fields {
        self.bind_pattern(field.pattern, test);
      }
    }
  }
}

impl Resolver<'_> {
  /// Reports an explicit pattern field `key_name: pattern` naming a field
  /// `target` does not declare (`togi/pattern-field`).
  pub(super) fn unknown_explicit_field(
    &mut self,
    target: &ConstructorTarget,
    display: &str,
    key_name: &str,
    range: TextRange,
  ) {
    let declared: BTreeSet<String> = target.fields.iter().flatten().cloned().collect();
    let suffix = did_you_mean(key_name, &declared).map_or_else(String::new, |suggestion| {
      format!("; did you mean `{suggestion}`?")
    });
    self.diagnostics.push(Diagnostic::new(
      PATTERN_FIELD_CODE,
      format!("`{display}` has no field `{key_name}`{suffix}"),
      range,
    ));
  }
}

impl Resolver<'_> {
  /// Reports a pattern field of a multi-field constructor that does not
  /// name its field (`togi/pattern-field`). A machine-applicable fix is
  /// offered only when the binder matches exactly one declared field by
  /// prefix or by close edit distance (`h` → `height`, `wdith` → `width`):
  /// mapping binders by position would bake in the very bug this
  /// diagnostic exists for. Otherwise the message lists the fields and
  /// carries no fix.
  pub(super) fn unnamed_pattern_field(
    &mut self,
    display: &str,
    bind_name: Option<&String>,
    declared: &[String],
    range: TextRange,
  ) {
    let fields = declared
      .iter()
      .map(|field| format!("`{field}`"))
      .collect::<Vec<_>>()
      .join(", ");
    let matched = bind_name.and_then(|name| matched_field(name, declared));
    let mut diagnostic = bind_name.map_or_else(
      || {
        Diagnostic::new(
          PATTERN_FIELD_CODE,
          if declared.len() == 1 {
            format!("patterns for `{display}` must name its field; fields are {fields}")
          } else {
            format!(
              "patterns for `{display}` must name the field when it has more \
               than one field; fields are {fields}"
            )
          },
          range,
        )
      },
      |name| {
        let write = matched.as_ref().map_or_else(
          || format!("; fields are {fields}"),
          |field_name| format!("; name the field: `{field_name}: {name}`"),
        );
        Diagnostic::new(
          PATTERN_FIELD_CODE,
          format!("`{display}` has no field `{name}`{write}"),
          range,
        )
      },
    );
    if let Some(field_name) = matched {
      diagnostic = diagnostic.with_fix(Fix {
        safety: FixSafety::Exact,
        message: format!("name the field: `{field_name}: …`"),
        edits: vec![TextEdit {
          range: TextRange::empty(range.start()),
          replacement: format!("{field_name}: "),
        }],
      });
    }
    self.diagnostics.push(diagnostic);
  }
}

impl Resolver<'_> {
  /// Assigns a constructor pattern's written fields to the declared
  /// fields of `target` and reports the fields that do not name theirs
  /// (`togi/pattern-field`, ADR-0008): an explicit `name: pattern` goes
  /// to its field (unknown names are reported); in a pattern for a
  /// constructor with more than one field a bare name must be a field
  /// name (punning) and any other pattern must carry its field's name.
  /// Single-field constructors bind positionally, and a declaration that
  /// already errored for unnamed fields is not reported again here.
  pub(super) fn assigned_fields(
    &mut self,
    target: &ConstructorTarget,
    written: &[PathVariantField],
    diagnose: bool,
    brace_fields: bool,
  ) -> Vec<VariantPatternField> {
    let body = self.body;
    let display = ctor_display(target);
    let all_named = !target.fields.is_empty() && target.fields.iter().all(Option::is_some);
    // Several fields always bind by name; in braces a single named
    // field does too (`Circle { r }` names no field), while in
    // parentheses it still binds positionally under the delimiter
    // habit diagnostic.
    let picky = all_named
      && matches!(
        target.kind,
        ConstructorKind::Struct | ConstructorKind::Variant
      )
      && (target.fields.len() > 1 || brace_fields);
    let mut assigned = vec![false; target.fields.len()];
    let mut fields = Vec::new();
    for field in written {
      let sub_range = self.pattern_range(field.pattern);
      let bind_name = pattern_bind_name(body, field.pattern);
      let is_wildcard = matches!(
        body.patterns.get(index_of_pattern(field.pattern)),
        Some(Pattern::Wildcard)
      );
      let (index, fallback): (Option<usize>, String) = if let Some(key_name) = &field.name {
        let index = target
          .fields
          .iter()
          .position(|field_name| field_name.as_deref() == Some(key_name.as_str()));
        if index.is_none() && all_named && diagnose {
          self.unknown_explicit_field(target, &display, key_name, sub_range);
        }
        (index, key_name.clone())
      } else {
        // A punned name goes to the field of its name when there is one.
        let named_index = bind_name.as_deref().and_then(|name| {
          target
            .fields
            .iter()
            .position(|field_name| field_name.as_deref() == Some(name))
        });
        if picky && named_index.is_none() && !is_wildcard && diagnose {
          let declared: Vec<String> = target.fields.iter().filter_map(Clone::clone).collect();
          self.unnamed_pattern_field(&display, bind_name.as_ref(), &declared, sub_range);
        }
        let index = named_index
          .filter(|index| !assigned[*index])
          .or_else(|| assigned.iter().position(|done| !*done));
        (index, bind_name.unwrap_or_default())
      };
      if let Some(index) = index {
        assigned[index] = true;
      }
      fields.push(VariantPatternField {
        key: field_runtime_key(target, index, &fallback),
        pattern: field.pattern,
      });
    }
    fields
  }
}
