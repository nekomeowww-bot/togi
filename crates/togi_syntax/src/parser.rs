//! The `biome_parser` parser for togi: parser state plus the token source.

use biome_parser::{
  ParserContext,
  diagnostic::ParseDiagnostic,
  event::Event,
  prelude::*,
  token_source::Trivia,
};
use biome_rowan::TextRange;

use crate::{
  FileKind,
  TogiSyntaxKind,
  diagnostics::Fix,
  lexer::LexContext,
  token_source::TogiTokenSource,
};

pub struct TogiParser<'source> {
  context: ParserContext<TogiSyntaxKind>,
  source: TogiTokenSource<'source>,
  file_kind: FileKind,
  /// Whether a line break ends the current statement (ADR-0008): yes in blocks
  /// and at the top level, no inside `()`, `[]` and record braces.
  newlines_significant: Vec<bool>,
  /// How many `<...>` type arguments enclose the current position, so an
  /// expression there (a refinement predicate) can tell a closing `>` from a
  /// `>` operator.
  type_argument_depth: usize,
  /// Stack of whether a type there is a pipe-closure parameter annotation
  /// (`|x: Int| …`): inside one, a `|` closes the parameter list rather than
  /// starting the next member of a union type.
  pipe_parameters: Vec<bool>,
  /// How many `unsafe { … }` blocks enclose the current position, so an
  /// `as` cast there parses instead of getting the habit diagnostic
  /// (ADR-0004).
  unsafe_depth: usize,
  /// How many call-argument lists enclose the current position, so an
  /// `as` cast there parses (as a cast expression) instead of getting
  /// the habit diagnostic: whether the callee is an extern (JS) call
  /// is only known at type inference, which gates the cast there
  /// (ADR-0004).
  call_argument_depth: usize,
  /// Stack of whether a bare struct literal is banned at the current
  /// position: header expressions of `if`/`while`/`for`/`match`/`handle`
  /// (ADR-0008), reset inside brackets where the `{` cannot clash with
  /// the body block that follows.
  struct_literals_banned: Vec<bool>,
  /// How many delimited-list elements enclose the current position, so
  /// an effect row there (`fn(T) -> U with e, value: T`) treats a
  /// following comma as the list separator, not the effect-comma
  /// habit (ADR-0007).
  delimited_depth: usize,
  /// Machine-applicable fixes for diagnostics, keyed by the diagnostic's span:
  /// `biome_parser` diagnostics carry hints but no edits, so fixes travel
  /// alongside and [`crate::SyntaxDiagnostic`] picks them up by span.
  fixes: Vec<(TextRange, Fix)>,
}

