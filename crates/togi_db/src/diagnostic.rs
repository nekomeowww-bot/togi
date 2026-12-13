//! The one diagnostic type shared by every compiler stage (ADR-0035).
//!
//! Syntax diagnostics keep their original Biome payload so that a wrapped
//! syntax error renders exactly like `togi parse` renders it, fixes included.
//! Semantic diagnostics (name resolution, HIR lowering, codegen) carry a
//! stable code, a message and a byte range. Biome's category registry is a
//! closed, upstream list, so a togi code such as `togi/unsupported` cannot be
//! a Biome category; it is rendered as a prefix of the message instead.

use std::{
  fmt,
  hash::{Hash, Hasher},
  io,
};

use biome_diagnostics::{DiagnosticExt, print_diagnostic_to_string};
use togi_syntax::{Fix, SyntaxDiagnostic, TextRange};

/// The code of every "not supported yet" diagnostic.
pub const UNSUPPORTED_CODE: &str = "togi/unsupported";

/// The code of a value name that resolves to no binding or JS global.
pub const UNRESOLVED_NAME_CODE: &str = "togi/unresolved-name";

/// The code of a type name that resolves to no declared or built-in type.
pub const UNRESOLVED_TYPE_CODE: &str = "togi/unresolved-type";

/// The code of an item name defined twice in one namespace of a module.
pub const DUPLICATE_ITEM_CODE: &str = "togi/duplicate-item";

/// The code of an assignment to a binding not declared `mut`.
pub const ASSIGN_TO_IMMUTABLE_CODE: &str = "togi/assign-to-immutable";

/// The code of a closure assigning to a `let mut` binding declared
/// outside the closure (ADR-0006).
pub const MUTABLE_CAPTURE_CODE: &str = "togi/mutable-capture";

/// The code of a bare variant name matching variants of several enums.
pub const AMBIGUOUS_VARIANT_CODE: &str = "togi/ambiguous-variant";

/// The code of an enum variant field named like the discriminant tag.
pub const TAG_FIELD_CLASH_CODE: &str = "togi/tag-field-clash";

/// The code of an import or re-export of a name the target togi module
/// does not export (ADR-0031).
pub const MISSING_EXPORT_CODE: &str = "togi/missing-export";

/// The code of a name brought in by two `export *` re-exports (ADR-0018).
pub const EXPORT_STAR_CLASH_CODE: &str = "togi/export-star-clash";

/// The code of an import cycle among togi modules (ADR-0031).
pub const IMPORT_CYCLE_CODE: &str = "togi/import-cycle";

/// The code of a relative `.tg` specifier naming no file in the package.
pub const UNRESOLVED_MODULE_CODE: &str = "togi/unresolved-module";

/// The code of an or-pattern whose alternatives bind different names.
pub const OR_PATTERN_CODE: &str = "togi/or-pattern";

/// The code of a `PascalCase` pattern name that is no variant or constant
/// in scope (ADR-0008: such a name never binds).
pub const UNKNOWN_VARIANT_CODE: &str = "togi/unknown-variant";

/// The code of a pattern field that does not name a declared field of a
/// multi-field constructor, or names a field the constructor lacks.
pub const PATTERN_FIELD_CODE: &str = "togi/pattern-field";

/// The code of a positional argument to a constructor with more than one
/// field (ADR-0021: every argument must be named then).
pub const UNNAMED_CONSTRUCTION_CODE: &str = "togi/unnamed-construction";

/// The code of a positional constructor argument after a named one.
pub const POSITIONAL_AFTER_NAMED_CODE: &str = "togi/positional-after-named";

/// The code of an unnamed field of a multi-field struct or variant
/// declaration (ADR-0021: every field must have a name then).
pub const UNNAMED_FIELD_CODE: &str = "togi/unnamed-field";

/// The code of a line in a `'''…'''` string that does not start with the
/// indentation of its closing `'''` (ADR-0008).
pub const MULTILINE_INDENT_CODE: &str = "togi/multiline-indent";

/// The code of a call to a built-in `panic`/`unreachable` (ADR-0013) with
/// the wrong arguments.
pub const NEVER_CALL_CODE: &str = "togi/never-call";

