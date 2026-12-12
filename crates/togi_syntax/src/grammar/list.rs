//! Comma-separated lists inside brackets, where a trailing comma is allowed.

use biome_parser::{
  CompletedMarker,
  Marker,
  Parser,
  diagnostic::expected_node,
  parse_lists::ParseSeparatedList,
  parse_recovery::{ParseRecoveryTokenSet, RecoveryResult},
  parsed_syntax::ParsedSyntax,
  token_set,
};

#[allow(
  clippy::enum_glob_use,
  reason = "syntax kinds read like grammar terminals"
)]
use crate::{
  TogiSyntaxKind::{self, *},
  parser::TogiParser,
};

pub struct Delimited<F> {
  pub list_kind: TogiSyntaxKind,
  /// The closing bracket.
  pub close: TogiSyntaxKind,
  /// What an element is called in diagnostics.
  pub element_name: &'static str,
  /// The bogus node that wraps tokens skipped while recovering.
  pub bogus_kind: TogiSyntaxKind,
  pub parse_element: F,
}

impl<F> ParseSeparatedList for Delimited<F>
where
  F: FnMut(&mut TogiParser) -> ParsedSyntax,
{
  type Kind = TogiSyntaxKind;
  type Parser<'source> = TogiParser<'source>;

  // Overridden by `finish_list`.
  const LIST_KIND: Self::Kind = TOGI_BOGUS;

  fn parse_element(&mut self, p: &mut Self::Parser<'_>) -> ParsedSyntax {
    (self.parse_element)(p)
  }

  fn finish_list(&mut self, p: &mut Self::Parser<'_>, m: Marker) -> CompletedMarker {
    m.complete(p, self.list_kind)
  }

  fn is_at_list_end(&self, p: &mut Self::Parser<'_>) -> bool {
    p.at(self.close)
  }

  fn recover(&mut self, p: &mut Self::Parser<'_>, parsed: ParsedSyntax) -> RecoveryResult {
    let element_name = self.element_name;
    parsed.or_recover_with_token_set(
      p,
      &ParseRecoveryTokenSet::new(self.bogus_kind, token_set![T![,], T!['}'], T![')'], T![
        ']'
      ]]),
      |p, range| expected_node(element_name, range, p),
    )
  }

  fn separating_element_kind(&mut self) -> Self::Kind {
    T![,]
  }

  fn allow_trailing_separating_element(&self) -> bool {
    true
  }
}
