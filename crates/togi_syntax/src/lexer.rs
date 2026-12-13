//! Turns source text into tokens, trivia included, with `logos` (ADR-0026).
//!
//! Every byte of the input ends up in exactly one token, so the parser can build
//! a lossless tree. Bytes that start no token become `ERROR_TOKEN`s with a
//! diagnostic; the lexer never fails.
//!
//! The token source drives this lexer one token at a time (not the whole file
//! up front), because JSX needs different token shapes than regular code:
//! text runs in element children and `"…"` attribute strings. The parser says
//! which shape the next token should have with a [`LexContext`], in the style
//! of Biome's lexer contexts. Regular code always uses [`LexContext::Regular`],
//! so `.tg` lexing is exactly what it was before JSX existed; the old
//! whole-file tokenize is kept as a wrapper over the step-by-step lexer.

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

/// How the next token should be scanned. The parser picks the context when it
/// bumps a token that is followed by specially-shaped content (`>` of an
/// opening tag, `=` before an attribute value, `}` closing a `{expr}` child).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LexContext {
  /// Ordinary togi code.
  #[default]
  Regular,
  /// JSX element children: a text run up to `<` or `{`, or those single
  /// characters themselves.
  JsxChild,
  /// Right after an attribute `=`: a `"…"` JSX string, or ordinary lexing for
  /// `'…'` strings, `{expr}` values and nested elements.
  JsxAttributeValue,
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

/// Scans backtick-string text from `from` (just after a backtick or after the
/// `}` closing an interpolation) and returns where the chunk ends, including
/// its terminator. A template interpolation opens with `${`, not a bare `{`.
fn scan_backtick_chunk(source: &str, from: usize) -> (usize, ChunkEnd) {
  let mut chars = source[from ..].char_indices().peekable();
  while let Some((index, character)) = chars.next() {
    match character {
      '\\' => match chars.peek() {
        Some((_, '\r' | '\n' | '\u{2028}' | '\u{2029}')) | None =>
          return (from + index + 1, ChunkEnd::Unterminated),
        Some((_, '$')) => {
          // `\${` is escaped text, not an interpolation opener.
          chars.next();
          if chars.peek().is_some_and(|(_, next)| *next == '{') {
            chars.next();
          }
        },
        Some(_) => {
          chars.next();
        },
      },
      '`' => return (from + index + 1, ChunkEnd::Quote),
      '$' if chars.peek().is_some_and(|(_, next)| *next == '{') => {
        chars.next();
        return (from + index + 2, ChunkEnd::Brace);
      },
      '\r' | '\n' | '\u{2028}' | '\u{2029}' => return (from + index, ChunkEnd::Unterminated),
      _ => {},
    }
  }
  (source.len(), ChunkEnd::Unterminated)
}

/// Scans a double-quoted string from `from` (just after the opening `"`):
/// raw text with backslash escapes, no interpolation, ending on its line.
fn scan_double_quoted_chunk(source: &str, from: usize) -> (usize, ChunkEnd) {
  let mut chars = source[from ..].char_indices();
  while let Some((index, character)) = chars.next() {
    match character {
      '\\' => match chars.next() {
        Some((_, '\r' | '\n' | '\u{2028}' | '\u{2029}')) | None =>
          return (from + index + 1, ChunkEnd::Unterminated),
        Some(_) => {},
      },
      '"' => return (from + index + 1, ChunkEnd::Quote),
      '\r' | '\n' | '\u{2028}' | '\u{2029}' => return (from + index, ChunkEnd::Unterminated),
      _ => {},
    }
  }
  (source.len(), ChunkEnd::Unterminated)
}