/// The code of a spread in a constructor call where spread is not allowed
/// (a variant or single-field constructor, or not the sole first argument).
pub const CONSTRUCTOR_SPREAD_CODE: &str = "togi/constructor-spread";

/// The code of `new` applied to a togi struct or variant constructor.
pub const NEW_CONSTRUCTOR_CODE: &str = "togi/new-constructor";

/// The code of a relative module specifier with no file extension
/// (ADR-0031: the extension is required).
pub const MISSING_EXTENSION_CODE: &str = "togi/missing-extension";

/// The code of a value whose type does not match the expected type
/// (ADR-0003).
pub const TYPE_MISMATCH_CODE: &str = "togi/type-mismatch";

/// The code of a named-function parameter without a `: Type` annotation
/// (ADR-0003: parameter types are required).
pub const MISSING_ANNOTATION_CODE: &str = "togi/missing-annotation";

/// The code of an exported function without a `-> Type` return annotation
/// (ADR-0003: an exported return type is part of the interface).
pub const MISSING_RETURN_TYPE_CODE: &str = "togi/missing-return-type";

/// The code of a `type` alias that (directly or indirectly) expands to
/// itself.
pub const CYCLIC_ALIAS_CODE: &str = "togi/cyclic-alias";

/// The code of a fresh record literal carrying a field the expected
/// record type does not declare (ADR-0003's excess-property rule).
pub const EXCESS_FIELD_CODE: &str = "togi/excess-field";

/// The code of a value used where an `Int` is required (an index, a
/// range bound) that is not an `Int` (ADR-0017).
pub const INT_EXPECTED_CODE: &str = "togi/int-expected";

/// The code of a private function in a recursive call-graph cycle
/// without a return-type annotation (ADR-0003).
pub const RECURSIVE_INFERENCE_CODE: &str = "togi/recursive-inference";

/// A `match` that does not cover every value of its subject type
/// (for `Extern`/`Unknown` subjects, one without a catch-all arm).
pub const NON_EXHAUSTIVE_MATCH_CODE: &str = "togi/non-exhaustive-match";

/// A `match` arm that can never be reached because earlier arms
/// already cover its pattern. Reported as a warning: emission
/// continues.
pub const UNREACHABLE_ARM_CODE: &str = "togi/unreachable-arm";

/// A function or closure parameter pattern that does not match every
/// value of the parameter type (ADR-0008 "Functional forms").
pub const REFUTABLE_PARAMETER_CODE: &str = "togi/refutable-parameter";

/// More than one `_` capture hole in a single call (ADR-0008
/// "Functional forms", ticket 03).
pub const MULTIPLE_CAPTURES_CODE: &str = "togi/multiple-captures";

/// A call `value.name(…)` on a nominal receiver that names no method
/// (and no field of function type) of the receiver's type.
pub const NO_METHOD_CODE: &str = "togi/no-method";

/// A field access or construction naming a field the record, struct
/// or variant does not have — or a construction omitting a required
/// field.
pub const NO_FIELD_CODE: &str = "togi/no-field";

/// An exported function whose inferred effects are not declared
/// (ADR-0007: exported functions must write their effect row).
pub const MISSING_EFFECTS_CODE: &str = "togi/missing-effects";

/// A function value whose effect row does not fit the expected row
/// (for example an effectful closure where a pure `fn(T) -> U` is
/// expected).
pub const EFFECT_MISMATCH_CODE: &str = "togi/effect-mismatch";

/// A call whose row definitely includes `Async` without a `.await`
/// (ADR-0007).
pub const MISSING_AWAIT_CODE: &str = "togi/missing-await";

/// A `.await` on a value that is neither a `Promise`/`Extern` nor a
/// call whose row definitely includes `Async`.
pub const NEEDLESS_AWAIT_CODE: &str = "togi/needless-await";

/// An unhandled non-native effect performed by module top-level code.
pub const UNHANDLED_EFFECT_CODE: &str = "togi/unhandled-effect";

