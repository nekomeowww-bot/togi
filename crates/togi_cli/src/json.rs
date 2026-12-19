use std::{fmt::Write as _, path::Path};

use crate::workspace::DiskFile;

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
}

pub enum DiagSink {
  Stderr,
  Json(Vec<CollectedDiagnostic>),
}

impl DiagSink {
  pub const fn new(json: bool) -> Self {
    if json {
      Self::Json(Vec::new())
    } else {
      Self::Stderr
    }
  }

  pub fn emit(&mut self, file: &str, source: &str, diagnostic: &togi_db::Diagnostic) {
    match self {
      Self::Stderr => eprint!("{}", diagnostic.render(file, source)),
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
          hint: diagnostic.fixes().first().map(|fix| fix.message.clone()),
        });
      },
    }
  }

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
pub fn json_string(text: &str) -> String {
  format!("\"{}\"", json_escape(text))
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
    let _ = write!(
      out,
      "{{\"file\":{},\"code\":{},\"severity\":{},\"message\":{},\"line\":{},\"column\":{},\"range\":{{\"start\":{},\"end\":{}}},\"hint\":{hint}}}",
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

fn render_diagnostics_json_items(diagnostics: &[togi_verify::VerificationDiagnostic]) -> String {
  let mut out = String::from("[");
  for (index, diagnostic) in diagnostics.iter().enumerate() {
    if index > 0 {
      out.push(',');
    }
    let _ = write!(
      out,
      "{{\"file\":{},\"code\":{},\"severity\":{},\"message\":{},\"range\":{{\"start\":{},\"end\":{}}}}}",
      json_string(&diagnostic.file),
      json_string(&diagnostic.code),
      json_string(&diagnostic.severity),
      json_string(&diagnostic.message),
      diagnostic.start,
      diagnostic.end,
    );
  }
  out.push(']');
  out
}

pub fn render_receipt_json(receipt: &togi_verify::VerificationReceipt) -> String {
  let mut obligations = String::from("[");
  for (index, obligation) in receipt.obligations.iter().enumerate() {
    if index > 0 {
      obligations.push(',');
    }
    let name = obligation
      .name
      .as_ref()
      .map_or_else(|| "null".to_owned(), |name| json_string(name));
    let counterexample = obligation
      .counterexample
      .as_ref()
      .map_or_else(|| "null".to_owned(), |model| json_string(model));
    let solver_status = obligation
      .solver_status
      .as_ref()
      .map_or_else(|| "null".to_owned(), |status| json_string(status));
    let unsupported = obligation
      .unsupported_reason
      .as_ref()
      .map_or_else(|| "null".to_owned(), |reason| json_string(reason));
    let _ = write!(
      obligations,
      "{{\"file\":{},\"function\":{},\"kind\":{},\"name\":{name},\"status\":{},\"counterexample\":{counterexample},\"solver_status\":{solver_status},\"unsupported_reason\":{unsupported}}}",
      json_string(&obligation.file),
      json_string(&obligation.function),
      json_string(&obligation.kind),
      json_string(&obligation.status),
    );
  }
  obligations.push(']');
  let mut axioms = String::from("[");
  for (index, axiom) in receipt.axioms.iter().enumerate() {
    if index > 0 {
      axioms.push(',');
    }
    let _ = write!(
      axioms,
      "{{\"file\":{},\"function\":{},\"callee\":{},\"reason\":{}}}",
      json_string(&axiom.file),
      json_string(&axiom.function),
      json_string(&axiom.callee),
      json_string(&axiom.reason),
    );
  }
  axioms.push(']');
  let mut open_goals = String::from("[");
  for (index, goal) in receipt.open_goals.iter().enumerate() {
    if index > 0 {
      open_goals.push(',');
    }
    let hypotheses: Vec<String> = goal
      .hypotheses
      .iter()
      .map(|hypothesis| json_string(hypothesis))
      .collect();
    let _ = write!(
      open_goals,
      "{{\"file\":{},\"function\":{},\"goal_name\":{},\"hypotheses\":[{}],\"target\":{},\"lean_skeleton\":{}}}",
      json_string(&goal.file),
      json_string(&goal.function),
      json_string(&goal.goal_name),
      hypotheses.join(","),
      json_string(&goal.target),
      json_string(&goal.lean_skeleton),
    );
  }
  open_goals.push(']');
  let diagnostics = render_diagnostics_json_items(&receipt.diagnostics);
  let spec_slop = render_diagnostics_json_items(&receipt.spec_slop);
  format!(
    "{{\"obligations\":{obligations},\"proven\":{},\"counterexamples\":{},\"runtime_guarded\":{},\"errors\":{},\"summary\":{{\"obligations\":{},\"proven\":{},\"counterexamples\":{},\"runtime_guarded\":{},\"errors\":{},\"diagnostics\":{}}},\"diagnostics\":{diagnostics},\"axioms\":{axioms},\"open_goals\":{open_goals},\"spec_slop\":{spec_slop}}}",
    receipt.proven,
    receipt.counterexamples,
    receipt.runtime_guarded,
    receipt.errors,
    receipt.obligation_count(),
    receipt.proven,
    receipt.counterexamples,
    receipt.runtime_guarded,
    receipt.errors,
    receipt.diagnostic_count(),
  )
}
