//! Diagnostics publishing for `sumu_lsp`.

use std::io::{self, Write};

use super::{
  framing::{notification, write_message},
  server::{Document, Server},
  util::{byte_range, uri_parent_path},
};
use crate::json::{Json, object};

impl Server {
  pub fn publish<W: Write>(&self, writer: &mut W, uri: &str) -> io::Result<()> {
    let diagnostics = self
      .docs
      .get(uri)
      .map_or_else(Vec::new, |doc| self.diagnostics(doc));
    write_message(
      writer,
      &notification(
        "textDocument/publishDiagnostics",
        object(vec![
          ("uri", Json::Str(uri.to_owned())),
          ("diagnostics", Json::Array(diagnostics)),
        ]),
      ),
    )
  }

  /// Compiler diagnostics (the whole-compiler gate of `togi_types`),
  /// shadow-TypeScript extern diagnostics when the core gate is
  /// clean (ADR-0019 slice B), plus `sumu_lint` findings, in source
  /// order, as LSP diagnostics.
  pub fn diagnostics(&self, doc: &Document) -> Vec<Json> {
    // (start, end, severity, code, message) so sorting/dedup is by value.
    let mut found: Vec<(u32, u32, i64, String, String)> = Vec::new();
    let mut core_has_error = false;
    for diagnostic in togi_types::module_diagnostics(&self.db, self.package, doc.file) {
      let (start, end) = diagnostic.range().map_or((0, 0), |range| {
        (u32::from(range.start()), u32::from(range.end()))
      });
      core_has_error |= !diagnostic.is_warning();
      let severity = if diagnostic.is_warning() { 2 } else { 1 };
      found.push((
        start,
        end,
        severity,
        diagnostic.code().to_owned(),
        diagnostic.message().to_owned(),
      ));
    }
    if !core_has_error {
      let root = uri_parent_path(&doc.uri, &doc.path);
      for diagnostic in togi_dts::check_module_externs(&self.db, self.package, doc.file, &root) {
        let (start, end) = diagnostic.range().map_or((0, 0), |range| {
          (u32::from(range.start()), u32::from(range.end()))
        });
        found.push((
          start,
          end,
          1,
          diagnostic.code().to_owned(),
          diagnostic.message().to_owned(),
        ));
      }
    }
    for diagnostic in sumu_lint::lint_file(
      &self.db,
      self.package,
      doc.file,
      &sumu_lint::LintConfig::default(),
    ) {
      let severity = match diagnostic.severity {
        sumu_lint::Severity::Warning => 2,
        sumu_lint::Severity::Error => 1,
      };
      found.push((
        u32::from(diagnostic.range.start()),
        u32::from(diagnostic.range.end()),
        severity,
        diagnostic.code.to_owned(),
        diagnostic.message,
      ));
    }
    found.sort();
    found.dedup();
    found
      .into_iter()
      .map(|(start, end, severity, code, message)| {
        object(vec![
          ("range", byte_range(&doc.text, start, end)),
          ("severity", Json::Int(severity)),
          ("code", Json::Str(code)),
          ("message", Json::Str(message)),
          ("source", Json::Str("togi/sumu".to_owned())),
        ])
      })
      .collect()
  }
}