/// A `handle` that does not cover every operation of an effect it
/// handles (ADR-0007).
pub const MISSING_HANDLER_CLAUSE_CODE: &str = "togi/missing-handler-clause";

/// A bare operation name provided by several effects in scope.
pub const AMBIGUOUS_OPERATION_CODE: &str = "togi/ambiguous-operation";

/// Two different effects with one name in a single row: handlers are
/// keyed by effect name, so such a row has no evidence object (ADR-0007).
pub const EFFECT_NAME_CLASH_CODE: &str = "togi/effect-name-clash";

/// A method declaration whose receiver is not a `struct`/`enum`
/// declared in this module (ADR-0021, ADR-0005): methods attach only
/// to nominal types, in the module that declares the type.
pub const INVALID_METHOD_RECEIVER_CODE: &str = "togi/invalid-method-receiver";

/// A second location a diagnostic points at, e.g. "first defined here" for a
/// duplicate item. Rendered (by [`Diagnostic::render`]) as a log line plus a
/// code frame under the main frame.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RelatedLocation {
  message: String,
  range: TextRange,
}

impl RelatedLocation {
  /// A related location with a short label such as `first defined here`.
  #[must_use]
  pub fn new(message: impl Into<String>, range: TextRange) -> Self {
    Self {
      message: message.into(),
      range,
    }
  }

  /// The label shown above the related frame.
  #[must_use]
  pub fn message(&self) -> &str {
    &self.message
  }

  /// Where the related location is.
  #[must_use]
  pub const fn range(&self) -> TextRange {
    self.range
  }
}

#[derive(Debug, Clone)]
enum Kind {
  /// A parser diagnostic, retained whole so its rendering (detail frames,
  /// hints) is unchanged.
  Syntax(SyntaxDiagnostic),
  /// A diagnostic built by a later stage from a code, message and range.
  Semantic,
}

/// A problem found by any compiler stage: syntax, HIR lowering, name
/// resolution or code generation. All stages render through
/// [`Diagnostic::render`], so errors from every stage look the same.
#[derive(Debug, Clone)]
pub struct Diagnostic {
  code: String,
  message: String,
  range: Option<TextRange>,
  fixes: Vec<Fix>,
  related: Vec<RelatedLocation>,
  warning: bool,
  kind: Kind,
}

impl Diagnostic {
  /// Wraps a syntax diagnostic without changing how it renders.
  #[must_use]
  pub fn from_syntax(diagnostic: &SyntaxDiagnostic) -> Self {
    Self {
      code: diagnostic.code().to_owned(),
      message: diagnostic.message().to_owned(),
      range: diagnostic.range(),
      fixes: diagnostic.fixes().to_vec(),
      related: Vec::new(),
      warning: false,
      kind: Kind::Syntax(diagnostic.clone()),
    }
  }

  /// A semantic diagnostic with a stable code such as `togi/unsupported`.
  #[must_use]
  pub fn new(code: impl Into<String>, message: impl Into<String>, range: TextRange) -> Self {
    Self {
      code: code.into(),
      message: message.into(),
      range: Some(range),
      fixes: Vec::new(),
      related: Vec::new(),
      warning: false,
      kind: Kind::Semantic,
    }
  }

  /// A warning diagnostic: printed like an error but it does not stop
  /// emission or make `togi check`/`build` fail (for example an
  /// unreachable `match` arm).
  #[must_use]
  pub fn warning(code: impl Into<String>, message: impl Into<String>, range: TextRange) -> Self {
    let mut diagnostic = Self::new(code, message, range);
    diagnostic.warning = true;
    diagnostic
  }

  /// Whether this diagnostic is a warning rather than an error.
  #[must_use]
  pub const fn is_warning(&self) -> bool {
    self.warning
  }

  /// Adds a related location (see [`RelatedLocation`]), e.g. the first
  /// definition of a duplicated item.
  #[must_use]
  pub fn with_related(mut self, message: impl Into<String>, range: TextRange) -> Self {
    self.related.push(RelatedLocation::new(message, range));
    self
  }

