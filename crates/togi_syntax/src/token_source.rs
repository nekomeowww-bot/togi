//! Feeds the parser one non-trivia token at a time and collects the trivia in
//! between, which `biome_parser` later attaches to tokens.
//!
//! Tokens are lexed lazily, one at a time, because JSX needs context-shaped
//! tokens (child text, `"…"` attribute strings) that only the parser can ask
//! for: `bump_with_context` lexes the following token in the given
//! [`LexContext`]. Lookahead lexes ahead in regular mode and rewinds the lexer
//! afterwards (see [`LexerCheckpoint`]), so a lookahead never leaks tokens
//! lexed in the wrong mode into a JSX context, and its diagnostics are
//! dropped. The parser also re-lexes the current token as a dashed JSX name
//! (`data-id`) or as JSX child text when recovery needs it.

use biome_parser::{
  diagnostic::ParseDiagnostic,
  prelude::TokenSource,
  token_source::{BumpWithContext, Trivia},
};
use biome_rowan::{TextRange, TriviaPieceKind};

#[allow(
  clippy::enum_glob_use,
  reason = "syntax kinds read like grammar terminals"
)]
use crate::TogiSyntaxKind::{self, EOF, ERROR_TOKEN, IDENT, JSX_IDENT, NEWLINE};
use crate::lexer::{LexContext, Lexer, LexerCheckpoint, Token, dashed_name_end};

pub struct TogiTokenSource<'source> {
  source: &'source str,
  lexer: Lexer<'source>,
  /// The current non-trivia token.
  current: Token,
  /// Lexer state from before `current` was lexed, for re-lexing it.
  current_checkpoint: LexerCheckpoint,
  trivia: Vec<Trivia>,
  preceding_line_break: bool,
  /// End offset of the last token the parser bumped normally, if any:
  /// a token skipped as trivia on the same line right after it becomes
  /// its trailing trivia (see `skip_as_trivia_with_context`).
  last_bumped_end: Option<usize>,
}

impl<'source> TogiTokenSource<'source> {
  pub fn new(source: &'source str) -> Self {
    let lexer = Lexer::new(source);
    let current_checkpoint = lexer.checkpoint();
    let mut token_source = Self {
      source,
      lexer,
      current: Token {
        kind: EOF,
        range: TextRange::empty(biome_rowan::TextSize::from(0)),
      },
      current_checkpoint,
      trivia: Vec::new(),
      preceding_line_break: false,
      last_bumped_end: None,
    };
    token_source.next_non_trivia(LexContext::Regular, true);
    token_source
  }

  /// Lexes tokens in `context` until a non-trivia one is found, recording
  /// trivia on the way. Trivia on the same line as the previous token is
  /// trailing; after a line break it leads the next token.
  fn next_non_trivia(&mut self, context: LexContext, first_token: bool) {
    let mut trailing = !first_token;
    self.preceding_line_break = false;
    loop {
      let checkpoint = self.lexer.checkpoint();
      let token = self.lexer.next_token(context);
      let Ok(kind) = TriviaPieceKind::try_from(token.kind) else {
        self.current_checkpoint = checkpoint;
        self.current = token;
        return;
      };
      if kind.is_newline() {
        trailing = false;
        self.preceding_line_break = true;
      }
      self.trivia.push(Trivia::new(kind, token.range, trailing));
    }
  }

  /// The kind of the `n`th non-trivia token after the current one (`0` is the
  /// current token). Lexes ahead in regular mode and rewinds, so the cache of
  /// a following regular bump is never stale and a discarded scan leaves no
  /// diagnostics behind.
  pub fn nth(&mut self, n: usize) -> TogiSyntaxKind {
    if n == 0 {
      return self.current.kind;
    }
    let checkpoint = self.lexer.checkpoint();
    let mut remaining = n;
    let kind = loop {
      let token = self.lexer.next_token(LexContext::Regular);
      if TriviaPieceKind::try_from(token.kind).is_err() {
        remaining -= 1;
        if remaining == 0 {
          break token.kind;
        }
      }
      if token.kind == EOF {
        break EOF;
      }
    };
    self.lexer.rewind(checkpoint);
    kind
  }

  /// Like [`Self::nth`], with whether a line break precedes the token: the
  /// `n`th non-trivia token after the current one (`0` is the current one,
  /// whose flag is the token source's own). Lets a lookahead scan stop at
  /// the end of the line it started on.
  pub fn nth_with_line_break(&mut self, n: usize) -> (TogiSyntaxKind, bool) {
    if n == 0 {
      return (self.current.kind, self.preceding_line_break);
    }
    let checkpoint = self.lexer.checkpoint();
    let mut remaining = n;
    let mut line_break = false;
    let result = loop {
      let token = self.lexer.next_token(LexContext::Regular);
      if token.kind == NEWLINE {
        line_break = true;
      }
      if TriviaPieceKind::try_from(token.kind).is_err() {
        remaining -= 1;
        if remaining == 0 {
          break (token.kind, line_break);
        }
        line_break = false;
      }
      if token.kind == EOF {
        break (EOF, line_break);
      }
    };
    self.lexer.rewind(checkpoint);
    result
  }

  fn usize_range(range: TextRange) -> (usize, usize) {
    (usize::from(range.start()), usize::from(range.end()))
  }

