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
  /// Byte offset of the lexed slice in the whole source.
  offset: usize,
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
  #[token("'")]
  Quote,
}

/// Consumes a `/* ... */` comment after its opening (`/*`, or `/**` for a doc
/// comment). An unterminated comment runs to the end of the file and is reported
/// at its start.
fn block_comment(lex: &mut logos::Lexer<RawToken>) {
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

const fn kind_of(raw: RawToken) -> TogiSyntaxKind {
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
    RawToken::Quote => TOGI_STRING_LITERAL,
  }
}

fn text_range(start: usize, end: usize) -> TextRange {
  let size = |offset: usize| TextSize::try_from(offset).expect("sources are smaller than 4 GiB");
  TextRange::new(size(start), size(end))
}

/// How a chunk of string text ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ChunkEnd {
  /// At the closing `'`.
  Quote,
  /// At a `{` that opens an interpolation.
  Brace,
  /// At a line break or the end of the file: the string is unterminated.
  Unterminated,
}

/// Scans string text from `from` (just after `'` or after the `}` closing an
/// interpolation) and returns where the chunk ends, including its terminator.
fn scan_string_chunk(source: &str, from: usize) -> (usize, ChunkEnd) {
  let mut chars = source[from ..].char_indices();
  while let Some((index, character)) = chars.next() {
    match character {
      '\\' => match chars.next() {
        Some((_, '\r' | '\n' | '\u{2028}' | '\u{2029}')) | None =>
          return (from + index + 1, ChunkEnd::Unterminated),
        Some(_) => {},
      },
      '\'' => return (from + index + 1, ChunkEnd::Quote),
      '{' => return (from + index + 1, ChunkEnd::Brace),
      '\r' | '\n' | '\u{2028}' | '\u{2029}' => return (from + index, ChunkEnd::Unterminated),
      _ => {},
    }
  }
  (source.len(), ChunkEnd::Unterminated)
}

/// An interpolation that is open: the `{`s nested in it and where its string
/// starts.
struct Interpolation {
  depth: u32,
  string_start: usize,
}

fn unterminated_string(start: usize) -> ParseDiagnostic {
  ParseDiagnostic::new("unterminated string", text_range(start, start + 1))
    .with_hint("strings end on the line they start; add the closing `'`")
}

/// String state across tokens: the interpolations that are open.
#[derive(Default)]
struct Strings {
  open: Vec<Interpolation>,
  diagnostics: Vec<ParseDiagnostic>,
}

impl Strings {
  /// After an opening `'` at `start`: the token kind and where it ends.
  fn quote(&mut self, source: &str, start: usize, after: usize) -> (TogiSyntaxKind, usize) {
    let (end, how) = scan_string_chunk(source, after);
    let kind = match how {
      ChunkEnd::Quote => TOGI_STRING_LITERAL,
      ChunkEnd::Brace => {
        self.open.push(Interpolation {
          depth: 0,
          string_start: start,
        });
        TOGI_STRING_HEAD
      },
      ChunkEnd::Unterminated => {
        self.diagnostics.push(unterminated_string(start));
        TOGI_STRING_LITERAL
      },
    };
    (kind, end)
  }

  fn open_brace(&mut self) {
    if let Some(open) = self.open.last_mut() {
      open.depth += 1;
    }
  }

  /// After a `}`: either it closes an interpolation, and the string text up to
  /// the next `{` or the closing quote belongs to the token, or it is a plain
  /// brace.
  fn close_brace(&mut self, source: &str, after: usize) -> (TogiSyntaxKind, usize) {
    let Some(open) = self.open.last_mut() else {
      return (R_CURLY, after);
    };
    if open.depth > 0 {
      open.depth -= 1;
      return (R_CURLY, after);
    }
    let string_start = open.string_start;
    let (end, how) = scan_string_chunk(source, after);
    if how == ChunkEnd::Brace {
      return (TOGI_STRING_MIDDLE, end);
    }
    self.open.pop();
    if how == ChunkEnd::Unterminated {
      self.diagnostics.push(unterminated_string(string_start));
    }
    (TOGI_STRING_TAIL, end)
  }

  /// A string, interpolations included, ends on the line it starts.
  fn line_break(&mut self) {
    for open in std::mem::take(&mut self.open) {
      self
        .diagnostics
        .push(unterminated_string(open.string_start));
    }
  }
}

