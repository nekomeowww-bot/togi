use super::{
  BRACE_FIELDS_CODE,
  BindingKind,
  CONSTRUCTOR_SPREAD_CODE,
  CallArg,
  ConstructorKind,
  ConstructorTarget,
  Diagnostic,
  Expr,
  ExprId,
  Fix,
  FixSafety,
  NEVER_CALL_CODE,
  NeverKind,
  POSITIONAL_AFTER_NAMED_CODE,
  PathVariantField,
  Resolver,
  TextEdit,
  TextRange,
  TextSize,
  ctor_display,
  index_of_expr,
  is_js_global,
  target_is_named,
};

impl Resolver<'_> {
  /// `panic(message)` takes exactly one argument; `unreachable()` at most
  /// one (ADR-0013). Named and spread arguments are never accepted here.
  pub(super) fn check_never_call(&mut self, callee: ExprId, args: &[CallArg], kind: NeverKind) {
    let positional = args
      .iter()
      .filter(|arg| matches!(arg, CallArg::Positional(_)))
      .count();
    let has_named_or_spread = args
      .iter()
      .any(|arg| !matches!(arg, CallArg::Positional(_)));
    let valid = !has_named_or_spread
      && match kind {
        NeverKind::Panic => positional == 1,
        NeverKind::Unreachable => positional <= 1,
      };
    if !valid {
      let message = match kind {
        NeverKind::Panic => "`panic` takes exactly one message argument: `panic('…')`",
        NeverKind::Unreachable =>
          "`unreachable` takes at most one message argument: `unreachable()`",
      };
      self.diagnostics.push(Diagnostic::new(
        NEVER_CALL_CODE,
        message.to_owned(),
        self.expr_range(callee),
      ));
    }
  }
}

impl Resolver<'_> {
  /// A fix swapping the delimiters of the construct at `range`: the
  /// opening delimiter is the first `(` or `{` at or after
  /// `search_from`, the closing one the last byte of the range.
  /// `to_braces` picks the replacement pair.
  pub(super) fn delimiter_fix(
    &self,
    range: TextRange,
    search_from: usize,
    brace_fields: bool,
    to_braces: bool,
  ) -> Option<Fix> {
    let source = self.file.text(self.db);
    let open_byte = if brace_fields { b'{' } else { b'(' };
    let open_at = source.as_bytes()[search_from ..]
      .iter()
      .position(|byte| *byte == open_byte)
      .map(|offset| search_from + offset)?;
    let (open_replacement, close_replacement) = if to_braces { ("{", "}") } else { ("(", ")") };
    let close_at = usize::from(range.end()).checked_sub(1)?;
    let expected_close = if brace_fields { b'}' } else { b')' };
    if source.as_bytes().get(close_at) != Some(&expected_close) {
      return None;
    }
    let edit = |at: usize, replacement: &str| -> Option<TextEdit> {
      Some(TextEdit {
        range: TextRange::new(
          TextSize::try_from(at).ok()?,
          TextSize::try_from(at + 1).ok()?,
        ),
        replacement: replacement.to_owned(),
      })
    };
    Some(Fix {
      safety: FixSafety::Exact,
      message: if to_braces {
        "replace `( … )` with `{ … }`".to_owned()
      } else {
        "replace `{ … }` with `( … )`".to_owned()
      },
      edits: vec![
        edit(open_at, open_replacement)?,
        edit(close_at, close_replacement)?,
      ],
    })
  }
}

impl Resolver<'_> {
  /// A fix deleting a unit constructor's empty `{}`/`()` at `range`.
  pub(super) fn empty_delimiters_fix(&self, range: TextRange, search_from: usize) -> Option<Fix> {
    let source = self.file.text(self.db);
    let bytes = source.as_bytes();
    let open_at = (search_from .. bytes.len()).find(|at| matches!(bytes[*at], b'{' | b'('))?;
    let close_at = usize::from(range.end()).checked_sub(1)?;
    if !matches!(bytes.get(close_at), Some(b'}' | b')')) {
      return None;
    }
    Some(Fix {
      safety: FixSafety::Exact,
      message: "drop the empty delimiters".to_owned(),
      edits: vec![TextEdit {
        range: TextRange::new(
          TextSize::try_from(open_at).ok()?,
          TextSize::try_from(close_at + 1).ok()?,
        ),
        replacement: String::new(),
      }],
    })
  }
}

