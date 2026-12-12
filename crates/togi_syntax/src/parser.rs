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
  /// Whether a line break ends the current statement (ADR-0008): yes in blocks
  /// and at the top level, no inside `()`, `[]` and record braces.
  newlines_significant: Vec<bool>,
}

impl<'source> TogiParser<'source> {
  pub fn new(source: &'source str, file_kind: FileKind) -> Self {
    Self {
      context: ParserContext::default(),
      source: TogiTokenSource::new(source),
      file_kind,
      newlines_significant: vec![true],
    }
  }

  /// Whether a line break currently ends a statement.
  pub fn newlines_significant(&self) -> bool {
    self.newlines_significant.last().copied().unwrap_or(true)
  }

  /// Runs `parse` with line breaks significant or not, restoring the previous
  /// setting afterwards.
  pub fn with_newlines<T>(&mut self, significant: bool, parse: impl FnOnce(&mut Self) -> T) -> T {
    self.newlines_significant.push(significant);
    let result = parse(self);
    self.newlines_significant.pop();
    result
  }

  /// Whether JSX is allowed (`.tgx` only).
  #[expect(dead_code, reason = "JSX parsing arrives with ticket 09")]
  pub const fn file_kind(&self) -> FileKind {
    self.file_kind
  }

  /// The kind of the `n`th non-trivia token from the current one.
  pub fn lookahead(&self, n: usize) -> TogiSyntaxKind {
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
