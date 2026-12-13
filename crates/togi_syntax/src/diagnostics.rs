//! Syntax diagnostics: a message, a byte range, and optional machine-applicable
//! fixes, rendered with `biome_diagnostics`.

use biome_diagnostics::{DiagnosticExt, print_diagnostic_to_string};
use biome_parser::diagnostic::ParseDiagnostic;
use biome_rowan::TextRange;

/// A text replacement that is part of a [`Fix`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextEdit {
  /// The range to replace.
  pub range: TextRange,
  /// The new text.
  pub replacement: String,
}

/// A machine-applicable fix: applying all its edits resolves the diagnostic.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fix {
  /// What the fix does, for people.
  pub message: String,
  /// The edits, in source order, not overlapping.
  pub edits: Vec<TextEdit>,
}

/// A problem found while parsing.
#[derive(Debug, Clone)]
pub struct SyntaxDiagnostic {
  inner: ParseDiagnostic,
  fixes: Vec<Fix>,
}

impl SyntaxDiagnostic {
  pub(crate) const fn new(inner: ParseDiagnostic, fixes: Vec<Fix>) -> Self {
    Self { inner, fixes }
  }

  /// The underlying Biome diagnostic, for renderers that share the syntax
  /// diagnostic representation (the shared diagnostic type in `togi_db`).
  #[must_use]
  pub const fn inner(&self) -> &ParseDiagnostic {
    &self.inner
  }

  /// The message, without location.
  #[must_use]
  pub fn message(&self) -> String {
    self.inner.message.to_string()
  }

  /// Where the problem is.
  #[must_use]
  pub fn range(&self) -> Option<TextRange> {
    self.inner.span()
  }

  /// Fixes that resolve the problem, if any.
  #[must_use]
  pub fn fixes(&self) -> &[Fix] {
    &self.fixes
  }

  /// Renders the diagnostic with a code frame, as `togi parse` prints it.
  #[must_use]
  pub fn render(&self, path: &str, source: &str) -> String {
    let error = self
      .inner
      .clone()
      .with_file_path(path)
      .with_file_source_code(source);
    print_diagnostic_to_string(&error)
  }
}
