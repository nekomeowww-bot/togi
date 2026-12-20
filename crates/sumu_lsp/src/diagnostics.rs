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
    // (start, end, severity, code, message, related) so sorting/dedup
    // is by value. Every source maps through the shared
    // `togi_db::Diagnostic` (`related` becomes LSP
    // `relatedInformation`, an explicit hint rides in the message).
    type Found = (u32, u32, i64, String, String, Vec<(String, u32, u32)>);
    fn push(found: &mut Vec<Found>, diagnostic: &togi_db::Diagnostic) {
      let (start, end) = diagnostic.range().map_or((0, 0), |range| {
        (u32::from(range.start()), u32::from(range.end()))
      });
      let message = diagnostic.hint().map_or_else(
        || diagnostic.message().to_owned(),
        |hint| format!("{}\n\n{hint}", diagnostic.message()),
      );
      let related = diagnostic
        .related()
        .iter()
        .map(|location| {
          (
            location.message().to_owned(),
            u32::from(location.range().start()),
            u32::from(location.range().end()),
          )
        })
        .collect();
      found.push((
        start,
        end,
        if diagnostic.is_warning() { 2 } else { 1 },
        diagnostic.code().to_owned(),
        message,
        related,
      ));
    }
    let mut found: Vec<Found> = Vec::new();
    let mut core_has_error = false;
    for diagnostic in togi_types::module_diagnostics(&self.db, self.package, doc.file) {
      core_has_error |= !diagnostic.is_warning();
      push(&mut found, &diagnostic);
    }
    if !core_has_error {
      let root = uri_parent_path(&doc.uri, &doc.path);
      for diagnostic in togi_dts::check_module_externs(&self.db, self.package, doc.file, &root) {
        push(&mut found, &diagnostic);
      }
    }
    for diagnostic in sumu_lint::lint_file(
      &self.db,
      self.package,
      doc.file,
      &sumu_lint::LintConfig::default(),
    ) {
      push(&mut found, &diagnostic.into_diagnostic());
    }
    found.sort();
    found.dedup();
    found
      .into_iter()
      .map(|(start, end, severity, code, message, related)| {
        let mut fields = vec![
          ("range", byte_range(&doc.text, start, end)),
          ("severity", Json::Int(severity)),
          ("code", Json::Str(code)),
          ("message", Json::Str(message)),
          ("source", Json::Str("togi/sumu".to_owned())),
        ];
        if !related.is_empty() {
          let related = related
            .into_iter()
            .map(|(related_message, related_start, related_end)| {
              object(vec![
                (
                  "location",
                  object(vec![
                    ("uri", Json::Str(doc.uri.clone())),
                    ("range", byte_range(&doc.text, related_start, related_end)),
                  ]),
                ),
                ("message", Json::Str(related_message)),
              ])
            })
            .collect();
          fields.push(("relatedInformation", Json::Array(related)));
        }
        object(fields)
      })
      .collect()
  }
}
