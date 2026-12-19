//! JSX-shaped tokens: child text runs and attribute strings.

use biome_parser::diagnostic::ParseDiagnostic;

use super::{Lexer, Token, tokens::text_range};
#[allow(
  clippy::enum_glob_use,
  reason = "syntax kinds read like grammar terminals"
)]
use crate::TogiSyntaxKind::*;

impl Lexer<'_> {
  /// A run of JSX child text up to the next `<` or `{` (or the end of the
  /// file). Everything else, newlines and quotes included, is text.
  pub(super) fn jsx_text(&mut self) -> Token {
    let start = self.position;
    let rest = &self.source[start ..];
    let end = rest
      .char_indices()
      .find(|(_, character)| *character == '<' || *character == '{')
      .map_or(self.source.len(), |(index, _)| start + index);
    self.position = end;
    Token {
      kind: JSX_TEXT_LITERAL,
      range: text_range(start, end),
    }
  }

  /// A `"…"` JSX attribute string: raw text up to the next `"`, newlines
  /// included and no escapes (JSX strings have none). An unterminated string
  /// runs to the end of the file and is reported at its opening quote.
  pub(super) fn jsx_string(&mut self) -> Token {
    let start = self.position;
    let rest = &self.source[start + 1 ..];
    if let Some(index) = rest.find('"') {
      self.position = start + 1 + index + 1;
    } else {
      self.position = self.source.len();
      self.diagnostics.push(
        ParseDiagnostic::new("unterminated JSX string", text_range(start, start + 1))
          .with_hint("add the closing `\"`"),
      );
    }
    Token {
      kind: JSX_STRING_LITERAL,
      range: text_range(start, self.position),
    }
  }
}