/// Scans string text from `from` (just after `'` or after the `}` closing an
/// interpolation) and returns where the chunk ends, including its terminator.
/// Escapes follow ADR-0008: `\u{…}` is a unicode escape (never an
/// interpolation opener), an unknown alphanumeric escape is an error, and
/// `\{` stays a literal brace.
fn scan_string_chunk(
  source: &str,
  from: usize,
  diagnostics: &mut Vec<ParseDiagnostic>,
) -> (usize, ChunkEnd) {
  let mut chars = source[from ..].char_indices().peekable();
  while let Some((index, character)) = chars.next() {
    match character {
      '\\' => match chars.next() {
        Some((_, '\r' | '\n' | '\u{2028}' | '\u{2029}')) | None =>
          return (from + index + 1, ChunkEnd::Unterminated),
        Some((escaped_at, escaped)) => {
          if scan_escape(
            source,
            from,
            index,
            escaped_at,
            escaped,
            &mut chars,
            diagnostics,
          ) {
            return (from + index + 1, ChunkEnd::Unterminated);
          }
        },
      },
      '\'' => return (from + index + 1, ChunkEnd::Quote),
      '{' => return (from + index + 1, ChunkEnd::Brace),
      '\r' | '\n' | '\u{2028}' | '\u{2029}' => return (from + index, ChunkEnd::Unterminated),
      _ => {},
    }
  }
  (source.len(), ChunkEnd::Unterminated)
}

/// Scans multi-line string text from `from` (just after `'''` or after the
/// `}` closing an interpolation) and returns where the chunk ends, including
/// its terminator: the closing `'''` or an interpolation `{`. Line breaks are
/// ordinary content, and escapes follow the same rules as single-line strings.
fn scan_multiline_chunk(
  source: &str,
  from: usize,
  diagnostics: &mut Vec<ParseDiagnostic>,
) -> (usize, ChunkEnd) {
  let mut chars = source[from ..].char_indices().peekable();
  while let Some((index, character)) = chars.next() {
    match character {
      '\\' => match chars.next() {
        None => return (source.len(), ChunkEnd::Unterminated),
        Some((escaped_at, escaped)) => {
          // A backslash before a line break is an escaped line break here,
          // not the end of the string (the single-line scan ends there).
          if !matches!(escaped, '\r' | '\n' | '\u{2028}' | '\u{2029}')
            && scan_escape(
              source,
              from,
              index,
              escaped_at,
              escaped,
              &mut chars,
              diagnostics,
            )
          {
            return (from + index + 1, ChunkEnd::Unterminated);
          }
        },
      },
      '\'' if source[from + index ..].starts_with("'''") =>
        return (from + index + 3, ChunkEnd::Quote),
      '{' => return (from + index + 1, ChunkEnd::Brace),
      _ => {},
    }
  }
  (source.len(), ChunkEnd::Unterminated)
}

/// Scans a raw single-line string body from `from` (just after the opening
/// `'`): no escapes and no interpolation, closed by `'` followed by `hashes`
/// `#` characters. Returns where it ends, including the closing delimiter,
/// and whether the closing delimiter was found.
fn scan_raw_chunk(source: &str, from: usize, hashes: usize) -> (usize, bool) {
  for (index, character) in source[from ..].char_indices() {
    match character {
      '\r' | '\n' | '\u{2028}' | '\u{2029}' => return (from + index, false),
      '\'' => {
        let after_quote = from + index + 1;
        let following = source[after_quote ..]
          .chars()
          .take_while(|next| *next == '#')
          .count();
        if following >= hashes {
          return (after_quote + hashes, true);
        }
      },
      _ => {},
    }
  }
  (source.len(), false)
}

/// Scans a raw multi-line string body from `from` (just after `r'''`): no
/// escapes and no interpolation, closed by `'''`. Returns where it ends,
/// including the closing delimiter, and whether it was found.
fn scan_raw_multiline_chunk(source: &str, from: usize) -> (usize, bool) {
  source[from ..]
    .find("'''")
    .map_or((source.len(), false), |index| (from + index + 3, true))
}