impl<'source> TogiParser<'source> {
  pub fn new(source: &'source str, file_kind: FileKind) -> Self {
    Self {
      context: ParserContext::default(),
      source: TogiTokenSource::new(source),
      file_kind,
      newlines_significant: vec![true],
      type_argument_depth: 0,
      pipe_parameters: vec![false],
      struct_literals_banned: vec![false],
      unsafe_depth: 0,
      call_argument_depth: 0,
      delimited_depth: 0,
      fixes: Vec::new(),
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

  /// Whether the current position is inside `<...>` type arguments.
  pub const fn in_type_arguments(&self) -> bool {
    self.type_argument_depth > 0
  }

  /// Whether a type here is a pipe-closure parameter annotation.
  pub fn in_pipe_parameters(&self) -> bool {
    self.pipe_parameters.last().copied().unwrap_or(false)
  }

  /// Runs `parse` with the pipe-parameter setting replaced, restoring the
  /// previous setting afterwards.
  pub fn with_pipe_parameters<T>(&mut self, value: bool, parse: impl FnOnce(&mut Self) -> T) -> T {
    self.pipe_parameters.push(value);
    let result = parse(self);
    self.pipe_parameters.pop();
    result
  }

  /// Runs `parse` with the type-argument depth raised by one.
  pub fn with_type_arguments<T>(&mut self, parse: impl FnOnce(&mut Self) -> T) -> T {
    self.type_argument_depth += 1;
    let result = parse(self);
    self.type_argument_depth -= 1;
    result
  }

  /// Whether the current position is inside an `unsafe { … }` block.
  pub const fn in_unsafe(&self) -> bool {
    self.unsafe_depth > 0
  }

  /// Runs `parse` with the unsafe depth raised by one.
  pub fn with_unsafe<T>(&mut self, parse: impl FnOnce(&mut Self) -> T) -> T {
    self.unsafe_depth += 1;
    let result = parse(self);
    self.unsafe_depth -= 1;
    result
  }

  /// Whether the current position is inside call arguments.
  pub const fn in_call_arguments(&self) -> bool {
    self.call_argument_depth > 0
  }

  /// Runs `parse` with the call-argument depth raised by one.
  pub fn with_call_arguments<T>(&mut self, parse: impl FnOnce(&mut Self) -> T) -> T {
    self.call_argument_depth += 1;
    let result = parse(self);
    self.call_argument_depth -= 1;
    result
  }

  /// Whether a bare struct literal is banned at the current position
  /// (an `if`/`while`/`for`/`match`/`handle` header expression).
  pub fn struct_literal_banned(&self) -> bool {
    self.struct_literals_banned.last().copied().unwrap_or(false)
  }

  /// Runs `parse` with bare struct literals banned or allowed,
  /// restoring the previous setting afterwards.
  pub fn with_struct_literals_banned<T>(
    &mut self,
    banned: bool,
    parse: impl FnOnce(&mut Self) -> T,
  ) -> T {
    self.struct_literals_banned.push(banned);
    let result = parse(self);
    self.struct_literals_banned.pop();
    result
  }

  /// Whether the current position is inside a delimited-list element.
  pub const fn in_delimited_list(&self) -> bool {
    self.delimited_depth > 0
  }

  /// Runs `parse` with the delimited-list depth raised by one.
  pub fn with_delimited_element<T>(&mut self, parse: impl FnOnce(&mut Self) -> T) -> T {
    self.delimited_depth += 1;
    let result = parse(self);
    self.delimited_depth -= 1;
    result
  }

  /// Attaches a machine-applicable fix to the diagnostic at `diagnostic`.
  pub fn add_fix(&mut self, diagnostic: TextRange, fix: Fix) {
    self.fixes.push((diagnostic, fix));
  }

  /// How many parser diagnostics exist now, for rewinding to this point with
  /// [`TogiParser::truncate_diagnostics`] (a failed interpolation replaces
  /// the errors inside it with one diagnostic at its `{`).
  pub fn diagnostics_len(&self) -> usize {
    self.context.diagnostics().len()
  }

  /// Drops parser diagnostics and fixes added after the given lengths, both
  /// taken from [`TogiParser::diagnostics_len`] and [`TogiParser::fixes_len`].
  pub fn truncate_diagnostics(&mut self, diagnostics_len: usize, fixes_len: usize) {
    self.context_mut().truncate_diagnostics(diagnostics_len);
    self.fixes.truncate(fixes_len);
  }

  /// How many fixes exist now (see [`TogiParser::truncate_diagnostics`]).
  pub const fn fixes_len(&self) -> usize {
    self.fixes.len()
  }

  /// Whether JSX is allowed (`.tgx` only).
  pub const fn file_kind(&self) -> FileKind {
    self.file_kind
  }

  /// The kind of the `n`th non-trivia token from the current one.
  pub fn lookahead(&mut self, n: usize) -> TogiSyntaxKind {
    self.source.nth(n)
  }

  /// The kind of the `n`th non-trivia token from the current one, with
  /// whether a line break precedes it (see
  /// [`crate::token_source::TogiTokenSource::nth_with_line_break`]).
  pub fn lookahead_with_line_break(&mut self, n: usize) -> (TogiSyntaxKind, bool) {
    self.source.nth_with_line_break(n)
  }

  /// Re-lexes the current token as a dashed JSX name (`data-id`).
  pub fn re_lex_jsx_ident(&mut self) -> TogiSyntaxKind {
    self.source.re_lex_jsx_ident()
  }

  /// Re-lexes the current token in a new lexing context (JSX child text over
  /// a regularly-lexed word, during opening-tag recovery).
  pub fn re_lex_in_context(&mut self, context: LexContext) -> TogiSyntaxKind {
    self.source.re_lex_in_context(context)
  }

  /// Re-lexes the current `/` token as one regular-expression token (the
  /// operand-position habit in `grammar::expression`), returning its range.
  /// `None` when no closing `/` ends the token on the same line.
  pub fn re_lex_regex(&mut self) -> Option<TextRange> {
    self.source.re_lex_regex()
  }

  // (Cascade suppression happens after the tree is built, in
  // `crate::parse`.)
  pub fn finish(self) -> Finished {
    let (trivia, lexer_diagnostics) = self.source.finish();
    let (events, parse_diagnostics) = self.context.finish();
    Finished {
      events,
      diagnostics: merge_diagnostics(lexer_diagnostics, parse_diagnostics),
      trivia,
      fixes: self.fixes,
    }
  }
}

/// Merges lexer and parser diagnostics in source order. At the same start
/// the parser diagnostic wins (it is the more specific habit message; the
/// lexer one is the raw unexpected-character report it replaces), keeping
/// one diagnostic per mistake.
fn merge_diagnostics(
  lexer: Vec<ParseDiagnostic>,
  parse: Vec<ParseDiagnostic>,
) -> Vec<ParseDiagnostic> {
  let parse_starts: Vec<_> = parse.iter().filter_map(ParseDiagnostic::span).collect();
  let mut merged: Vec<ParseDiagnostic> = lexer
    .into_iter()
    .filter(|d| {
      d.span()
        .is_none_or(|span| !parse_starts.iter().any(|s| s.start() == span.start()))
    })
    .collect();
  merged.extend(parse);
  merged.sort_by_key(|d| d.span().map_or(u32::MAX, |s| u32::from(s.start())));
  merged
}

/// What a finished parse hands to the tree sink.
pub struct Finished {
  pub events: Vec<Event<TogiSyntaxKind>>,
  pub diagnostics: Vec<ParseDiagnostic>,
  pub trivia: Vec<Trivia>,
  pub fixes: Vec<(TextRange, Fix)>,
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
