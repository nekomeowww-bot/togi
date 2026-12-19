//! Token shapes recognized by `logos`, and their syntax kinds.

use biome_parser::diagnostic::ParseDiagnostic;
use biome_rowan::{TextRange, TextSize};
use logos::Logos;

use super::Extras;
#[allow(
  clippy::enum_glob_use,
  reason = "syntax kinds read like grammar terminals"
)]
use crate::TogiSyntaxKind::{self, *};
#[derive(Logos, Debug, Clone, Copy, PartialEq, Eq)]
#[logos(extras = Extras)]
pub(super) enum RawToken {
  #[regex(r"\r\n|\n|\r|\u{2028}|\u{2029}")]
  Newline,
  #[regex(r"[\t\v\f\p{Zs}\u{FEFF}]+")]
  Whitespace,
  #[regex(r"//[^\r\n\u{2028}\u{2029}]*", allow_greedy = true)]
  Comment,
  /// `/** ... */` is a documentation comment (ADR-0010). It keeps its own
  /// token kind in the lexer, but the token source classifies it as comment
  /// trivia, so it can appear anywhere; the `doc_comments` accessors recover
  /// it from that trivia by its `/**` prefix.
  #[token("/**", block_comment)]
  DocComment,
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
  #[token("...")]
  Dot3,
  #[token("..=")]
  Dot2Eq,
  #[token("=")]
  Eq,
  #[token("==")]
  Eq2,
  #[token("===")]
  Eq3,
  #[token("!=")]
  Neq,
  #[token("!==")]
  Neq2,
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
  #[token("**")]
  Star2,
  #[token("/")]
  Slash,
  #[token("%")]
  Percent,
  #[token("+=")]
  PlusEq,
  #[token("-=")]
  MinusEq,
  #[token("*=")]
  StarEq,
  #[token("/=")]
  SlashEq,
  #[token("%=")]
  PercentEq,
  // Lexed as JavaScript does, only so that `x++` gets a habit diagnostic.
  #[token("++")]
  Plus2,
  #[token("--")]
  Minus2,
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
  #[token("'")]
  Quote,
  #[token("`")]
  Backtick,
  #[token("\"")]
  DoubleQuote,
}

/// Consumes a `/* ... */` comment after its opening (`/*`, or `/**` for a doc
/// comment). An unterminated comment runs to the end of the file and is reported
/// at its start.
pub(super) fn block_comment(lex: &mut logos::Lexer<RawToken>) {
  let opening = lex.span().end - lex.span().start;
  // `/**/` closes at once: the third `*` is the doc-comment marker and the `*`
  // of the closing `*/` at the same time.
  if opening == 3 && lex.remainder().starts_with('/') {
    lex.bump(1);
  } else if let Some(end) = lex.remainder().find("*/") {
    lex.bump(end + 2);
  } else {
    let start = lex.extras.offset + lex.span().start;
    lex.bump(lex.remainder().len());
    let range = text_range(start, start + opening);
    lex.extras.diagnostics.push(
      ParseDiagnostic::new("unterminated block comment", range).with_hint("add `*/` to close it"),
    );
  }
}

pub(super) const fn kind_of(raw: RawToken) -> TogiSyntaxKind {
  match raw {
    RawToken::Newline => NEWLINE,
    RawToken::Whitespace => WHITESPACE,
    RawToken::Comment => COMMENT,
    RawToken::DocComment => DOC_COMMENT,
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
    RawToken::Dot3 => DOT3,
    RawToken::Dot2Eq => DOT2EQ,
    RawToken::Eq => EQ,
    RawToken::Eq2 => EQ2,
    RawToken::Eq3 => EQ3,
    RawToken::Neq => NEQ,
    RawToken::Neq2 => NEQ2,
    RawToken::LAngle => L_ANGLE,
    RawToken::RAngle => R_ANGLE,
    RawToken::LtEq => LTEQ,
    RawToken::GtEq => GTEQ,
    RawToken::Plus => PLUS,
    RawToken::Minus => MINUS,
    RawToken::Star => STAR,
    RawToken::Star2 => STAR2,
    RawToken::Slash => SLASH,
    RawToken::Percent => PERCENT,
    RawToken::PlusEq => PLUS_EQ,
    RawToken::MinusEq => MINUS_EQ,
    RawToken::StarEq => STAR_EQ,
    RawToken::SlashEq => SLASH_EQ,
    RawToken::PercentEq => PERCENT_EQ,
    RawToken::Plus2 => PLUS2,
    RawToken::Minus2 => MINUS2,
    RawToken::Bang => BANG,
    RawToken::Amp2 => AMP2,
    RawToken::Pipe => PIPE,
    RawToken::Pipe2 => PIPE2,
    RawToken::PipeGt => PIPE_GT,
    RawToken::Question => QUESTION,
    RawToken::FatArrow => FAT_ARROW,
    RawToken::ThinArrow => THIN_ARROW,
    RawToken::Hash => HASH,
    // `'`/`"`/`` ` `` openings are scanned by the string machinery in
    // `regular_token`, never through `kind_of`; keep a mapping for totality.
    RawToken::Quote | RawToken::Backtick | RawToken::DoubleQuote => TOGI_STRING_LITERAL,
  }
}

pub(super) fn text_range(start: usize, end: usize) -> TextRange {
  let size = |offset: usize| TextSize::try_from(offset).expect("sources are smaller than 4 GiB");
  TextRange::new(size(start), size(end))
}
