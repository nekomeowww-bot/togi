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

/// The code of a wrapped syntax diagnostic: the Biome `parse` category.
const SYNTAX_CODE: &str = "parse";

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
  kind: Kind,
}

impl Diagnostic {
  /// Wraps a syntax diagnostic without changing how it renders.
  #[must_use]
  pub fn from_syntax(diagnostic: &SyntaxDiagnostic) -> Self {
    Self {
      code: SYNTAX_CODE.to_owned(),
      message: diagnostic.message(),
      range: diagnostic.range(),
      fixes: diagnostic.fixes().to_vec(),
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
      kind: Kind::Semantic,
    }
  }

  /// A `togi/unsupported` diagnostic: the construct at `range` is outside the
  /// supported subset. `message` reads `not supported yet: …`.
  #[must_use]
  pub fn unsupported(message: impl Into<String>, range: TextRange) -> Self {
    Self::new(UNSUPPORTED_CODE, message, range)
  }

  /// The stable code: `parse` for syntax errors, `togi/…` for later stages.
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
      Kind::Semantic => {
        let error = self
          .clone()
          .with_file_path(path)
          .with_file_source_code(source);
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

  fn message(&self, fmt: &mut biome_diagnostics::console::fmt::Formatter<'_>) -> io::Result<()> {
    match &self.kind {
      Kind::Syntax(diagnostic) => biome_diagnostics::Diagnostic::message(diagnostic.inner(), fmt),
      Kind::Semantic => fmt.write_str(&self.to_string()),
    }
  }

  fn description(&self, fmt: &mut std::fmt::Formatter<'_>) -> fmt::Result {
    match &self.kind {
      Kind::Syntax(diagnostic) =>
        biome_diagnostics::Diagnostic::description(diagnostic.inner(), fmt),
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
      Kind::Semantic => Ok(()),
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
