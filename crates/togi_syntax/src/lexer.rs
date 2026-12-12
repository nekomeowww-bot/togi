//! Turns source text into tokens, trivia included, with `logos` (ADR-0026).
//!
//! Every byte of the input ends up in exactly one token, so the parser can build
//! a lossless tree. Bytes that start no token become `ERROR_TOKEN`s with a
//! diagnostic; the lexer never fails.

use biome_parser::diagnostic::ParseDiagnostic;
use biome_rowan::{TextRange, TextSize};
use logos::Logos;

#[allow(
  clippy::enum_glob_use,
  reason = "syntax kinds read like grammar terminals"
)]
use crate::TogiSyntaxKind::{self, *};

/// A token: its kind and where it is in the source.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Token {
  /// The kind of the token.
  pub kind: TogiSyntaxKind,
  /// The byte range of the token in the source.
  pub range: TextRange,
}

#[derive(Default)]
struct Extras {
  diagnostics: Vec<ParseDiagnostic>,
}

#[derive(Logos, Debug, Clone, Copy, PartialEq, Eq)]
#[logos(extras = Extras)]
enum RawToken {
  #[regex(r"\r\n|\n|\r|\u{2028}|\u{2029}")]
  Newline,
  #[regex(r"[\t\v\f\p{Zs}\u{FEFF}]+")]
  Whitespace,
  #[regex(r"//[^\r\n\u{2028}\u{2029}]*", allow_greedy = true)]
  Comment,
  #[token("/*", block_comment)]
  MultilineComment,
  #[regex(r"[\p{ID_Start}$_][\p{ID_Continue}$\u{200C}\u{200D}]*")]
  Ident,
  #[regex(r"[0-9](_?[0-9])*(\.[0-9](_?[0-9])*)?([eE][+-]?[0-9](_?[0-9])*)?")]
  #[regex(r"[0-9](_?[0-9])*n")]
  #[regex(r"0[xX][0-9a-fA-F](_?[0-9a-fA-F])*n?")]
  #[regex(r"0[oO][0-7](_?[0-7])*n?")]
  #[regex(r"0[bB][01](_?[01])*n?")]
  Number,

  #[token("(")]
  LParen,
  #[token(")")]
  RParen,
  #[token("{")]
  LCurly,
  #[token("}")]
  RCurly,
  #[token("[")]
  LBrack,
  #[token("]")]
  RBrack,
  #[token(",")]
  Comma,
  #[token(";")]
  Semicolon,
  #[token(":")]
  Colon,
  #[token("::")]
  Colon2,
  #[token(".")]
  Dot,
  #[token("..")]
  Dot2,
  #[token("=")]
  Eq,
  #[token("==")]
  Eq2,
  #[token("!=")]
  Neq,
  #[token("<")]
  LAngle,
  #[token(">")]
  RAngle,
  #[token("<=")]
  LtEq,
  #[token(">=")]
  GtEq,
  #[token("+")]
  Plus,
  #[token("-")]
  Minus,
  #[token("*")]
  Star,
  #[token("/")]
  Slash,
  #[token("%")]
  Percent,
  #[token("!")]
  Bang,
  #[token("&&")]
  Amp2,
  #[token("|")]
  Pipe,
  #[token("||")]
  Pipe2,
  #[token("|>")]
  PipeGt,
  #[token("?")]
  Question,
  #[token("=>")]
  FatArrow,
  #[token("->")]
  ThinArrow,
  #[token("#")]
  Hash,
}

/// Consumes a `/* ... */` comment after its opening `/*`. An unterminated comment
/// runs to the end of the file and is reported at its start.
fn block_comment(lex: &mut logos::Lexer<RawToken>) {
  if let Some(end) = lex.remainder().find("*/") {
    lex.bump(end + 2);
  } else {
    let start = lex.span().start;
    lex.bump(lex.remainder().len());
    let range = text_range(start, start + 2);
    lex.extras.diagnostics.push(
      ParseDiagnostic::new("unterminated block comment", range).with_hint("add `*/` to close it"),
    );
  }
}

