use std::{fmt::Write as _, path::Path};

use crate::workspace::DiskFile;

/// One diagnostic collected for `--json` output.
pub struct CollectedDiagnostic {
  file: String,
  code: String,
  severity: &'static str,
  message: String,
  line: usize,
  column: usize,
  start: u32,
  end: u32,
  hint: Option<String>,
  fixes: Vec<togi_syntax::Fix>,
  related: Vec<togi_db::RelatedLocation>,
}

/// Where diagnostics go: human-readable stderr frames or a JSON array.
pub enum DiagSink {
  /// Render diagnostics as human-readable frames on stderr.
  Stderr,
  /// Collect diagnostics for a JSON array on stdout.
  Json(Vec<CollectedDiagnostic>),
}

impl DiagSink {
  /// Create a sink: JSON-collecting when `json`, stderr otherwise.
  #[must_use]
  pub const fn new(json: bool) -> Self {
    if json {
      Self::Json(Vec::new())
    } else {
      Self::Stderr
    }
  }

  /// Record one diagnostic for `file`/`source`.
  pub fn emit(&mut self, file: &str, source: &str, diagnostic: &togi_db::Diagnostic) {
    match self {
      Self::Stderr => eprint!("{}", diagnostic.render_terminal(file, source)),
      Self::Json(collected) => {
        let (start, end) = diagnostic.range().map_or((0, 0), |range| {
          (u32::from(range.start()), u32::from(range.end()))
        });
        let (line, column) = line_column(source, start);
        collected.push(CollectedDiagnostic {
          file: file.to_owned(),
          code: diagnostic.code().to_owned(),
          severity: if diagnostic.is_warning() {
            "warning"
          } else {
            "error"
          },
          message: diagnostic.message().to_owned(),
          line,
          column,
          start,
          end,
          hint: diagnostic
            .hint()
            .map(ToOwned::to_owned)
            .or_else(|| diagnostic.fixes().first().map(|fix| fix.message.clone())),
          fixes: diagnostic.fixes().to_vec(),
          related: diagnostic.related().to_vec(),
        });
      },
    }
  }

  /// Flush collected diagnostics as JSON when in JSON mode.
  pub fn finish(self) {
    if let Self::Json(collected) = self {
      println!("{}", render_diagnostics_json(&collected));
    }
  }
}

fn line_column(source: &str, start: u32) -> (usize, usize) {
  let upto = usize::try_from(start)
    .unwrap_or(usize::MAX)
    .min(source.len());
  let prefix = &source[.. upto];
  let line = prefix.matches('\n').count() + 1;
  let column = prefix
    .rsplit('\n')
    .next()
    .map_or(1, |last| last.chars().count() + 1);
  (line, column)
}

fn json_escape(text: &str) -> String {
  let mut out = String::with_capacity(text.len());
  for ch in text.chars() {
    match ch {
      '"' => out.push_str("\\\""),
      '\\' => out.push_str("\\\\"),
      '\n' => out.push_str("\\n"),
      '\r' => out.push_str("\\r"),
      '\t' => out.push_str("\\t"),
      ch if (ch as u32) < 0x20 => {
        let _ = write!(out, "\\u{:04x}", ch as u32);
      },
      ch => out.push(ch),
    }
  }
  out
}
/// Render `text` as a JSON string literal.
#[must_use]
pub fn json_string(text: &str) -> String {
  format!("\"{}\"", json_escape(text))
}

fn render_fixes_json(fixes: &[togi_syntax::Fix]) -> String {
  let mut out = String::from("[");
  for (index, fix) in fixes.iter().enumerate() {
    if index > 0 {
      out.push(',');
    }
    let mut edits = String::from("[");
    for (edit_index, edit) in fix.edits.iter().enumerate() {
      if edit_index > 0 {
        edits.push(',');
      }
      let _ = write!(
        edits,
        "{{\"start\":{},\"end\":{},\"replacement\":{}}}",
        u32::from(edit.range.start()),
        u32::from(edit.range.end()),
        json_string(&edit.replacement),
      );
    }
    edits.push(']');
    let _ = write!(
      out,
      "{{\"message\":{},\"safety\":{},\"edits\":{edits}}}",
      json_string(&fix.message),
      json_string(fix.safety.as_str()),
    );
  }
  out.push(']');
  out
}