/// Validates one escape in a single-quoted string chunk (the backslash at
/// `index` and the escaped character at `escaped_at` are already consumed):
/// `\u{…}` / `\uNNNN` and `\xNN` must be well-formed, an unknown
/// alphanumeric escape is an error, and punctuation escapes (`\'`, `\\`,
/// `\{`, …) pass through. Returns whether the chunk ended unterminated
/// (a line break inside a `\u{…}` escape).
fn scan_escape(
  source: &str,
  from: usize,
  index: usize,
  escaped_at: usize,
  escaped: char,
  chars: &mut std::iter::Peekable<std::str::CharIndices<'_>>,
  diagnostics: &mut Vec<ParseDiagnostic>,
) -> bool {
  let invalid_unicode = |diagnostics: &mut Vec<ParseDiagnostic>, end: usize| {
    diagnostics.push(
      ParseDiagnostic::new(
        "invalid unicode escape in a string",
        text_range(from + index, end),
      )
      .with_hint("write `\\u{41}` with hexadecimal digits for a unicode code point"),
    );
  };
  match escaped {
    'u' if chars.peek().is_some_and(|(_, next)| *next == '{') => {
      chars.next();
      let mut hex = String::new();
      let mut closed = false;
      let mut end = from + escaped_at + 1;
      for (at, digit) in chars.by_ref() {
        end = from + at + digit.len_utf8();
        if digit == '}' {
          closed = true;
          break;
        }
        if digit == '\r' || digit == '\n' || digit == '\u{2028}' || digit == '\u{2029}' {
          return true;
        }
        hex.push(digit);
      }
      let valid = closed
        && !hex.is_empty()
        && u32::from_str_radix(&hex, 16).is_ok_and(|value| char::from_u32(value).is_some());
      if !valid {
        invalid_unicode(diagnostics, end);
      }
      false
    },
    'u' => {
      let mut digits = 0_usize;
      while digits < 4
        && chars
          .peek()
          .is_some_and(|(_, next)| next.is_ascii_hexdigit())
      {
        chars.next();
        digits += 1;
      }
      if digits != 4 {
        let end = chars.peek().map_or(source.len(), |(at, _)| from + at);
        invalid_unicode(diagnostics, end);
      }
      false
    },
    'x' => {
      let mut digits = 0_usize;
      while digits < 2
        && chars
          .peek()
          .is_some_and(|(_, next)| next.is_ascii_hexdigit())
      {
        chars.next();
        digits += 1;
      }
      if digits != 2 {
        let end = chars.peek().map_or(source.len(), |(at, _)| from + at);
        diagnostics.push(
          ParseDiagnostic::new(
            "invalid hex escape in a string",
            text_range(from + index, end),
          )
          .with_hint("write `\\x41` with two hexadecimal digits"),
        );
      }
      false
    },
    escaped
      if escaped.is_ascii_alphanumeric()
        && !matches!(escaped, 'n' | 'r' | 't' | '0' | 'b' | 'f' | 'v') =>
    {
      diagnostics.push(
        ParseDiagnostic::new(
          format!("unknown escape `\\{escaped}` in a string"),
          text_range(from + index, from + escaped_at + escaped.len_utf8()),
        )
        .with_hint(
          "write `\\\\` for a literal backslash, then the character; known escapes are \
           `\\n`, `\\r`, `\\t`, `\\0`, `\\b`, `\\f`, `\\v`, `\\'`, `\\\"`, `\\\\`, `\\xNN`, \
           `\\u{…}`, `\\{` and `\\}`",
        ),
      );
      false
    },
    _ => false,
  }
}

/// An interpolation that is open: the `{`s nested in it and where its string
/// starts.
#[derive(Debug, Clone)]
struct Interpolation {
  depth: u32,
  string_start: usize,
  /// A backtick template string (`${…}` interpolations) rather than a togi
  /// single-quoted string (`{…}` interpolations).
  backtick: bool,
  /// A `'''…'''` multi-line string: line breaks inside its interpolations do
  /// not end it, unlike a single-line string's.
  multiline: bool,
}

fn unterminated_string(start: usize) -> ParseDiagnostic {
  ParseDiagnostic::new("unterminated string", text_range(start, start + 1))
    .with_hint("strings end on the line they start; add the closing `'`")
}

fn unterminated_backtick(start: usize) -> ParseDiagnostic {
  ParseDiagnostic::new("unterminated template string", text_range(start, start + 1))
    .with_hint("template strings end on the line they start; add the closing backtick")
}

fn unterminated_double_quoted(start: usize) -> ParseDiagnostic {
  ParseDiagnostic::new("unterminated string", text_range(start, start + 1))
    .with_hint("strings end on the line they start; add the closing `\"`")
}

fn unterminated_raw_string(start: usize) -> ParseDiagnostic {
  ParseDiagnostic::new("unterminated string", text_range(start, start + 1))
    .with_hint("raw strings end on the line they start; add the closing `'`")
}

fn unterminated_multiline_string(start: usize) -> ParseDiagnostic {
  ParseDiagnostic::new("unterminated string", text_range(start, start + 1))
    .with_hint("add the closing `'''`")
}

/// String state across tokens: the interpolations that are open.
#[derive(Default)]
struct Strings {
  open: Vec<Interpolation>,
}