impl Resolver<'_> {
  /// Reports a constructor call written with the wrong delimiters for
  /// its fields (`togi/habit-brace-fields`, ADR-0021): a named-field
  /// constructor in parentheses, or a single unnamed field / unit
  /// variant in braces. A parenthesized call with a named argument was
  /// already diagnosed by the parser, so it is not reported again.
  pub(super) fn check_call_braces(
    &mut self,
    id: ExprId,
    callee: ExprId,
    target: Option<&ConstructorTarget>,
    args: &[CallArg],
    brace_fields: bool,
  ) {
    if self.expr_is_ambiguous(callee) {
      return;
    }
    let range = self.expr_range(id);
    let search_from = usize::from(self.expr_range(callee).end());
    let Some(target) = target else {
      if brace_fields && self.callee_resolved(callee) {
        let callee_range = self.expr_range(callee);
        let source = self.file.text(self.db);
        let name = source
          .get(usize::from(callee_range.start()) .. usize::from(callee_range.end()))
          .unwrap_or_default()
          .trim()
          .to_owned();
        let mut diagnostic = Diagnostic::new(
          BRACE_FIELDS_CODE,
          format!(
            "`{name}` is not a constructor with named fields; call it with parentheses: `{name}(…)`"
          ),
          range,
        );
        if let Some(fix) = self.delimiter_fix(range, search_from, true, false) {
          diagnostic = diagnostic.with_fix(fix);
        }
        self.diagnostics.push(diagnostic);
      }
      return;
    };
    let display = ctor_display(target);
    let named = target_is_named(target);
    if named && !brace_fields {
      if args.iter().all(|arg| !matches!(arg, CallArg::Named { .. })) {
        let mut diagnostic = Diagnostic::new(
          BRACE_FIELDS_CODE,
          format!("`{display}` has named fields, so construct it with braces: `{display} {{ … }}`"),
          range,
        );
        if let Some(fix) = self.delimiter_fix(range, search_from, false, true) {
          diagnostic = diagnostic.with_fix(fix);
        }
        self.diagnostics.push(diagnostic);
      }
    } else if !named && brace_fields {
      let mut diagnostic = if target.fields.is_empty() {
        Diagnostic::new(
          BRACE_FIELDS_CODE,
          format!("`{display}` has no fields, so write it without arguments: `{display}`"),
          range,
        )
      } else {
        Diagnostic::new(
          BRACE_FIELDS_CODE,
          format!("`{display}` takes its single field with parentheses: `{display}(…)`"),
          range,
        )
      };
      let fix = if target.fields.is_empty() {
        self.empty_delimiters_fix(range, search_from)
      } else {
        self.delimiter_fix(range, search_from, true, false)
      };
      if let Some(fix) = fix {
        diagnostic = diagnostic.with_fix(fix);
      }
      self.diagnostics.push(diagnostic);
    }
  }
}

impl Resolver<'_> {
  /// Reports a constructor pattern written with the wrong delimiters
  /// for its fields (see [`Self::check_call_braces`]). A parenthesized
  /// pattern with a named field, a rest, or several fields was already
  /// diagnosed by the parser.
  pub(super) fn check_pattern_braces(
    &mut self,
    target: &ConstructorTarget,
    brace_fields: bool,
    has_rest: bool,
    fields: &[PathVariantField],
    range: TextRange,
  ) {
    let display = ctor_display(target);
    let named = target_is_named(target);
    let search_from = usize::from(range.start());
    if named && !brace_fields {
      let parser_named =
        has_rest || fields.len() > 1 || fields.iter().any(|field| field.name.is_some());
      if !parser_named {
        let mut diagnostic = Diagnostic::new(
          BRACE_FIELDS_CODE,
          format!("`{display}` has named fields, so match it with braces: `{display} {{ … }}`"),
          range,
        );
        if let Some(fix) = self.delimiter_fix(range, search_from, false, true) {
          diagnostic = diagnostic.with_fix(fix);
        }
        self.diagnostics.push(diagnostic);
      }
    } else if !named && brace_fields {
      let mut diagnostic = if target.fields.is_empty() {
        Diagnostic::new(
          BRACE_FIELDS_CODE,
          format!("`{display}` has no fields, so write it without arguments: `{display}`"),
          range,
        )
      } else {
        Diagnostic::new(
          BRACE_FIELDS_CODE,
          format!("`{display}` takes its single field with parentheses: `{display}(…)`"),
          range,
        )
      };
      let fix = if target.fields.is_empty() {
        self.empty_delimiters_fix(range, search_from)
      } else {
        self.delimiter_fix(range, search_from, true, false)
      };
      if let Some(fix) = fix {
        diagnostic = diagnostic.with_fix(fix);
      }
      self.diagnostics.push(diagnostic);
    }
  }
}

