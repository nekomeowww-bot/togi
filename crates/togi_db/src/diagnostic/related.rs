use togi_syntax::TextRange;

/// A second location a diagnostic points at, e.g. "first defined here" for a
/// duplicate item. Rendered (by [`Diagnostic::render`]) as a log line plus a
/// code frame under the main frame.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RelatedLocation {
  pub(super) message: String,
  pub(super) range: TextRange,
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