impl Strings {
  /// After an opening `'` at `start`: the token kind and where it ends.
  fn quote(
    &mut self,
    source: &str,
    start: usize,
    after: usize,
    diagnostics: &mut Vec<ParseDiagnostic>,
  ) -> (TogiSyntaxKind, usize) {
    let (end, how) = scan_string_chunk(source, after, diagnostics);
    let kind = match how {
      ChunkEnd::Quote => TOGI_STRING_LITERAL,
      ChunkEnd::Brace => {
        self.open.push(Interpolation {
          depth: 0,
          string_start: start,
          backtick: false,
          multiline: false,
        });
        TOGI_STRING_HEAD
      },
      ChunkEnd::Unterminated => {
        diagnostics.push(unterminated_string(start));
        TOGI_STRING_LITERAL
      },
    };
    (kind, end)
  }

  /// After an opening `'''` at `start`: a multi-line string chunk, which only
  /// an interpolation or the closing `'''` ends.
  fn multiline_quote(
    &mut self,
    source: &str,
    start: usize,
    after: usize,
    diagnostics: &mut Vec<ParseDiagnostic>,
  ) -> (TogiSyntaxKind, usize) {
    let (end, how) = scan_multiline_chunk(source, after, diagnostics);
    let kind = match how {
      ChunkEnd::Quote => TOGI_MULTILINE_STRING_LITERAL,
      ChunkEnd::Brace => {
        self.open.push(Interpolation {
          depth: 0,
          string_start: start,
          backtick: false,
          multiline: true,
        });
        TOGI_MULTILINE_STRING_HEAD
      },
      ChunkEnd::Unterminated => {
        diagnostics.push(unterminated_multiline_string(start));
        TOGI_MULTILINE_STRING_LITERAL
      },
    };
    (kind, end)
  }

  /// A raw string starting at `start` (the `r`), where `after` is just past
  /// the `r`: `r'…'`, `r#'…'#` (any number of `#`) or `r'''…'''`. Returns
  /// `None` when what follows the `r` opens no raw string, so the `r` stays
  /// an ordinary identifier.
  fn raw_quote(
    source: &str,
    start: usize,
    after: usize,
    diagnostics: &mut Vec<ParseDiagnostic>,
  ) -> Option<(TogiSyntaxKind, usize)> {
    let rest = &source[after ..];
    if let Some(body) = rest.strip_prefix("'''") {
      let body_start = after + 3;
      let (end, closed) = scan_raw_multiline_chunk(source, body_start);
      if !closed {
        diagnostics.push(unterminated_multiline_string(start));
      }
      let _ = body;
      return Some((TOGI_RAW_MULTILINE_STRING_LITERAL, end));
    }
    let hashes = rest
      .chars()
      .take_while(|character| *character == '#')
      .count();
    if !rest[hashes ..].starts_with('\'') {
      return None;
    }
    let body_start = after + hashes + 1;
    let (end, closed) = scan_raw_chunk(source, body_start, hashes);
    if !closed {
      diagnostics.push(unterminated_raw_string(start));
    }
    Some((TOGI_RAW_STRING_LITERAL, end))
  }

  /// After an opening backtick at `start`: like [`Strings::quote`], but for a
  /// JavaScript template string, whose interpolations open with `${`.
  fn backtick_quote(
    &mut self,
    source: &str,
    start: usize,
    after: usize,
    diagnostics: &mut Vec<ParseDiagnostic>,
  ) -> (TogiSyntaxKind, usize) {
    let (end, how) = scan_backtick_chunk(source, after);
    let kind = match how {
      ChunkEnd::Quote => TOGI_STRING_LITERAL,
      ChunkEnd::Brace => {
        self.open.push(Interpolation {
          depth: 0,
          string_start: start,
          backtick: true,
          multiline: false,
        });
        TOGI_STRING_HEAD
      },
      ChunkEnd::Unterminated => {
        diagnostics.push(unterminated_backtick(start));
        TOGI_STRING_LITERAL
      },
    };
    (kind, end)
  }

  /// Scans a whole double-quoted string (no interpolation, so no state).
  fn double_quoted(
    source: &str,
    start: usize,
    after: usize,
    diagnostics: &mut Vec<ParseDiagnostic>,
  ) -> (TogiSyntaxKind, usize) {
    let (end, how) = scan_double_quoted_chunk(source, after);
    if how == ChunkEnd::Unterminated {
      diagnostics.push(unterminated_double_quoted(start));
    }
    (TOGI_STRING_LITERAL, end)
  }