impl Resolver<'_> {
  /// Reports a spread in a constructor call that is not a struct update
  /// (`togi/constructor-spread`, ADR-0021).
  pub(super) fn check_constructor_spread(&mut self, target: &ConstructorTarget, value: ExprId) {
    let display = ctor_display(target);
    let message = if target.kind != ConstructorKind::Struct {
      format!(
        "`{display}` is an enum variant, so a spread cannot update it; spread updates a struct only: `Point {{ ...p, x: 5 }}`"
      )
    } else if target.fields.len() <= 1 {
      format!(
        "`{display}` has at most one field, so a spread cannot update it; spread updates a multi-field struct only: `Point {{ ...p, x: 5 }}`"
      )
    } else {
      "a struct-update spread must be the first argument and appear at most once: `Point { ...p, x: 5 }`"
        .to_owned()
    };
    self.diagnostics.push(Diagnostic::new(
      CONSTRUCTOR_SPREAD_CODE,
      message,
      self.expr_range(value),
    ));
  }
}

impl Resolver<'_> {
  /// Constructor punning (ADR-0021): the field a bare name argument puns,
  /// when it names one of `target`'s fields on a named-field constructor.
  pub(super) fn punned_field_name(
    &self,
    target: &ConstructorTarget,
    value: ExprId,
  ) -> Option<String> {
    if target.fields.is_empty() || !target.fields.iter().all(Option::is_some) {
      return None;
    }
    match self.body.exprs.get(index_of_expr(value)) {
      Some(Expr::Name(name))
        if target
          .fields
          .iter()
          .any(|field| field.as_deref() == Some(name.as_str())) =>
        Some(name.clone()),
      _ => None,
    }
  }
}

pub(super) struct PositionalCheck<'a> {
  pub(super) field_name: Option<&'a String>,
  pub(super) seen_named: bool,
  pub(super) multi_named: bool,
  pub(super) pun_field: Option<&'a String>,
  pub(super) unnamed: &'a mut Vec<(TextRange, Option<String>)>,
}

impl Resolver<'_> {
  /// Reports a positional argument to a constructor that may not be
  /// positional there (ADR-0021): after a named argument, or at all on a
  /// multi-field constructor. A punned argument (`pun_field` set) is named.
  pub(super) fn check_positional_argument(
    &mut self,
    target: &ConstructorTarget,
    value: ExprId,
    check: PositionalCheck<'_>,
  ) {
    let PositionalCheck {
      field_name,
      seen_named,
      multi_named,
      pun_field,
      unnamed,
    } = check;
    if pun_field.is_some() {
      return;
    }
    let display = ctor_display(target);
    let range = self.expr_range(value);
    let named_fix = |diagnostic: Diagnostic, field_name: Option<&String>| match field_name {
      Some(field_name) => diagnostic.with_fix(Fix {
        safety: FixSafety::Exact,
        message: format!("name the argument: `{field_name}: …`"),
        edits: vec![TextEdit {
          range: TextRange::empty(range.start()),
          replacement: format!("{field_name}: "),
        }],
      }),
      None => diagnostic,
    };
    if seen_named && (multi_named || target.fields.len() <= 1) {
      let diagnostic = Diagnostic::new(
        POSITIONAL_AFTER_NAMED_CODE,
        format!(
          "positional argument after named arguments in `{display}` construction; name the argument"
        ),
        range,
      );
      let diagnostic = if multi_named {
        named_fix(diagnostic, field_name)
      } else {
        diagnostic
      };
      self.diagnostics.push(diagnostic);
    } else if multi_named {
      // Collected, not reported here: one diagnostic per call (emitted by
      // `call_expr` after the loop) names every unnamed argument and
      // carries one fix naming them all (ADR-0021).
      unnamed.push((range, field_name.cloned()));
    }
  }
}

impl Resolver<'_> {
  /// Whether a call's callee resolved to a value: a binding, a JS global,
  /// or a constructor. An unresolved callee (an unknown name, a failed
  /// import local, a path with `::` that is not a constructor) reports its
  /// own diagnostic; a named-arguments follow-on would be a cascade.
  pub(super) fn callee_resolved(&self, callee: ExprId) -> bool {
    match self.body.exprs.get(index_of_expr(callee)) {
      Some(Expr::Name(name)) => {
        if self.env.failed_import_locals.contains(name) {
          return false;
        }
        if let Some(binding) = self.lookup(name) {
          return binding.kind != BindingKind::ImportEnum;
        }
        self.env.local_structs.contains_key(name)
          || self.env.imported_structs.contains_key(name)
          || is_js_global(name)
          || !self.env.variant_candidates(name).is_empty()
          || !self.effects.candidates(name).is_empty()
      },
      Some(Expr::Path(segments)) =>
        !segments
          .first()
          .is_some_and(|first| self.env.failed_import_locals.contains(first))
          && (self.path_ctor_target(segments).is_some()
            || self.operation_target(segments).is_some()
            || matches!(
              segments.as_slice(),
              [first, second] if second == "new" && (first == "Map" || first == "Set")
            )
            || segments
              .first()
              .is_some_and(|first| self.namespace_target(first).is_some())),
      // Any other callee shape is an expression that resolved as a value
      // (a member access, a closure, a call result).
      _ => true,
    }
  }
}