fn render_related_json(related: &[togi_db::RelatedLocation]) -> String {
  let mut out = String::from("[");
  for (index, location) in related.iter().enumerate() {
    if index > 0 {
      out.push(',');
    }
    let range = location.range();
    let _ = write!(
      out,
      "{{\"message\":{},\"range\":{{\"start\":{},\"end\":{}}}}}",
      json_string(location.message()),
      u32::from(range.start()),
      u32::from(range.end()),
    );
  }
  out.push(']');
  out
}

fn render_diagnostics_json(diagnostics: &[CollectedDiagnostic]) -> String {
  let mut out = String::from("[");
  for (index, diagnostic) in diagnostics.iter().enumerate() {
    if index > 0 {
      out.push(',');
    }
    let hint = diagnostic
      .hint
      .as_ref()
      .map_or_else(|| "null".to_owned(), |hint| json_string(hint));
    let fixes = render_fixes_json(&diagnostic.fixes);
    let related = render_related_json(&diagnostic.related);
    let _ = write!(
      out,
      "{{\"file\":{},\"code\":{},\"severity\":{},\"message\":{},\"line\":{},\"column\":{},\"range\":{{\"start\":{},\"end\":{}}},\"hint\":{hint},\"fixes\":{fixes},\"related\":{related}}}",
      json_string(&diagnostic.file),
      json_string(&diagnostic.code),
      json_string(diagnostic.severity),
      json_string(&diagnostic.message),
      diagnostic.line,
      diagnostic.column,
      diagnostic.start,
      diagnostic.end,
    );
  }
  out.push(']');
  out
}

/// Report type diagnostics; returns true when any error-severity one exists.
pub fn report_diagnostics(
  db: &togi_db::Database,
  package: togi_db::Package,
  files: &[DiskFile],
  file_ids: &[togi_db::SourceFile],
  sink: &mut DiagSink,
) -> bool {
  let mut any = false;
  for (disk, file) in files.iter().zip(file_ids) {
    let diagnostics = togi_types::module_diagnostics(db, package, *file);
    if diagnostics
      .iter()
      .any(|diagnostic| !diagnostic.is_warning())
    {
      any = true;
    }
    for diagnostic in &diagnostics {
      sink.emit(&disk.rel, &disk.text, diagnostic);
    }
  }
  any
}

/// Report effect-codegen diagnostics; returns true when any exist.
pub fn report_effect_diagnostics(
  db: &togi_db::Database,
  package: togi_db::Package,
  files: &[DiskFile],
  file_ids: &[togi_db::SourceFile],
  sink: &mut DiagSink,
) -> bool {
  let mut any = false;
  for (disk, file) in files.iter().zip(file_ids) {
    let diagnostics = togi_codegen::effect_codegen_diagnostics(db, package, *file);
    any |= !diagnostics.is_empty();
    for diagnostic in &diagnostics {
      sink.emit(&disk.rel, &disk.text, diagnostic);
    }
  }
  any
}

/// Report extern (`.d.ts`) diagnostics; returns true when any exist.
pub fn report_extern_diagnostics(
  db: &togi_db::Database,
  package: togi_db::Package,
  files: &[DiskFile],
  file_ids: &[togi_db::SourceFile],
  project_root: &Path,
  sink: &mut DiagSink,
) -> bool {
  let mut any = false;
  for (disk, file) in files.iter().zip(file_ids) {
    let diagnostics = togi_dts::check_module_externs(db, package, *file, project_root);
    any |= !diagnostics.is_empty();
    for diagnostic in &diagnostics {
      sink.emit(&disk.rel, &disk.text, diagnostic);
    }
  }
  any
}

/// The full build gate: type, effect-codegen, and extern diagnostics.
pub fn report_build_gate(
  db: &togi_db::Database,
  package: togi_db::Package,
  files: &[DiskFile],
  file_ids: &[togi_db::SourceFile],
  root: &Path,
  sink: &mut DiagSink,
) -> bool {
  report_diagnostics(db, package, files, file_ids, sink)
    || report_effect_diagnostics(db, package, files, file_ids, sink)
    || report_extern_diagnostics(db, package, files, file_ids, root, sink)
}