  fn open_brace(&mut self) {
    if let Some(open) = self.open.last_mut() {
      open.depth += 1;
    }
  }

  /// After a `}`: either it closes an interpolation, and the string text up to
  /// the next `{` or the closing quote belongs to the token, or it is a plain
  /// brace.
  fn close_brace(
    &mut self,
    source: &str,
    after: usize,
    diagnostics: &mut Vec<ParseDiagnostic>,
  ) -> (TogiSyntaxKind, usize) {
    let Some(open) = self.open.last_mut() else {
      return (R_CURLY, after);
    };
    if open.depth > 0 {
      open.depth -= 1;
      return (R_CURLY, after);
    }
    let string_start = open.string_start;
    let backtick = open.backtick;
    let multiline = open.multiline;
    let (end, how) = if backtick {
      scan_backtick_chunk(source, after)
    } else if multiline {
      scan_multiline_chunk(source, after, diagnostics)
    } else {
      scan_string_chunk(source, after, diagnostics)
    };
    if how == ChunkEnd::Brace {
      return (
        if multiline {
          TOGI_MULTILINE_STRING_MIDDLE
        } else {
          TOGI_STRING_MIDDLE
        },
        end,
      );
    }
    self.open.pop();
    if how == ChunkEnd::Unterminated {
      diagnostics.push(if backtick {
        unterminated_backtick(string_start)
      } else if multiline {
        unterminated_multiline_string(string_start)
      } else {
        unterminated_string(string_start)
      });
    }
    (
      if multiline {
        TOGI_MULTILINE_STRING_TAIL
      } else {
        TOGI_STRING_TAIL
      },
      end,
    )
  }

  /// A single-line string, interpolations included, ends on the line it
  /// starts; a multi-line string's interpolations survive line breaks (its
  /// chunks hold them), but not the end of the file.
  fn line_break(&mut self, diagnostics: &mut Vec<ParseDiagnostic>, at_eof: bool) {
    let mut kept = Vec::new();
    for open in std::mem::take(&mut self.open) {
      if open.multiline && !at_eof {
        kept.push(open);
        continue;
      }
      diagnostics.push(if open.backtick {
        unterminated_backtick(open.string_start)
      } else if open.multiline {
        unterminated_multiline_string(open.string_start)
      } else {
        unterminated_string(open.string_start)
      });
    }
    self.open = kept;
  }
}

/// Where the lexer would resume from: the next token's start, the open
/// interpolations, and how many diagnostics existed. Lookahead and re-lexing
/// rewind to a checkpoint and scan again; diagnostics from the abandoned scan
/// are dropped.
#[derive(Debug, Clone)]
pub struct LexerCheckpoint {
  position: usize,
  bom_pending: bool,
  open: Vec<Interpolation>,
  diagnostics_len: usize,
}

/// Scans one token at a time from the source, in whichever context the token
/// source asks for.
pub struct Lexer<'source> {
  source: &'source str,
  strings: Strings,
  /// Byte offset where the next token starts.
  position: usize,
  bom_pending: bool,
  diagnostics: Vec<ParseDiagnostic>,
}

impl<'source> Lexer<'source> {
  pub fn new(source: &'source str) -> Self {
    Self {
      source,
      strings: Strings::default(),
      position: 0,
      bom_pending: source.starts_with('\u{FEFF}'),
      diagnostics: Vec::new(),
    }
  }

  /// Moves the next token's start (used after re-lexing a name wider).
  pub const fn set_position(&mut self, position: usize) {
    self.position = position;
  }

  pub fn checkpoint(&self) -> LexerCheckpoint {
    LexerCheckpoint {
      position: self.position,
      bom_pending: self.bom_pending,
      open: self.strings.open.clone(),
      diagnostics_len: self.diagnostics.len(),
    }
  }

  pub fn rewind(&mut self, checkpoint: LexerCheckpoint) {
    self.position = checkpoint.position;
    self.bom_pending = checkpoint.bom_pending;
    self.strings.open = checkpoint.open;
    self.diagnostics.truncate(checkpoint.diagnostics_len);
  }