const fn kind_of(raw: RawToken) -> TogiSyntaxKind {
  match raw {
    RawToken::Newline => NEWLINE,
    RawToken::Whitespace => WHITESPACE,
    RawToken::Comment => COMMENT,
    RawToken::MultilineComment => MULTILINE_COMMENT,
    RawToken::Ident => IDENT,
    RawToken::Number => TOGI_NUMBER_LITERAL,
    RawToken::LParen => L_PAREN,
    RawToken::RParen => R_PAREN,
    RawToken::LCurly => L_CURLY,
    RawToken::RCurly => R_CURLY,
    RawToken::LBrack => L_BRACK,
    RawToken::RBrack => R_BRACK,
    RawToken::Comma => COMMA,
    RawToken::Semicolon => SEMICOLON,
    RawToken::Colon => COLON,
    RawToken::Colon2 => COLON2,
    RawToken::Dot => DOT,
    RawToken::Dot2 => DOT2,
    RawToken::Eq => EQ,
    RawToken::Eq2 => EQ2,
    RawToken::Neq => NEQ,
    RawToken::LAngle => L_ANGLE,
    RawToken::RAngle => R_ANGLE,
    RawToken::LtEq => LTEQ,
    RawToken::GtEq => GTEQ,
    RawToken::Plus => PLUS,
    RawToken::Minus => MINUS,
    RawToken::Star => STAR,
    RawToken::Slash => SLASH,
    RawToken::Percent => PERCENT,
    RawToken::Bang => BANG,
    RawToken::Amp2 => AMP2,
    RawToken::Pipe => PIPE,
    RawToken::Pipe2 => PIPE2,
    RawToken::PipeGt => PIPE_GT,
    RawToken::Question => QUESTION,
    RawToken::FatArrow => FAT_ARROW,
    RawToken::ThinArrow => THIN_ARROW,
    RawToken::Hash => HASH,
  }
}

fn text_range(start: usize, end: usize) -> TextRange {
  let size = |offset: usize| TextSize::try_from(offset).expect("sources are smaller than 4 GiB");
  TextRange::new(size(start), size(end))
}

/// Lexes the whole source. The last token is always an empty `EOF`.
pub fn tokenize(source: &str) -> (Vec<Token>, Vec<ParseDiagnostic>) {
  let mut tokens = Vec::new();
  let offset = if source.starts_with('\u{FEFF}') {
    tokens.push(Token {
      kind: UNICODE_BOM,
      range: text_range(0, 3),
    });
    3
  } else {
    0
  };
  let mut lexer = RawToken::lexer(&source[offset ..]);
  while let Some(raw) = lexer.next() {
    let span = lexer.span();
    let range = text_range(offset + span.start, offset + span.end);
    let kind = match raw {
      Ok(RawToken::Ident) => TogiSyntaxKind::from_keyword(lexer.slice()).unwrap_or(IDENT),
      Ok(raw) => kind_of(raw),
      Err(()) => {
        let character = lexer.slice().chars().next().unwrap_or_default();
        lexer.extras.diagnostics.push(ParseDiagnostic::new(
          format!("unexpected character `{character}`"),
          range,
        ));
        ERROR_TOKEN
      },
    };
    tokens.push(Token { kind, range });
  }
  tokens.push(Token {
    kind: EOF,
    range: text_range(source.len(), source.len()),
  });
  let mut diagnostics = lexer.extras.diagnostics;
  diagnostics.sort_by_key(|diagnostic| diagnostic.span().map(TextRange::start));
  (tokens, diagnostics)
}

#[cfg(test)]
mod tests {
  use super::tokenize;
  #[allow(
    clippy::enum_glob_use,
    reason = "syntax kinds read like grammar terminals"
  )]
  use crate::TogiSyntaxKind::{self, *};

  fn kinds(source: &str) -> Vec<TogiSyntaxKind> {
    tokenize(source)
      .0
      .into_iter()
      .map(|token| token.kind)
      .collect()
  }

  #[test]
  fn keywords_are_recognised() {
    assert_eq!(kinds("fn where pub fnx"), [
      FN_KW, WHITESPACE, WHERE_KW, WHITESPACE, PUB_KW, WHITESPACE, IDENT, EOF
    ]);
  }

  #[test]
  fn numbers_take_javascript_forms() {
    for number in [
      "0", "1_000", "3.25", "1e-9", "0xFF_FF", "0o17", "0b1010", "10n", "0xFFn",
    ] {
      assert_eq!(kinds(number), [TOGI_NUMBER_LITERAL, EOF], "{number}");
    }
    assert_eq!(kinds("1..10"), [
      TOGI_NUMBER_LITERAL,
      DOT2,
      TOGI_NUMBER_LITERAL,
      EOF
    ]);
  }

  #[test]
  fn longest_punctuation_wins() {
    assert_eq!(kinds("|>::=>"), [PIPE_GT, COLON2, FAT_ARROW, EOF]);
  }

  #[test]
  fn unicode_identifiers_and_dollar_follow_javascript() {
    assert_eq!(kinds("$el café_1"), [IDENT, WHITESPACE, IDENT, EOF]);
  }

  #[test]
  fn unknown_characters_become_error_tokens() {
    let (tokens, diagnostics) = tokenize("a @ b");
    assert_eq!(tokens[2].kind, ERROR_TOKEN);
    assert_eq!(diagnostics.len(), 1);
  }

  #[test]
  fn unterminated_block_comment_runs_to_the_end() {
    let (tokens, diagnostics) = tokenize("/* open\nfn");
    assert_eq!(tokens[0].kind, MULTILINE_COMMENT);
    assert_eq!(tokens[1].kind, EOF);
    assert_eq!(diagnostics.len(), 1);
  }
}
