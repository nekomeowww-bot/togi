use std::{
  fmt,
  hash::{Hash, Hasher},
};

use biome_diagnostics::{DiagnosticExt, print_diagnostic_to_string};
use togi_syntax::{Fix, SyntaxDiagnostic, TextRange};

use super::{codes::UNSUPPORTED_CODE, related::RelatedLocation, render::RelatedDiagnostic};

#[derive(Debug, Clone)]
pub(super) enum Kind {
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
  pub(super) code: String,
  pub(super) message: String,
  pub(super) range: Option<TextRange>,
  pub(super) fixes: Vec<Fix>,
  pub(super) hint: Option<String>,
  pub(super) related: Vec<RelatedLocation>,
  pub(super) warning: bool,
  pub(super) kind: Kind,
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
      hint: None,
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
      hint: None,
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

  /// Adds free-text advice: what to do instead, without a machine edit.
  /// Distinct from a [`Fix`], which carries edits a tool can apply.
  #[must_use]
  pub fn with_hint(mut self, hint: impl Into<String>) -> Self {
    self.hint = Some(hint.into());
    self
  }

  /// The free-text advice, if any.
  #[must_use]
  pub fn hint(&self) -> Option<&str> {
    self.hint.as_deref()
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
      && self.hint == other.hint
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
    self.hint.hash(state);
    self.related.hash(state);
    self.warning.hash(state);
  }
}

impl fmt::Display for Diagnostic {
  fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    write!(f, "{}: {}", self.code, self.message)
  }
}
