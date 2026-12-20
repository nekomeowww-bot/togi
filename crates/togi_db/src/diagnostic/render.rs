use std::fmt;

use super::core::Diagnostic;

// The shared diagnostic as a miette diagnostic: the stable code, severity
// from the warning flag, the primary span unlabeled (the message is the
// title), related locations as labelled spans in the same snippet, and
// the hint plus fixes as help text. `togi_syntax::SyntaxDiagnostic` maps
// its fields the same way, so `togi parse` and later stages render
// identically through `togi_syntax::render_report`.
impl miette::Diagnostic for Diagnostic {
  fn code(&self) -> Option<Box<dyn fmt::Display + '_>> {
    Some(Box::new(self.code.as_str()))
  }

  fn severity(&self) -> Option<miette::Severity> {
    Some(if self.warning {
      miette::Severity::Warning
    } else {
      miette::Severity::Error
    })
  }

  fn url(&self) -> Option<Box<dyn fmt::Display + '_>> {
    Some(Box::new(togi_syntax::error_code_url(&self.code)))
  }

  fn help(&self) -> Option<Box<dyn fmt::Display + '_>> {
    togi_syntax::help_text(self.hint.as_deref(), &self.fixes)
  }

  fn labels(&self) -> Option<Box<dyn Iterator<Item = miette::LabeledSpan> + '_>> {
    let mut labels = Vec::new();
    if let Some(range) = self.range {
      labels.push(miette::LabeledSpan::new_primary_with_span(
        None,
        togi_syntax::source_span(range),
      ));
    }
    for related in &self.related {
      labels.push(miette::LabeledSpan::new_with_span(
        Some(related.message().to_owned()),
        togi_syntax::source_span(related.range()),
      ));
    }
    Some(Box::new(labels.into_iter()))
  }
}
