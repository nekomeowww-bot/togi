use std::path::Path;

use serde::Serialize;

use crate::workspace::DiskFile;

/// A byte range in `--json` output (`range` object).
#[derive(Serialize)]
pub struct JsonRange {
  /// Start byte offset.
  pub start: u32,
  /// End byte offset.
  pub end: u32,
}

/// One related location in `--json` output.
#[derive(Serialize)]
pub struct JsonRelated {
  /// The related location's label.
  pub message: String,
  /// Where it points.
  pub range: JsonRange,
}

#[derive(Serialize)]
struct JsonEdit {
  start: u32,
  end: u32,
  replacement: String,
}

#[derive(Serialize)]
struct JsonFix {
  message: String,
  safety: &'static str,
  edits: Vec<JsonEdit>,
}

/// One diagnostic collected for `--json` output, in wire field order.
#[derive(Serialize)]
pub struct CollectedDiagnostic {
  file: String,
  code: String,
  severity: &'static str,
  message: String,
  line: usize,
  column: usize,
  range: JsonRange,
  hint: Option<String>,
  fixes: Vec<JsonFix>,
  related: Vec<JsonRelated>,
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
          range: JsonRange { start, end },
          hint: diagnostic
            .hint()
            .map(ToOwned::to_owned)
            .or_else(|| diagnostic.fixes().first().map(|fix| fix.message.clone())),
          fixes: diagnostic
            .fixes()
            .iter()
            .map(|fix| JsonFix {
              message: fix.message.clone(),
              safety: fix.safety.as_str(),
              edits: fix
                .edits
                .iter()
                .map(|edit| JsonEdit {
                  start: u32::from(edit.range.start()),
                  end: u32::from(edit.range.end()),
                  replacement: edit.replacement.clone(),
                })
                .collect(),
            })
            .collect(),
          related: diagnostic
            .related()
            .iter()
            .map(|location| JsonRelated {
              message: location.message().to_owned(),
              range: JsonRange {
                start: u32::from(location.range().start()),
                end: u32::from(location.range().end()),
              },
            })
            .collect(),
        });
      },
    }
  }

  /// Flush collected diagnostics as JSON when in JSON mode.
  pub fn finish(self) {
    if let Self::Json(collected) = self {
      println!(
        "{}",
        serde_json::to_string(&collected).unwrap_or_else(|_| "[]".to_owned())
      );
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

/// Render `text` as a JSON string literal.
#[must_use]
pub fn json_string(text: &str) -> String {
  serde_json::to_string(text).unwrap_or_else(|_| "\"\"".to_owned())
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

/// Diagnostic code for a std feature used under `togi.noStd`
/// (ADR-0014).
const NO_STD_CODE: &str = "togi/no-std";

/// Whether `source` names the std runtime package (`@togi-lang/std`
/// or a subpath of it).
fn is_std_specifier(source: &str) -> bool {
  source == "@togi-lang/std" || source.starts_with("@togi-lang/std/")
}

/// Report `togi/no-std` for std imports under `togi.noStd`.
///
/// When the package at `root` sets `"togi": { "noStd": true }`
/// (ADR-0014), every import or re-export of the std runtime
/// package is a compile error naming the feature. Returns true
/// when any diagnostic was emitted.
pub fn report_no_std_diagnostics(
  db: &togi_db::Database,
  files: &[DiskFile],
  file_ids: &[togi_db::SourceFile],
  root: &Path,
  sink: &mut DiagSink,
) -> bool {
  if !crate::workspace::no_std_for_path(root) {
    return false;
  }
  let mut any = false;
  for (disk, file) in files.iter().zip(file_ids) {
    let tree = togi_hir::module_item_tree(db, *file);
    let mut cursor = 0_usize;
    for item in &tree.items {
      let Some(source) = crate::workspace::item_specifier(item) else {
        continue;
      };
      if !is_std_specifier(source) {
        continue;
      }
      let (start, end) = disk.text[cursor ..]
        .find(source)
        .map_or((0_usize, 0_usize), |at| {
          cursor += at + source.len();
          (cursor - source.len(), cursor)
        });
      let range = togi_syntax::TextRange::new(
        u32::try_from(start).unwrap_or(u32::MAX).into(),
        u32::try_from(end).unwrap_or(u32::MAX).into(),
      );
      sink.emit(
        &disk.rel,
        &disk.text,
        &togi_db::Diagnostic::new(
          NO_STD_CODE,
          format!(
            "`{source}` is a std feature, but this package sets `togi.noStd: true` \
             in package.json, so std features are not available under noStd"
          ),
          range,
        )
        .with_hint(
          "remove the `@togi-lang/std` import, or remove `togi.noStd` from package.json \
           to use std features",
        ),
      );
      any = true;
    }
  }
  any
}

/// The full build gate: type, effect-codegen, noStd, and extern diagnostics.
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
    || report_no_std_diagnostics(db, files, file_ids, root, sink)
    || report_extern_diagnostics(db, package, files, file_ids, root, sink)
}