/// Lexes the whole source. The last token is always an empty `EOF`.
pub fn tokenize(source: &str) -> (Vec<Token>, Vec<ParseDiagnostic>) {
  let mut tokens = Vec::new();
  let mut strings = Strings::default();
  let mut position = if source.starts_with('\u{FEFF}') {
    tokens.push(Token {
      kind: UNICODE_BOM,
      range: text_range(0, 3),
    });
    3
  } else {
    0
  };
  while position < source.len() {
    let mut lexer = RawToken::lexer_with_extras(&source[position ..], Extras {
      offset: position,
      diagnostics: Vec::new(),
    });
    let Some(raw) = lexer.next() else { break };
    let start = position + lexer.span().start;
    let after = position + lexer.span().end;
    let (kind, end) = match raw {
      Ok(RawToken::Ident) => (
        TogiSyntaxKind::from_keyword(lexer.slice()).unwrap_or(IDENT),
        after,
      ),
      Ok(RawToken::Quote) => strings.quote(source, start, after),
      Ok(RawToken::LCurly) => {
        strings.open_brace();
        (L_CURLY, after)
      },
      Ok(RawToken::RCurly) => strings.close_brace(source, after),
      Ok(RawToken::Newline) => {
        strings.line_break();
        (NEWLINE, after)
      },
      Ok(raw) => (kind_of(raw), after),
      Err(()) => {
        let character = lexer.slice().chars().next().unwrap_or_default();
        strings.diagnostics.push(ParseDiagnostic::new(
          format!("unexpected character `{character}`"),
          text_range(start, after),
        ));
        (ERROR_TOKEN, after)
      },
    };
    strings.diagnostics.append(&mut lexer.extras.diagnostics);
    tokens.push(Token {
      kind,
      range: text_range(start, end),
    });
    position = end;
  }
  strings.line_break();
  tokens.push(Token {
    kind: EOF,
    range: text_range(source.len(), source.len()),
  });
  let mut diagnostics = strings.diagnostics;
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
  fn plain_strings_are_one_token() {
    assert_eq!(kinds(r"'it\'s {not} ok'"), [
      TOGI_STRING_HEAD,
      IDENT,
      TOGI_STRING_TAIL,
      EOF
    ]);
    assert_eq!(kinds(r"'a \{b} c'"), [TOGI_STRING_LITERAL, EOF]);
  }

  #[test]
  fn interpolations_nest() {
    assert_eq!(kinds("'a{ f({ x: 'b{c}d' }) }e'"), [
      TOGI_STRING_HEAD,
      WHITESPACE,
      IDENT,
      L_PAREN,
      L_CURLY,
      WHITESPACE,
      IDENT,
      COLON,
      WHITESPACE,
      TOGI_STRING_HEAD,
      IDENT,
      TOGI_STRING_TAIL,
      WHITESPACE,
      R_CURLY,
      R_PAREN,
      WHITESPACE,
      TOGI_STRING_TAIL,
      EOF
    ]);
  }

  #[test]
  fn unterminated_strings_end_at_the_line_break() {
    let (tokens, diagnostics) = tokenize("'open\nfn");
    assert_eq!(tokens[0].kind, TOGI_STRING_LITERAL);
    assert_eq!(tokens[2].kind, FN_KW);
    assert_eq!(diagnostics.len(), 1);
    let (_, diagnostics) = tokenize("'a{b\nfn");
    assert_eq!(diagnostics.len(), 1);
  }

  #[test]
  fn doc_comments_are_their_own_token() {
    assert_eq!(kinds("/** documented */ fn"), [
      DOC_COMMENT,
      WHITESPACE,
      FN_KW,
      EOF
    ]);
    assert_eq!(kinds("/**/"), [DOC_COMMENT, EOF]);
    assert_eq!(kinds("/* plain */"), [MULTILINE_COMMENT, EOF]);
  }

  #[test]
  fn unterminated_block_comment_runs_to_the_end() {
    let (tokens, diagnostics) = tokenize("/* open\nfn");
    assert_eq!(tokens[0].kind, MULTILINE_COMMENT);
    assert_eq!(tokens[1].kind, EOF);
    assert_eq!(diagnostics.len(), 1);
  }
}