  /// Adds a machine-applicable fix (see [`Fix`]), e.g. qualifying an
  /// ambiguous bare variant or inserting a `#[tag(…)]` attribute.
  #[must_use]
  pub fn with_fix(mut self, fix: Fix) -> Self {
    self.fixes.push(fix);
    self
  }

  /// Related locations, in the order they were added.
  #[must_use]
  pub fn related(&self) -> &[RelatedLocation] {
    &self.related
  }

  /// A `togi/unsupported` diagnostic: the construct at `range` is outside the
  /// supported subset. `message` reads `not supported yet: …`.
  #[must_use]
  pub fn unsupported(message: impl Into<String>, range: TextRange) -> Self {
    Self::new(UNSUPPORTED_CODE, message, range)
  }

  /// The stable code: `togi/syntax` (or a `togi/habit-…` code) for syntax
  /// errors, `togi/…` for later stages.
  #[must_use]
  pub fn code(&self) -> &str {
    &self.code
  }

  /// The message, without location or code.
  #[must_use]
  pub fn message(&self) -> &str {
    &self.message
  }

  /// Where the problem is.
  #[must_use]
  pub const fn range(&self) -> Option<TextRange> {
    self.range
  }

  /// Machine-applicable fixes that resolve the problem, if any.
  #[must_use]
  pub fn fixes(&self) -> &[Fix] {
    &self.fixes
  }

  /// Renders the diagnostic with a code frame, exactly as `togi parse`
  /// renders syntax diagnostics.
  #[must_use]
  pub fn render(&self, path: &str, source: &str) -> String {
    match &self.kind {
      Kind::Syntax(diagnostic) => diagnostic.render(path, source),
      Kind::Semantic if self.related.is_empty() => {
        let error = self
          .clone()
          .with_file_path(path)
          .with_file_source_code(source);
        print_diagnostic_to_string(&error)
      },
      // The related-location frames need the path and source, which only
      // `render` has; the wrapper below owns copies and emits full frames.
      Kind::Semantic => {
        let wrapped = RelatedDiagnostic {
          inner: self.clone(),
          path: path.to_owned(),
          source: source.to_owned(),
        };
        let error = wrapped.with_file_path(path).with_file_source_code(source);
        print_diagnostic_to_string(&error)
      },
    }
  }
}

impl PartialEq for Diagnostic {
  fn eq(&self, other: &Self) -> bool {
    self.code == other.code
      && self.message == other.message
      && self.range == other.range
      && self.fixes == other.fixes
      && self.related == other.related
      && self.warning == other.warning
  }
}

impl Eq for Diagnostic {}

impl Hash for Diagnostic {
  fn hash<H: Hasher>(&self, state: &mut H) {
    // Fixes are compared by `Eq` but not hashed (they have no `Hash` impl):
    // equal diagnostics still hash equally, unequal ones may collide.
    self.code.hash(state);
    self.message.hash(state);
    self.range.hash(state);
    self.related.hash(state);
    self.warning.hash(state);
  }
}

impl fmt::Display for Diagnostic {
  fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    write!(f, "{}: {}", self.code, self.message)
  }
}

