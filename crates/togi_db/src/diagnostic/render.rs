use std::{fmt, io};

use togi_syntax::TextRange;

use super::core::{Diagnostic, Kind};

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
      Kind::Semantic => {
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
