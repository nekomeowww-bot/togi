//! Feeds the parser one non-trivia token at a time and collects the trivia in
//! between, which `biome_parser` later attaches to tokens.

use biome_parser::{diagnostic::ParseDiagnostic, prelude::TokenSource, token_source::Trivia};
use biome_rowan::{TextRange, TriviaPieceKind};

use crate::{
  TogiSyntaxKind::{self, EOF},
  lexer::{Token, tokenize},
};

pub struct TogiTokenSource<'source> {
  source: &'source str,
  tokens: Vec<Token>,
  /// Index of the current non-trivia token in `tokens`.
  position: usize,
  trivia: Vec<Trivia>,
  preceding_line_break: bool,
  diagnostics: Vec<ParseDiagnostic>,
}

impl<'source> TogiTokenSource<'source> {
  pub fn new(source: &'source str) -> Self {
    let (tokens, diagnostics) = tokenize(source);
    let mut token_source = Self {
      source,
      tokens,
      position: 0,
      trivia: Vec::new(),
      preceding_line_break: false,
      diagnostics,
    };
    token_source.skip_trivia(true);
    token_source
  }

  /// Moves `position` past trivia, recording it. Trivia on the same line as the
  /// previous token is trailing; after a line break it leads the next token.
  fn skip_trivia(&mut self, first_token: bool) {
    let mut trailing = !first_token;
    self.preceding_line_break = false;
    while let Some(token) = self.tokens.get(self.position)
      && let Ok(kind) = TriviaPieceKind::try_from(token.kind)
    {
      if kind.is_newline() {
        trailing = false;
        self.preceding_line_break = true;
      }
      self.trivia.push(Trivia::new(kind, token.range, trailing));
      self.position += 1;
    }
  }

  fn current_token(&self) -> Token {
    self.tokens[self.position.min(self.tokens.len() - 1)]
  }

  /// The kind of the `n`th non-trivia token after the current one (`0` is the
  /// current token).
  pub fn nth(&self, n: usize) -> TogiSyntaxKind {
    self
      .tokens
      .iter()
      .skip(self.position)
      .filter(|token| TriviaPieceKind::try_from(token.kind).is_err())
      .nth(n)
      .map_or(EOF, |token| token.kind)
  }
}

impl TokenSource for TogiTokenSource<'_> {
  type Kind = TogiSyntaxKind;

  fn current(&self) -> Self::Kind {
    self.current_token().kind
  }

  fn current_range(&self) -> TextRange {
    self.current_token().range
  }

  fn text(&self) -> &str {
    self.source
  }

  fn has_preceding_line_break(&self) -> bool {
    self.preceding_line_break
  }

  fn bump(&mut self) {
    if self.current() != EOF {
      self.position += 1;
      self.skip_trivia(false);
    }
  }

  fn skip_as_trivia(&mut self) {
    if self.current() != EOF {
      self.trivia.push(Trivia::new(
        TriviaPieceKind::Skipped,
        self.current_range(),
        false,
      ));
      self.position += 1;
      self.skip_trivia(false);
    }
  }

  fn finish(self) -> (Vec<Trivia>, Vec<ParseDiagnostic>) {
    (self.trivia, self.diagnostics)
  }
}