impl biome_diagnostics::Diagnostic for Diagnostic {
  fn category(&self) -> Option<&'static biome_diagnostics::Category> {
    match &self.kind {
      Kind::Syntax(diagnostic) => biome_diagnostics::Diagnostic::category(diagnostic.inner()),
      Kind::Semantic => None,
    }
  }

  fn severity(&self) -> biome_diagnostics::Severity {
    match &self.kind {
      Kind::Syntax(diagnostic) => biome_diagnostics::Diagnostic::severity(diagnostic.inner()),
      Kind::Semantic if self.warning => biome_diagnostics::Severity::Warning,
      Kind::Semantic => biome_diagnostics::Severity::Error,
    }
  }

  fn message(&self, fmt: &mut biome_diagnostics::console::fmt::Formatter<'_>) -> io::Result<()> {
    match &self.kind {
      Kind::Syntax(diagnostic) =>
        fmt.write_str(&format!("{}: {}", self.code, diagnostic.message())),
      Kind::Semantic => fmt.write_str(&self.to_string()),
    }
  }

  fn description(&self, fmt: &mut std::fmt::Formatter<'_>) -> fmt::Result {
    match &self.kind {
      Kind::Syntax(diagnostic) => write!(fmt, "{}: {}", self.code, diagnostic.message()),
      Kind::Semantic => write!(fmt, "{self}"),
    }
  }

  fn location(&self) -> biome_diagnostics::Location<'_> {
    match &self.kind {
      Kind::Syntax(diagnostic) => biome_diagnostics::Diagnostic::location(diagnostic.inner()),
      Kind::Semantic => biome_diagnostics::Location::builder()
        .span(&self.range)
        .build(),
    }
  }

  fn advices(&self, visitor: &mut dyn biome_diagnostics::Visit) -> io::Result<()> {
    match &self.kind {
      Kind::Syntax(diagnostic) =>
        biome_diagnostics::Diagnostic::advices(diagnostic.inner(), visitor),
      // Without a path/source (only `render` has them) a related location
      // can only be a log line; `render` uses `RelatedDiagnostic` to add
      // the code frame as well.
      Kind::Semantic => {
        for related in &self.related {
          visitor.record_log(biome_diagnostics::LogCategory::Info, &related.message)?;
        }
        for fix in &self.fixes {
          visitor.record_log(
            biome_diagnostics::LogCategory::Info,
            &format!("fix: {}", fix.message),
          )?;
        }
        Ok(())
      },
    }
  }

  fn verbose_advices(&self, visitor: &mut dyn biome_diagnostics::Visit) -> io::Result<()> {
    match &self.kind {
      Kind::Syntax(diagnostic) =>
        biome_diagnostics::Diagnostic::verbose_advices(diagnostic.inner(), visitor),
      Kind::Semantic => Ok(()),
    }
  }
}

/// `render`-only wrapper that owns the path and source so related locations
/// render as a labelled code frame, exactly like a syntax diagnostic's hint
/// frames. Owned strings keep it `'static`, which `DiagnosticExt` requires.
#[derive(Debug)]
struct RelatedDiagnostic {
  inner: Diagnostic,
  path: String,
  source: String,
}

impl RelatedDiagnostic {
  fn frame<'a>(&'a self, range: &'a TextRange) -> biome_diagnostics::Location<'a> {
    biome_diagnostics::Location::builder()
      .resource(&self.path)
      .span(range)
      .source_code(&self.source)
      .build()
  }
}

impl biome_diagnostics::Diagnostic for RelatedDiagnostic {
  fn category(&self) -> Option<&'static biome_diagnostics::Category> {
    biome_diagnostics::Diagnostic::category(&self.inner)
  }

  fn severity(&self) -> biome_diagnostics::Severity {
    biome_diagnostics::Diagnostic::severity(&self.inner)
  }

  fn message(&self, fmt: &mut biome_diagnostics::console::fmt::Formatter<'_>) -> io::Result<()> {
    biome_diagnostics::Diagnostic::message(&self.inner, fmt)
  }

  fn description(&self, fmt: &mut std::fmt::Formatter<'_>) -> fmt::Result {
    biome_diagnostics::Diagnostic::description(&self.inner, fmt)
  }

  fn location(&self) -> biome_diagnostics::Location<'_> {
    self.inner.range.as_ref().map_or_else(
      || biome_diagnostics::Location::builder().build(),
      |range| self.frame(range),
    )
  }

  fn advices(&self, visitor: &mut dyn biome_diagnostics::Visit) -> io::Result<()> {
    for related in &self.inner.related {
      visitor.record_log(biome_diagnostics::LogCategory::Info, &related.message)?;
      visitor.record_frame(self.frame(&related.range))?;
    }
    for fix in &self.inner.fixes {
      visitor.record_log(
        biome_diagnostics::LogCategory::Info,
        &format!("fix: {}", fix.message),
      )?;
    }
    Ok(())
  }

  fn verbose_advices(&self, visitor: &mut dyn biome_diagnostics::Visit) -> io::Result<()> {
    let _ = visitor;
    Ok(())
  }
}