  /// Re-lexes the current token as a JSX name: an identifier or keyword,
  /// extended over dashed segments (`my-element`, `data-id`). A no-op for
  /// anything else. Returns the (possibly new) current kind.
  pub fn re_lex_jsx_ident(&mut self) -> TogiSyntaxKind {
    let (start, end) = Self::usize_range(self.current.range);
    let text = &self.source[start .. end];
    if self.current.kind != IDENT && TogiSyntaxKind::from_keyword(text).is_none() {
      return self.current.kind;
    }
    let new_end = dashed_name_end(self.source, end);
    if new_end == end {
      self.current.kind = JSX_IDENT;
      return JSX_IDENT;
    }
    self.lexer.rewind(self.current_checkpoint.clone());
    self.current = Token {
      kind: JSX_IDENT,
      range: TextRange::new(
        biome_rowan::TextSize::try_from(start).expect("sources are smaller than 4 GiB"),
        biome_rowan::TextSize::try_from(new_end).expect("sources are smaller than 4 GiB"),
      ),
    };
    self.lexer.set_position(new_end);
    JSX_IDENT
  }

  /// Re-lexes the current `/` token as one regular-expression token: the
  /// whole `/…/flags` run (honouring `\` escapes and `[…]` classes) becomes
  /// a single `ERROR_TOKEN`, so no lexer diagnostic is produced for its
  /// contents. Returns the token's range, or `None` when the current token
  /// is not a `/` with a closing `/` on the same line. The parser reports
  /// the habit diagnostic for the token (ADR-0008).
  pub fn re_lex_regex(&mut self) -> Option<TextRange> {
    if self.current.kind != crate::TogiSyntaxKind::SLASH {
      return None;
    }
    let (start, _) = Self::usize_range(self.current.range);
    let text = &self.source[start ..];
    let mut escaped = false;
    let mut in_class = false;
    let mut closing = None;
    for (index, character) in text.char_indices().skip(1) {
      if escaped {
        escaped = false;
      } else if character == '\\' {
        escaped = true;
      } else if character == '[' {
        in_class = true;
      } else if character == ']' {
        in_class = false;
      } else if character == '/' && !in_class {
        closing = Some(index);
        break;
      } else if character == '\n' {
        break;
      }
    }
    let closing = closing?;
    let mut end = start + closing + 1;
    for character in text[closing + 1 ..].chars() {
      if character.is_ascii_alphabetic() {
        end += character.len_utf8();
      } else {
        break;
      }
    }
    self.lexer.rewind(self.current_checkpoint.clone());
    self.lexer.set_position(end);
    let range = TextRange::new(
      biome_rowan::TextSize::try_from(start).expect("sources are smaller than 4 GiB"),
      biome_rowan::TextSize::try_from(end).expect("sources are smaller than 4 GiB"),
    );
    self.current = Token {
      kind: ERROR_TOKEN,
      range,
    };
    Some(range)
  }

  /// Re-lexes the current token in a new lexing context (JSX child text over
  /// a regularly-lexed word, during opening-tag recovery). Returns the new
  /// current kind.
  pub fn re_lex_in_context(&mut self, context: LexContext) -> TogiSyntaxKind {
    let has_line_break = self.preceding_line_break;
    self.lexer.rewind(self.current_checkpoint.clone());
    self.current_checkpoint = self.lexer.checkpoint();
    self.current = self.lexer.next_token(context);
    debug_assert!(TriviaPieceKind::try_from(self.current.kind).is_err());
    self.preceding_line_break = has_line_break;
    self.current.kind
  }
}

impl TokenSource for TogiTokenSource<'_> {
  type Kind = TogiSyntaxKind;

  fn current(&self) -> Self::Kind {
    self.current.kind
  }

  fn current_range(&self) -> TextRange {
    self.current.range
  }

  fn text(&self) -> &str {
    self.source
  }

  fn has_preceding_line_break(&self) -> bool {
    self.preceding_line_break
  }

  fn bump(&mut self) {
    self.bump_with_context(LexContext::Regular);
  }

  fn skip_as_trivia(&mut self) {
    self.skip_as_trivia_with_context(LexContext::Regular);
  }

  fn finish(self) -> (Vec<Trivia>, Vec<ParseDiagnostic>) {
    let mut diagnostics = self.lexer.finish();
    diagnostics.sort_by_key(|diagnostic| diagnostic.span().map(TextRange::start));
    (self.trivia, diagnostics)
  }
}

impl BumpWithContext for TogiTokenSource<'_> {
  type Context = LexContext;

  fn bump_with_context(&mut self, context: Self::Context) {
    if self.current() != EOF {
      self.last_bumped_end = Some(usize::from(self.current_range().end()));
      self.next_non_trivia(context, false);
    }
  }

  fn skip_as_trivia_with_context(&mut self, context: Self::Context) {
    if self.current() != EOF {
      // A skipped token right after a bumped token on the same line is
      // that token's trailing trivia; anywhere else (the start of the
      // file, after a line break) it leads the next token. The wrong
      // choice stalls the tree sink's trivia cursor on the whitespace
      // after the skipped token, shifting every later token's text.
      let trailing = self.last_bumped_end.is_some() && !self.preceding_line_break;
      self.trivia.push(Trivia::new(
        TriviaPieceKind::Skipped,
        self.current_range(),
        trailing,
      ));
      self.last_bumped_end = Some(usize::from(self.current_range().end()));
      self.next_non_trivia(context, false);
    }
  }
}
