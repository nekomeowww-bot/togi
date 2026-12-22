//! Rename for `sumu_lsp`.

use togi_syntax::TextRange;

use super::{
  server::{Document, Server},
  util::{collect_identifier_tokens, is_valid_new_name, lsp_range, word_at_offset},
};
use crate::json::{Json, object};

impl Server {
  /// `textDocument/rename`: a `WorkspaceEdit` replacing every
  /// matching identifier token (comments and strings untouched).
  ///
  /// # Errors
  ///
  /// Returns an error message when `newName` is missing or is not a
  /// valid non-keyword togi identifier.
  pub fn rename(&self, params: &Json) -> Result<Json, String> {
    let new_name = params
      .get("newName")
      .and_then(Json::as_str)
      .ok_or_else(|| "missing `newName`".to_owned())?;
    if !is_valid_new_name(new_name) {
      return Err(format!(
        "invalid new name `{new_name}`: not a valid non-keyword identifier"
      ));
    }
    let Some((doc, offset)) = self.cursor_doc(params) else {
      return Ok(Json::Null);
    };
    let tokens = self.identifier_tokens(doc);
    let Some(word) = word_at_offset(&tokens, offset) else {
      return Ok(Json::Null);
    };
    let edits: Vec<Json> = tokens
      .iter()
      .filter(|(text, _)| text == word)
      .map(|(_, range)| {
        object(vec![
          ("range", lsp_range(&doc.text, *range)),
          ("newText", Json::String(new_name.to_owned())),
        ])
      })
      .collect();
    Ok(object(vec![(
      "changes",
      object(vec![(&doc.uri, Json::Array(edits))]),
    )]))
  }

  /// All `IDENT`/`JSX_IDENT` tokens of the document's CST, in source
  /// order, with their trimmed text and range.
  pub fn identifier_tokens(&self, doc: &Document) -> Vec<(String, TextRange)> {
    let parsed = togi_db::parse(&self.db, doc.file);
    let mut tokens = Vec::new();
    collect_identifier_tokens(&parsed.syntax(), &mut tokens);
    tokens
  }
}
