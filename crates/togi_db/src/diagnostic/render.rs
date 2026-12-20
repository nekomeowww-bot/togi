use std::{fmt, io};

use togi_syntax::TextRange;

use super::core::Diagnostic;

// The Biome category stays unset (a `togi/…` code is not a registered
// category), so the code rides in the message. Advices are the related
// log lines, the hint, then the fixes as `fix: …` logs — the same order
// `SyntaxDiagnostic` replays its captured advice events plus fixes in,
// so `togi parse` and later stages render identically.
impl biome_diagnostics::Diagnostic for Diagnostic {
  fn category(&self) -> Option<&'static biome_diagnostics::Category> {
    None
  }

  fn severity(&self) -> biome_diagnostics::Severity {
    if self.warning {
      biome_diagnostics::Severity::Warning
    } else {
      biome_diagnostics::Severity::Error
    }
  }

  fn message(&self, fmt: &mut biome_diagnostics::console::fmt::Formatter<'_>) -> io::Result<()> {
    fmt.write_str(&self.to_string())
  }

  fn description(&self, fmt: &mut std::fmt::Formatter<'_>) -> fmt::Result {
    write!(fmt, "{self}")
  }

  fn location(&self) -> biome_diagnostics::Location<'_> {
    biome_diagnostics::Location::builder()
      .span(&self.range)
      .build()
  }

  fn advices(&self, visitor: &mut dyn biome_diagnostics::Visit) -> io::Result<()> {
    for related in &self.related {
      visitor.record_log(biome_diagnostics::LogCategory::Info, &related.message)?;
    }
    if let Some(hint) = &self.hint {
      visitor.record_log(biome_diagnostics::LogCategory::Info, hint)?;
    }
    for fix in &self.fixes {
      visitor.record_log(
        biome_diagnostics::LogCategory::Info,
        &format!("fix: {}", fix.message),
      )?;
    }
    Ok(())
  }
}

/// Owns path/source so related locations render as labelled frames;
/// owned strings keep it `'static`, as `DiagnosticExt` requires.
#[derive(Debug)]
pub(super) struct RelatedDiagnostic {
  pub(super) inner: Diagnostic,
  pub(super) path: String,
  pub(super) source: String,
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
    if let Some(hint) = &self.inner.hint {
      visitor.record_log(biome_diagnostics::LogCategory::Info, hint)?;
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