  pub fn finish(self) -> Vec<ParseDiagnostic> {
    self.diagnostics
  }

  /// Scans the next token (trivia included) in `context`.
  pub fn next_token(&mut self, context: LexContext) -> Token {
    if self.bom_pending {
      self.bom_pending = false;
      self.position = 3;
      return Token {
        kind: UNICODE_BOM,
        range: text_range(0, 3),
      };
    }
    if self.position >= self.source.len() {
      self.strings.line_break(&mut self.diagnostics, true);
      return Token {
        kind: EOF,
        range: text_range(self.source.len(), self.source.len()),
      };
    }
    match context {
      LexContext::JsxChild => {
        let first = self.source[self.position ..]
          .chars()
          .next()
          .unwrap_or_default();
        if first != '<' && first != '{' {
          return self.jsx_text();
        }
      },
      LexContext::JsxAttributeValue =>
        if self.source[self.position ..].starts_with('"') {
          return self.jsx_string();
        },
      LexContext::Regular => {},
    }
    self.regular_token()
  }

  /// A run of JSX child text up to the next `<` or `{` (or the end of the
  /// file). Everything else, newlines and quotes included, is text.
  fn jsx_text(&mut self) -> Token {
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
  fn jsx_string(&mut self) -> Token {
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

  /// One ordinary togi token, as before JSX existed.
  fn regular_token(&mut self) -> Token {
    let position = self.position;
    let mut lex = RawToken::lexer_with_extras(&self.source[position ..], Extras {
      offset: position,
      diagnostics: Vec::new(),
    });
    let Some(raw) = lex.next() else {
      // `logos` yields nothing only on an empty slice; stay total and move on.
      let character = self.source[position ..].chars().next().unwrap_or_default();
      let end = position + character.len_utf8().max(1);
      // `@` gets no lexer diagnostic: the parser reports it as the
      // attribute habit (`#[test]`), which is the single intended message.
      if character != '@' {
        self.diagnostics.push(ParseDiagnostic::new(
          format!("unexpected character `{character}`"),
          text_range(position, end),
        ));
      }
      self.position = end;
      return Token {
        kind: ERROR_TOKEN,
        range: text_range(position, end),
      };
    };
    let start = position + lex.span().start;
    let after = position + lex.span().end;
    let (kind, end) = match raw {
      // Exactly `r` followed by `'`/`#`…`'`/`'''` is a raw string; a longer
      // identifier (`bar'x'`) lexes as the identifier it always was.
      Ok(RawToken::Ident) if lex.slice() == "r" =>
        Strings::raw_quote(self.source, start, after, &mut self.diagnostics)
          .unwrap_or((IDENT, after)),
      Ok(RawToken::Ident) => (
        TogiSyntaxKind::from_keyword(lex.slice()).unwrap_or(IDENT),
        after,
      ),
      Ok(RawToken::Quote) if self.source[start ..].starts_with("'''") => self
        .strings
        .multiline_quote(self.source, start, start + 3, &mut self.diagnostics),
      Ok(RawToken::Quote) => self
        .strings
        .quote(self.source, start, after, &mut self.diagnostics),
      Ok(RawToken::Backtick) =>
        self
          .strings
          .backtick_quote(self.source, start, after, &mut self.diagnostics),
      Ok(RawToken::DoubleQuote) =>
        Strings::double_quoted(self.source, start, after, &mut self.diagnostics),
      Ok(RawToken::LCurly) => {
        self.strings.open_brace();
        (L_CURLY, after)
      },
      Ok(RawToken::RCurly) => self
        .strings
        .close_brace(self.source, after, &mut self.diagnostics),
      Ok(RawToken::Newline) => {
        self.strings.line_break(&mut self.diagnostics, false);
        (NEWLINE, after)
      },
      Ok(raw) => (kind_of(raw), after),
      Err(()) => {
        let character = lex.slice().chars().next().unwrap_or_default();
        if character != '@' {
          self.diagnostics.push(ParseDiagnostic::new(
            format!("unexpected character `{character}`"),
            text_range(start, after),
          ));
        }
        (ERROR_TOKEN, after)
      },
    };
    self.diagnostics.append(&mut lex.extras.diagnostics);
    // A zero-width token would stall every caller; widen it to one character.
    let end = if end > start {
      end
    } else {
      let character = self.source[start ..].chars().next().unwrap_or_default();
      start + character.len_utf8().max(1)
    };
    self.position = end;
    Token {
      kind,
      range: text_range(start, end),
    }
  }
}

/// Extends a JSX name end over dashed segments: from `end` (just past an
/// identifier or keyword), while `-` is directly followed by an identifier
/// segment, consume both. `data-id` is one name; a trailing `-` is not
/// consumed, so `<my->` still reports the stray `-`. Segments use the same
/// identifier rule as every other token.
pub fn dashed_name_end(source: &str, mut end: usize) -> usize {
  while let Some(rest) = source[end ..].strip_prefix('-') {
    let mut lex = RawToken::lexer(rest);
    match lex.next() {
      Some(Ok(RawToken::Ident)) if lex.span().end > lex.span().start => {
        end += 1 + lex.span().end;
      },
      _ => break,
    }
  }
  end
}

/// Lexes the whole source in regular mode. The last token is always an empty
/// `EOF`. The token source uses the step-by-step [`Lexer`] instead; this
/// wrapper remains for tests.
#[cfg(test)]
pub fn tokenize(source: &str) -> (Vec<Token>, Vec<ParseDiagnostic>) {
  let mut lexer = Lexer::new(source);
  let mut tokens = Vec::new();
  loop {
    let token = lexer.next_token(LexContext::Regular);
    let is_eof = token.kind == EOF;
    tokens.push(token);
    if is_eof {
      break;
    }
  }
  let mut diagnostics = lexer.finish();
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
    assert_eq!(kinds("...."), [DOT3, DOT, EOF]);
  }

  #[test]
  fn unicode_identifiers_and_dollar_follow_javascript() {
    assert_eq!(kinds("$el café_1"), [IDENT, WHITESPACE, IDENT, EOF]);
  }

  #[test]
  fn unknown_characters_become_error_tokens() {
    let (tokens, diagnostics) = tokenize("a ~ b");
    assert_eq!(tokens[2].kind, ERROR_TOKEN);
    assert_eq!(diagnostics.len(), 1);
    // `@` is an error token too, but silent here: the parser reports it as
    // the `#[…]` attribute habit, its single intended diagnostic.
    let (tokens, diagnostics) = tokenize("a @ b");
    assert_eq!(tokens[2].kind, ERROR_TOKEN);
    assert!(diagnostics.is_empty());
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
  fn unicode_escapes_are_not_interpolations() {
    // `\u{41}` is one string literal, never a `\u` plus an interpolation.
    assert_eq!(kinds(r"'\u{41}'"), [TOGI_STRING_LITERAL, EOF]);
    assert_eq!(kinds(r"'a\u{1F600}b{x}c'"), [
      TOGI_STRING_HEAD,
      IDENT,
      TOGI_STRING_TAIL,
      EOF
    ]);
  }

  #[test]
  fn unknown_escapes_are_errors() {
    for source in [r"'\d'", r"'\q'", r"'a{x}\d'"] {
      let (_, diagnostics) = tokenize(source);
      assert_eq!(diagnostics.len(), 1, "{source}");
      assert!(
        format!("{:?}", diagnostics[0].message).contains("unknown escape"),
        "{source}: {}",
        diagnostics[0].message
      );
    }
    for source in [r"'\n\t\'\\\{A'", r"'\x41'", r"'A'", r#"'\r\0\"\}\b\f\v'"#] {
      let (_, diagnostics) = tokenize(source);
      assert!(diagnostics.is_empty(), "{source}: {diagnostics:?}");
    }
    let (_, diagnostics) = tokenize(r"'\u{110000}'");
    assert_eq!(
      diagnostics.len(),
      1,
      "an out-of-range code point is an error"
    );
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
  fn foreign_strings_scan_like_togi_strings() {
    // A double-quoted string is one token, braces and quotes inside included
    // only as escapes dictate; a backtick template splits at `${…}` exactly
    // like a togi string splits at `{…}`, and a plain backtick string is one
    // token. The parser tells them apart by their opening character.
    assert_eq!(kinds(r#""a {not} \"b\"""#), [TOGI_STRING_LITERAL, EOF]);
    assert_eq!(kinds("`a${x}b`"), [
      TOGI_STRING_HEAD,
      IDENT,
      TOGI_STRING_TAIL,
      EOF
    ]);
    assert_eq!(kinds("`plain`"), [TOGI_STRING_LITERAL, EOF]);
    assert_eq!(kinds(r"`a\${x}b`"), [TOGI_STRING_LITERAL, EOF]);
    let (_, diagnostics) = tokenize("`open\nfn");
    assert_eq!(diagnostics.len(), 1);
    let (_, diagnostics) = tokenize("\"open\nfn");
    assert_eq!(diagnostics.len(), 1);
  }

  #[test]
  fn raw_strings_are_one_token_without_interpolation() {
    assert_eq!(kinds(r"r'\d{2,3} \n {x}'"), [TOGI_RAW_STRING_LITERAL, EOF]);
    assert_eq!(kinds(r"r#'it's'#"), [TOGI_RAW_STRING_LITERAL, EOF]);
    assert_eq!(kinds(r"r##'a '# b'##"), [TOGI_RAW_STRING_LITERAL, EOF]);
    assert_eq!(kinds("r''"), [TOGI_RAW_STRING_LITERAL, EOF]);
    let (_, diagnostics) = tokenize("r'open\nfn");
    assert_eq!(diagnostics.len(), 1);
    // Only exactly `r` starts a raw string: a longer identifier followed by
    // a quote keeps lexing as the identifier and the string it always was.
    assert_eq!(kinds("bar'x'"), [IDENT, TOGI_STRING_LITERAL, EOF]);
    assert_eq!(kinds("r 'x'"), [
      IDENT,
      WHITESPACE,
      TOGI_STRING_LITERAL,
      EOF
    ]);
  }

  #[test]
  fn multiline_strings_span_lines() {
    assert_eq!(kinds("'''\n  a {x} b\n  '''"), [
      TOGI_MULTILINE_STRING_HEAD,
      IDENT,
      TOGI_MULTILINE_STRING_TAIL,
      EOF
    ]);
    assert_eq!(kinds("'''\n  plain\n  '''"), [
      TOGI_MULTILINE_STRING_LITERAL,
      EOF
    ]);
    assert_eq!(kinds("r'''\n  {raw}\n  '''"), [
      TOGI_RAW_MULTILINE_STRING_LITERAL,
      EOF
    ]);
    assert_eq!(kinds("''''''"), [TOGI_MULTILINE_STRING_LITERAL, EOF]);
    // An interpolation expression may itself span lines in a multi-line
    // string (its line breaks are inside the interpolation, not the text).
    let (_, diagnostics) = tokenize("'''\n  {f(\n    1)}\n  '''");
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    let (_, diagnostics) = tokenize("'''\n  open\nfn");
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

  #[test]
  fn jsx_contexts_shape_tokens() {
    use super::{LexContext, Lexer};

    let mut lexer = Lexer::new("<div>hi {x}</div>");
    let mut kinds = Vec::new();
    // `<div>` in regular mode, then children until the closing tag's `>`.
    for context in [
      LexContext::Regular,
      LexContext::Regular,
      LexContext::Regular,
      LexContext::JsxChild,
      LexContext::JsxChild,
      LexContext::Regular,
      LexContext::Regular,
      LexContext::JsxChild,
      LexContext::Regular,
    ] {
      kinds.push(lexer.next_token(context).kind);
    }
    assert_eq!(kinds, [
      L_ANGLE,
      IDENT,
      R_ANGLE,
      JSX_TEXT_LITERAL,
      L_CURLY,
      IDENT,
      R_CURLY,
      L_ANGLE,
      SLASH
    ]);

    let mut lexer = Lexer::new("\"a\nb\" 'c{d}e'");
    assert_eq!(
      lexer.next_token(LexContext::JsxAttributeValue).kind,
      JSX_STRING_LITERAL
    );
    assert_eq!(
      lexer.next_token(LexContext::JsxAttributeValue).kind,
      WHITESPACE
    );
    assert_eq!(
      lexer.next_token(LexContext::JsxAttributeValue).kind,
      TOGI_STRING_HEAD
    );
  }

  #[test]
  fn dashed_names_extend_over_segments() {
    use super::dashed_name_end;

    assert_eq!(dashed_name_end("data-id-x", 4), 9);
    assert_eq!(dashed_name_end("my-", 2), 2);
    assert_eq!(dashed_name_end("my-x:y", 2), 4);
    assert_eq!(dashed_name_end("plain", 5), 5);
  }
}
