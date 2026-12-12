//! The `biome_parser` parser for togi: parser state plus the token source.

use biome_parser::{
  ParserContext,
  diagnostic::{ParseDiagnostic, merge_diagnostics},
  event::Event,
  prelude::*,
  token_source::Trivia,
};

use crate::{FileKind, TogiSyntaxKind, token_source::TogiTokenSource};

pub struct TogiParser<'source> {
  context: ParserContext<TogiSyntaxKind>,
  source: TogiTokenSource<'source>,
  file_kind: FileKind,
}

impl<'source> TogiParser<'source> {
  pub fn new(source: &'source str, file_kind: FileKind) -> Self {
    Self {
      context: ParserContext::default(),
      source: TogiTokenSource::new(source),
      file_kind,
    }
  }

  /// Whether JSX is allowed (`.tgx` only).
  #[expect(dead_code, reason = "JSX parsing arrives with ticket 09")]
  pub const fn file_kind(&self) -> FileKind {
    self.file_kind
  }

  /// The kind of the `n`th non-trivia token from the current one.
  #[expect(dead_code, reason = "first used by expression parsing")]
  pub fn nth(&self, n: usize) -> TogiSyntaxKind {
    self.source.nth(n)
  }

  pub fn finish(
    self,
  ) -> (
    Vec<Event<TogiSyntaxKind>>,
    Vec<ParseDiagnostic>,
    Vec<Trivia>,
  ) {
    let (trivia, lexer_diagnostics) = self.source.finish();
    let (events, parse_diagnostics) = self.context.finish();
    (
      events,
      merge_diagnostics(lexer_diagnostics, parse_diagnostics),
      trivia,
    )
  }
}

impl<'source> Parser for TogiParser<'source> {
  type Kind = TogiSyntaxKind;
  type Source = TogiTokenSource<'source>;

  fn context(&self) -> &ParserContext<Self::Kind> {
    &self.context
  }

  fn context_mut(&mut self) -> &mut ParserContext<Self::Kind> {
    &mut self.context
  }

  fn source(&self) -> &Self::Source {
    &self.source
  }

  fn source_mut(&mut self) -> &mut Self::Source {
    &mut self.source
  }
}
