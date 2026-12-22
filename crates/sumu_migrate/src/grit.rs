//! A focused GritQL rewrite engine over `togi_syntax`'s lossless token stream.
//!
//! A `.grit` file holds one or more clauses, optionally followed by
//! `where { ... }` constraints and `or { ... }` alternation clauses.
//! A clause either rewrites (`` `pattern` => `replacement` ``) or registers
//! a diagnostic instead of rewriting: `` `pattern` => `register_diagnostic("message")` ``
//! (the replacement may also be written bare, without backticks). Diagnostic
//! messages interpolate `$name` captures from the match (`$$` is a literal
//! `$`). Patterns and
//! replacements are tokenized like togi/JS code: `$name` matches one balanced
//! expression (never crossing a top-level comma, assignment, or
//! unmatched closer, nor a depth-0 line break that ends a statement),
//! `$...name` matches zero or more comma-separated items, and a repeated
//! `$name` must capture equal token text. Matching runs over significant
//! CST tokens only, so comments are skipped and string literals are single
//! opaque tokens that can never match partially. Files with parse errors
//! are never rewritten.

use std::collections::BTreeMap;

use togi_syntax::{
  FileKind,
  TextRange,
  TextSize,
  TogiSyntaxElement,
  TogiSyntaxKind,
  TogiSyntaxNode,
};

use super::{MigrationResult, edit::finish};

/// One `GritQL` rewrite clause: a pattern, its replacement, and any `where`
/// constraints that must hold for the captures.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GritClause {
  /// The pattern source (backticks removed).
  pub pattern: String,
  /// The replacement source (backticks removed).
  pub replacement: String,
  /// `where` constraints on captures.
  pub constraints: Vec<GritConstraint>,
  /// The diagnostic message template when this clause registers a
  /// diagnostic (`register_diagnostic("...")`) instead of rewriting.
  /// `$name` placeholders interpolate captures in [`GritRule::diagnose`].
  pub diagnostic: Option<String>,
  pattern_tokens: Vec<CodeTok>,
  replacement_tokens: Vec<CodeTok>,
}

/// One diagnostic registered by a `register_diagnostic` clause match:
/// the interpolated message and the matched token range.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GritDiagnostic {
  /// The message with `$name` captures substituted.
  pub message: String,
  /// The source range the pattern matched.
  pub range: TextRange,
}

/// A simple `where` constraint: `$name <op> operand`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GritConstraint {
  /// The capture name (without `$`).
  pub variable: String,
  /// The comparison operator.
  pub op: GritConstraintOp,
  /// The operand text (surrounding quotes/backticks stripped).
  pub operand: String,
}

/// The operator of a [`GritConstraint`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GritConstraintOp {
  /// `$x == operand` (also `$x = operand`).
  Equal,
  /// `$x != operand`.
  NotEqual,
  /// `$x <: operand`: plain-text `regex`-style containment honoring an
  /// optional leading `^` (start anchor) and trailing `$` (end anchor):
  /// `^keep$` is exact equality, `^keep` is a prefix, `keep$` is a suffix,
  /// and unanchored `keep` is a substring.
  Contains,
}

/// A parsed `.grit` rule: one or more alternative clauses, tried in order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GritRule {
  clauses: Vec<GritClause>,
}

impl GritRule {
  /// The clauses of this rule, in source order.
  #[must_use]
  pub fn clauses(&self) -> &[GritClause] {
    &self.clauses
  }

  /// Applies this rule to `source`, preserving all text outside matched
  /// ranges. Returns an unchanged result for sources with parse errors.
  #[must_use]
  pub fn apply(&self, source: &str, kind: FileKind) -> MigrationResult {
    let Some(tokens) = significant_tokens(source, kind) else {
      return unchanged(source);
    };
    let mut edits = Vec::new();
    for clause in &self.clauses {
      if clause.diagnostic.is_some() {
        continue;
      }
      let mut cursor = 0usize;
      while cursor < tokens.len() {
        let mut captures = BTreeMap::new();
        let matched = match_seq(
          &clause.pattern_tokens,
          0,
          &tokens,
          cursor,
          source,
          &mut captures,
        );
        if let Some(end) = matched
          && end > cursor
          && constraints_ok(&clause.constraints, &captures)
        {
          // Bottom-up: rewrite inside captured sub-expressions first, so a
          // nested match (e.g. the inner `wrap(..)` in `wrap(wrap(42))`) is
          // rewritten before being spliced into this replacement. The
          // rendered outer node is never re-scanned, so a swap rule still
          // terminates in a single pass.
          let captures = self.rewrite_captures(captures, &tokens, source, end - cursor, 0);
          let rendered = render(&clause.replacement_tokens, &captures);
          let replacement = preserve_leftover_comments(
            rendered,
            source,
            tokens[cursor].start,
            tokens[end - 1].end,
            &captures,
          );
          edits.push(super::edit::Edit {
            start: tokens[cursor].start,
            end: tokens[end - 1].end,
            replacement,
          });
          cursor = end;
        } else {
          cursor += 1;
        }
      }
    }
    finish(source, edits)
  }

  /// Registers diagnostics for every match of the rule's
  /// `register_diagnostic` clauses, in source order. Rewrite clauses
  /// are ignored; a source with parse errors yields none. `$name` in a
  /// message template substitutes the capture's core text.
  #[must_use]
  pub fn diagnose(&self, source: &str, kind: FileKind) -> Vec<GritDiagnostic> {
    let Some(tokens) = significant_tokens(source, kind) else {
      return Vec::new();
    };
    let mut diagnostics = Vec::new();
    for clause in &self.clauses {
      let Some(template) = &clause.diagnostic else {
        continue;
      };
      let mut cursor = 0usize;
      while cursor < tokens.len() {
        let mut captures = BTreeMap::new();
        let matched = match_seq(
          &clause.pattern_tokens,
          0,
          &tokens,
          cursor,
          source,
          &mut captures,
        );
        if let Some(end) = matched
          && end > cursor
          && constraints_ok(&clause.constraints, &captures)
        {
          diagnostics.push(GritDiagnostic {
            message: interpolate(template, &captures),
            range: TextRange::new(
              TextSize::from(u32::try_from(tokens[cursor].start).unwrap_or(u32::MAX)),
              TextSize::from(u32::try_from(tokens[end - 1].end).unwrap_or(u32::MAX)),
            ),
          });
          cursor = end;
        } else {
          cursor += 1;
        }
      }
    }
    diagnostics
  }

  /// Rewrites the inside of every capture in place (bottom-up): each
  /// captured token range is rewritten with this rule's clauses before the
  /// capture is spliced into a replacement. Only strictly shrinking
  /// captures are recursed into, and `depth` is capped at
  /// [`MAX_REWRITE_DEPTH`]. Comment-bearing gaps around a capture's core
  /// survive as the prefix/suffix of its rewritten `raw`.
  fn rewrite_captures(
    &self,
    mut captures: BTreeMap<String, Capture>,
    tokens: &[SigTok],
    source: &str,
    matched_len: usize,
    depth: usize,
  ) -> BTreeMap<String, Capture> {
    if depth >= MAX_REWRITE_DEPTH {
      return captures;
    }
    for capture in captures.values_mut() {
      if capture.texts.is_empty() || capture.texts.len() >= matched_len {
        continue;
      }
      let rewritten = self.rewrite_range(tokens, source, capture.tok_start, capture.tok_end, depth);
      let prefix = &source[capture.raw_start .. capture.core_start];
      let suffix = &source[capture.core_end .. capture.raw_end];
      capture.raw = format!("{prefix}{rewritten}{suffix}");
      capture.core.clone_from(&rewritten);
    }
    captures
  }

  /// Rewrites the token range `tok_start..tok_end` and returns the text for
  /// `tokens[tok_start].start..tokens[tok_end - 1].end`, preserving all
  /// source between matches verbatim. Clauses are tried in source order at
  /// each position; a match's captures are themselves rewritten (at
  /// `depth + 1`) before rendering, and the rendered text is not re-scanned.
  fn rewrite_range(
    &self,
    tokens: &[SigTok],
    source: &str,
    tok_start: usize,
    tok_end: usize,
    depth: usize,
  ) -> String {
    if tok_start >= tok_end {
      return String::new();
    }
    let slice_start = tokens[tok_start].start;
    let slice_end = tokens[tok_end - 1].end;
    if depth >= MAX_REWRITE_DEPTH {
      return source[slice_start .. slice_end].to_owned();
    }
    let mut out = String::new();
    let mut cursor = tok_start;
    let mut byte_cursor = slice_start;
    while cursor < tok_end {
      let mut found = None;
      for clause in &self.clauses {
        if clause.diagnostic.is_some() {
          continue;
        }
        let mut captures = BTreeMap::new();
        if let Some(end) = match_seq(
          &clause.pattern_tokens,
          0,
          tokens,
          cursor,
          source,
          &mut captures,
        ) && end > cursor
          && end <= tok_end
          && constraints_ok(&clause.constraints, &captures)
        {
          found = Some((clause, end, captures));
          break;
        }
      }
      if let Some((clause, end, captures)) = found {
        out.push_str(&source[byte_cursor .. tokens[cursor].start]);
        let captures = self.rewrite_captures(captures, tokens, source, end - cursor, depth + 1);
        let rendered = render(&clause.replacement_tokens, &captures);
        let replacement = preserve_leftover_comments(
          rendered,
          source,
          tokens[cursor].start,
          tokens[end - 1].end,
          &captures,
        );
        out.push_str(&replacement);
        byte_cursor = tokens[end - 1].end;
        cursor = end;
      } else {
        cursor += 1;
      }
    }
    out.push_str(&source[byte_cursor .. slice_end]);
    out
  }
}

const MAX_REWRITE_DEPTH: usize = 64;

/// Parses a `.grit` rule file's contents.
///
/// # Errors
/// Returns a message when the text is not a well-formed `GritQL` rule.
pub fn parse_grit_rule(source: &str) -> Result<GritRule, String> {
  let mut parser = GritParser {
    chars: source.chars().collect(),
    pos: 0,
  };
  let mut clauses = Vec::new();
  loop {
    parser.skip_separators();
    if parser.at_end() {
      break;
    }
    clauses.extend(parser.parse_clause()?);
  }
  if clauses.is_empty() {
    return Err("empty grit rule: no `pattern` => `replacement` clause found".to_owned());
  }
  for clause in &clauses {
    if clause.pattern_tokens.is_empty() {
      return Err("grit pattern must not be empty".to_owned());
    }
  }
  Ok(GritRule { clauses })
}

/// Applies `rule` to `source`; see [`GritRule::apply`].
#[must_use]
pub fn apply_grit_rule(rule: &GritRule, source: &str, kind: FileKind) -> MigrationResult {
  rule.apply(source, kind)
}

fn unchanged(source: &str) -> MigrationResult {
  MigrationResult {
    changed: false,
    output: source.to_owned(),
    edits: 0,
  }
}

// Code tokenization (patterns and replacements share it)

#[derive(Debug, Clone, PartialEq, Eq)]
enum CodeTokKind {
  Literal,
  Meta(String),
  SpreadMeta(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct CodeTok {
  kind: CodeTokKind,
  text: String,
  ws_before: bool,
}

fn push_token(tokens: &mut Vec<CodeTok>, kind: CodeTokKind, text: String, ws_before: bool) {
  tokens.push(CodeTok {
    kind,
    text,
    ws_before,
  });
}

fn quoted_end(chars: &[char], mut i: usize, quote: char) -> usize {
  i += 1;
  while i < chars.len() {
    if chars[i] == '\\' {
      i = (i + 2).min(chars.len());
      continue;
    }
    let done = chars[i] == quote;
    i += 1;
    if done {
      break;
    }
  }
  i
}

fn tokenize_code(text: &str) -> Vec<CodeTok> {
  let chars: Vec<char> = text.chars().collect();
  let mut tokens = Vec::new();
  let mut i = 0usize;
  let mut ws_before = false;
  while i < chars.len() {
    let ch = chars[i];
    if ch.is_whitespace() {
      ws_before = true;
      i += 1;
      continue;
    }
    if ch == '\'' || ch == '"' || ch == '`' {
      let start = i;
      i = quoted_end(&chars, i, ch);
      push_token(
        &mut tokens,
        CodeTokKind::Literal,
        chars[start .. i].iter().collect(),
        ws_before,
      );
    } else if ch == '$' && chars.get(i + 1 .. i + 4) == Some(&['.', '.', '.'][..]) {
      i += 4;
      let start = i;
      while i < chars.len() && (chars[i].is_alphanumeric() || chars[i] == '_') {
        i += 1;
      }
      push_token(
        &mut tokens,
        CodeTokKind::SpreadMeta(chars[start .. i].iter().collect()),
        String::new(),
        ws_before,
      );
    } else if ch == '$' {
      i += 1;
      let start = i;
      while i < chars.len() && (chars[i].is_alphanumeric() || chars[i] == '_') {
        i += 1;
      }
      push_token(
        &mut tokens,
        CodeTokKind::Meta(chars[start .. i].iter().collect()),
        String::new(),
        ws_before,
      );
    } else if ch.is_ascii_digit() {
      let start = i;
      while i < chars.len() && (chars[i].is_ascii_digit() || chars[i] == '_') {
        i += 1;
      }
      if i + 1 < chars.len() && chars[i] == '.' && chars[i + 1].is_ascii_digit() {
        i += 1;
        while i < chars.len() && chars[i].is_ascii_digit() {
          i += 1;
        }
      }
      push_token(
        &mut tokens,
        CodeTokKind::Literal,
        chars[start .. i].iter().collect(),
        ws_before,
      );
    } else if ch.is_alphabetic() || ch == '_' {
      let start = i;
      while i < chars.len() && (chars[i].is_alphanumeric() || chars[i] == '_') {
        i += 1;
      }
      push_token(
        &mut tokens,
        CodeTokKind::Literal,
        chars[start .. i].iter().collect(),
        ws_before,
      );
    } else {
      const MULTI: &[&str] = &[
        "...", "..=", "===", "!==", "=>", "->", "==", "!=", "<=", ">=", "&&", "||", "++", "--",
        "+=", "-=", "*=", "/=", "%=", "**", "|>", "?.", "::", "..", ">>=", "<<=", ">>", "<<", "??",
        "&=", "|=", "^=",
      ];
      let rest: String = chars[i ..].iter().take(3).collect();
      let op = MULTI.iter().find(|candidate| rest.starts_with(**candidate));
      if let Some(candidate) = op {
        i += candidate.chars().count();
        push_token(
          &mut tokens,
          CodeTokKind::Literal,
          (*candidate).to_owned(),
          ws_before,
        );
      } else {
        push_token(&mut tokens, CodeTokKind::Literal, ch.to_string(), ws_before);
        i += 1;
      }
    }
    ws_before = false;
  }
  tokens
}

// Target token stream

/// A token's role in a JSX tag, derived from its parent syntax node:
/// `Open` marks the first token of a `TOGI_JSX_OPENING_ELEMENT` (or opening
/// fragment), `CloseStart` the first token of a `TOGI_JSX_CLOSING_ELEMENT`
/// (or closing fragment), and `CloseEnd` its last token. Self-closing
/// elements are balanced within themselves and carry no role. Because the
/// role comes from the syntax tree rather than token text, an ordinary
/// `<`/`>` comparison or generic angle bracket can never be mistaken for
/// a JSX tag.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum JsxRole {
  None,
  Open,
  CloseStart,
  CloseEnd,
}

#[derive(Debug, Clone)]
struct SigTok {
  kind: TogiSyntaxKind,
  text: String,
  start: usize,
  end: usize,
  jsx_role: JsxRole,
  /// Whether a line break sits in the trivia before this token
  /// (since the previous significant token): in togi a line break at
  /// expression depth 0 ends the statement, so a capture must not
  /// grow across one (`bar`⏎`(foo)` is two statements, not a call).
  newline_before: bool,
}

fn significant_tokens(source: &str, kind: FileKind) -> Option<Vec<SigTok>> {
  let parsed = togi_syntax::parse(source, kind);
  if parsed.has_errors() {
    return None;
  }
  let mut tokens = Vec::new();
  let mut pending: Option<JsxRole> = None;
  collect_significant_tokens(source, &parsed.syntax(), &mut tokens, &mut pending);
  Some(tokens)
}

/// Depth-first walk collecting significant tokens in source order, marking
/// each token's [`JsxRole`] from the JSX syntax node it belongs to (the
/// flat token list alone cannot distinguish `<Tag>` from a `<` comparison).
/// `pending` is the role the next significant token should carry (set on
/// entering a JSX opening/closing node, whose first token is its `<`).
fn collect_significant_tokens(
  source: &str,
  node: &TogiSyntaxNode,
  tokens: &mut Vec<SigTok>,
  pending: &mut Option<JsxRole>,
) {
  let kind = node.kind();
  let is_jsx_open = matches!(
    kind,
    TogiSyntaxKind::TOGI_JSX_OPENING_ELEMENT | TogiSyntaxKind::TOGI_JSX_OPENING_FRAGMENT
  );
  let is_jsx_close = matches!(
    kind,
    TogiSyntaxKind::TOGI_JSX_CLOSING_ELEMENT | TogiSyntaxKind::TOGI_JSX_CLOSING_FRAGMENT
  );
  let saved_pending = *pending;
  if is_jsx_open {
    *pending = Some(JsxRole::Open);
  } else if is_jsx_close {
    *pending = Some(JsxRole::CloseStart);
  }
  let close_start = tokens.len();
  for element in node.children_with_tokens() {
    match element {
      TogiSyntaxElement::Token(token) => {
        if matches!(
          token.kind(),
          TogiSyntaxKind::WHITESPACE
            | TogiSyntaxKind::NEWLINE
            | TogiSyntaxKind::COMMENT
            | TogiSyntaxKind::MULTILINE_COMMENT
            | TogiSyntaxKind::DOC_COMMENT
            | TogiSyntaxKind::EOF
        ) {
          continue;
        }
        let jsx_role = pending.take().unwrap_or(JsxRole::None);
        let range = token.text_trimmed_range();
        let start = u32::from(range.start()) as usize;
        let newline_before = tokens.last().is_some_and(|previous: &SigTok| {
          source
            .get(previous.end .. start)
            .is_some_and(|gap| gap.contains('\n'))
        });
        tokens.push(SigTok {
          kind: token.kind(),
          text: token.text_trimmed().to_owned(),
          start,
          end: u32::from(range.end()) as usize,
          jsx_role,
          newline_before,
        });
      },
      TogiSyntaxElement::Node(child) => {
        collect_significant_tokens(source, &child, tokens, pending);
      },
    }
  }
  if is_jsx_close && tokens.len() > close_start {
    let last = tokens.len() - 1;
    tokens[last].jsx_role = JsxRole::CloseEnd;
  }
  *pending = saved_pending;
}

const fn is_open(kind: TogiSyntaxKind) -> bool {
  matches!(
    kind,
    TogiSyntaxKind::L_PAREN | TogiSyntaxKind::L_CURLY | TogiSyntaxKind::L_BRACK
  )
}

const fn is_close(kind: TogiSyntaxKind) -> bool {
  matches!(
    kind,
    TogiSyntaxKind::R_PAREN | TogiSyntaxKind::R_CURLY | TogiSyntaxKind::R_BRACK
  )
}

const fn is_top_stop(kind: TogiSyntaxKind) -> bool {
  // An assignment (`=`/`+=`/…) is a statement, never part of one
  // expression, so a capture stops before it like at a comma (JSX
  // attribute `=` sits inside JSX depth and is unaffected).
  matches!(
    kind,
    TogiSyntaxKind::COMMA
      | TogiSyntaxKind::SEMICOLON
      | TogiSyntaxKind::EQ
      | TogiSyntaxKind::PLUS_EQ
      | TogiSyntaxKind::MINUS_EQ
      | TogiSyntaxKind::STAR_EQ
      | TogiSyntaxKind::SLASH_EQ
      | TogiSyntaxKind::PERCENT_EQ
  )
}

/// Whether the line break before `tokens[index]` ends the current
/// statement for capture purposes: the previous token does not leave
/// the expression open (a trailing operator/`=>`/`->`/`.` wraps to
/// the next line) and this token does not continue a chain (`.`/`|>`
/// at line start). A leading unary operator is a new statement in
/// togi, so binary continuation is recognised only at line end.
const fn crosses_statement_break(tokens: &[SigTok], index: usize) -> bool {
  use TogiSyntaxKind as K;
  if !tokens[index].newline_before {
    return false;
  }
  let previous = tokens[index - 1].kind;
  if matches!(
    previous,
    K::PLUS
      | K::MINUS
      | K::STAR
      | K::STAR2
      | K::SLASH
      | K::PERCENT
      | K::EQ2
      | K::NEQ
      | K::LTEQ
      | K::GTEQ
      | K::AMP2
      | K::PIPE2
      | K::PIPE_GT
      | K::PIPE
      | K::DOT
      | K::COLON
      | K::COLON2
      | K::QUESTION
      | K::FAT_ARROW
      | K::THIN_ARROW
      | K::EQ
      | K::IN_KW
      | K::AS_KW
  ) {
    return false;
  }
  !matches!(tokens[index].kind, K::DOT | K::PIPE_GT)
}

/// End positions (exclusive token indices) a single metavariable starting
/// at `start` may capture: it grows token by token but never crosses a
/// top-level comma, semicolon, assignment, unmatched closer, or a
/// depth-0 line break that ends the statement. An end is only a
/// candidate once bracket depth is back to 0, so a comma (or any other
/// literal) inside a nested `(...)`/`[...]`/`{...}` can never terminate
/// the capture — e.g. `$url` in `` `fetchData($url, $opts)` `` must span
/// all of `buildUrl(1, 2)`, not stop at its inner comma. JSX tag depth
/// (from each token's [`JsxRole`]) gates candidates the same way, so
/// `$x` in `` `<OldBox>$x</OldBox>` `` spans a nested
/// `<OldBox>hi</OldBox>` wholly instead of stopping at its inner
/// `</OldBox>`.
fn meta_ends(tokens: &[SigTok], start: usize) -> Vec<usize> {
  let mut ends = Vec::new();
  let mut depth = 0i32;
  let mut jsx_depth = 0i32;
  let mut j = start;
  while j < tokens.len() {
    let tok = &tokens[j];
    let kind = tok.kind;
    if depth == 0 && jsx_depth == 0 && (is_close(kind) || is_top_stop(kind)) {
      break;
    }
    if tok.jsx_role == JsxRole::CloseStart && jsx_depth == 0 {
      break;
    }
    if j > start && depth == 0 && jsx_depth == 0 && crosses_statement_break(tokens, j) {
      break;
    }
    if is_open(kind) {
      depth += 1;
    } else if is_close(kind) {
      depth -= 1;
    }
    match tok.jsx_role {
      JsxRole::Open => jsx_depth += 1,
      JsxRole::CloseEnd => jsx_depth -= 1,
      JsxRole::CloseStart | JsxRole::None => {},
    }
    j += 1;
    if depth == 0 && jsx_depth == 0 {
      ends.push(j);
    }
  }
  ends
}

/// End positions of the comma-separated items a spread starting at `start`
/// may capture (0 items yields no positions; the caller also tries `start`).
fn spread_item_ends(tokens: &[SigTok], start: usize) -> Vec<usize> {
  let mut ends = Vec::new();
  let mut depth = 0i32;
  let mut jsx_depth = 0i32;
  let mut item_start = start;
  let mut j = start;
  while j < tokens.len() {
    let tok = &tokens[j];
    let kind = tok.kind;
    if depth == 0 && jsx_depth == 0 && is_close(kind) {
      break;
    }
    if depth == 0 && jsx_depth == 0 && kind == TogiSyntaxKind::SEMICOLON {
      break;
    }
    if tok.jsx_role == JsxRole::CloseStart && jsx_depth == 0 {
      break;
    }
    if depth == 0 && jsx_depth == 0 && is_top_stop(kind) && kind != TogiSyntaxKind::COMMA {
      break;
    }
    if j > item_start && depth == 0 && jsx_depth == 0 && crosses_statement_break(tokens, j) {
      break;
    }
    if depth == 0 && jsx_depth == 0 && kind == TogiSyntaxKind::COMMA {
      if j > item_start {
        ends.push(j);
      }
      item_start = j + 1;
    } else if is_open(kind) {
      depth += 1;
    } else if is_close(kind) {
      depth -= 1;
    }
    match tok.jsx_role {
      JsxRole::Open => jsx_depth += 1,
      JsxRole::CloseEnd => jsx_depth -= 1,
      JsxRole::CloseStart | JsxRole::None => {},
    }
    j += 1;
  }
  if j > item_start && depth == 0 && jsx_depth == 0 {
    ends.push(j);
  }
  ends
}

// Matching

#[derive(Debug, Clone)]
struct Capture {
  texts: Vec<String>,
  /// Source slice emitted on render: the core slice, extended with any
  /// comment-bearing gap before the first token (leading) and/or after the
  /// last token when the next pattern token is a literal (trailing), so
  /// comments such as `oldFn(/* keep me */ a)` survive a rewrite.
  raw: String,
  /// Core slice without surrounding comment gaps; used for `where` checks.
  core: String,
  raw_start: usize,
  raw_end: usize,
  /// Token range (`start..end` indices into the significant-token stream)
  /// this capture spans, for bottom-up rewriting of its interior.
  tok_start: usize,
  tok_end: usize,
  /// Byte range of `core` within the source (`raw_start..core_start` and
  /// `core_end..raw_end` are any comment-bearing gaps carried in `raw`).
  core_start: usize,
  core_end: usize,
}

fn gap_has_comment(gap: &str) -> bool {
  gap.contains("/*") || gap.contains("//")
}

fn make_capture(
  tokens: &[SigTok],
  start: usize,
  end: usize,
  source: &str,
  include_leading: bool,
  include_trailing: bool,
) -> Capture {
  let texts: Vec<String> = tokens[start .. end]
    .iter()
    .map(|t| t.text.clone())
    .collect();
  if end <= start {
    let at = tokens.get(start).map_or(source.len(), |t| t.start);
    return Capture {
      texts,
      raw: String::new(),
      core: String::new(),
      raw_start: at,
      raw_end: at,
      tok_start: start,
      tok_end: end,
      core_start: at,
      core_end: at,
    };
  }
  let core_start = tokens[start].start;
  let core_end = tokens[end - 1].end;
  let core = source[core_start .. core_end].to_owned();
  let mut raw_start = core_start;
  if include_leading && start > 0 {
    let gap_start = tokens[start - 1].end;
    if gap_has_comment(&source[gap_start .. core_start]) {
      raw_start = gap_start;
    }
  }
  let mut raw_end = core_end;
  if include_trailing && end < tokens.len() {
    let gap_end = tokens[end].start;
    if gap_has_comment(&source[core_end .. gap_end]) {
      raw_end = gap_end;
    }
  }
  Capture {
    texts,
    raw: source[raw_start .. raw_end].to_owned(),
    core,
    raw_start,
    raw_end,
    tok_start: start,
    tok_end: end,
    core_start,
    core_end,
  }
}

/// Comments in `source[span_start..span_end]` not already carried inside a
/// capture's `raw` (e.g. between two matched literals) are re-inserted into
/// `rendered` just before a trailing closer, or appended at the end, so no
/// comment inside a matched span is silently dropped.
fn preserve_leftover_comments(
  rendered: String,
  source: &str,
  span_start: usize,
  span_end: usize,
  captures: &BTreeMap<String, Capture>,
) -> String {
  let slice = &source[span_start .. span_end];
  let bytes = slice.as_bytes();
  let mut leftovers: Vec<String> = Vec::new();
  let mut i = 0usize;
  while i < bytes.len() {
    match bytes[i] {
      b'\'' | b'"' | b'`' => {
        let quote = bytes[i];
        i += 1;
        while i < bytes.len() {
          if bytes[i] == b'\\' {
            i = (i + 2).min(bytes.len());
          } else if bytes[i] == quote {
            i += 1;
            break;
          } else {
            i += 1;
          }
        }
      },
      b'/' if bytes.get(i + 1) == Some(&b'/') => {
        let start = i;
        while i < bytes.len() && bytes[i] != b'\n' {
          i += 1;
        }
        let abs = span_start + start;
        if !captures
          .values()
          .any(|c| abs >= c.raw_start && span_start + i <= c.raw_end)
        {
          leftovers.push(slice[start .. i].trim_end().to_owned());
        }
      },
      b'/' if bytes.get(i + 1) == Some(&b'*') => {
        let start = i;
        i += 2;
        while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
          i += 1;
        }
        i = (i + 2).min(bytes.len());
        let abs = span_start + start;
        if !captures
          .values()
          .any(|c| abs >= c.raw_start && span_start + i <= c.raw_end)
        {
          leftovers.push(slice[start .. i].to_owned());
        }
      },
      _ => i += slice[i ..].chars().next().map_or(1, char::len_utf8),
    }
  }
  if leftovers.is_empty() {
    return rendered;
  }
  let insert: String = leftovers
    .iter()
    .map(|c| {
      if c.starts_with("//") {
        format!(" {c}\n")
      } else {
        format!(" {c}")
      }
    })
    .collect();
  // `insert` keeps a trailing newline after any line comment, so inserting
  // it before a closer (or at the end) never comments out following text.
  if matches!(rendered.chars().last(), Some(')' | ']' | '}')) {
    let split = rendered.len() - 1;
    format!("{}{}{}", &rendered[.. split], insert, &rendered[split ..])
  } else {
    format!("{rendered}{insert}")
  }
}

/// Matches `pattern[pi ..]` against `tokens[ti ..]`, returning the token
/// index just past the match on success.
#[allow(clippy::too_many_arguments)]
fn match_seq(
  pattern: &[CodeTok],
  pi: usize,
  tokens: &[SigTok],
  ti: usize,
  source: &str,
  captures: &mut BTreeMap<String, Capture>,
) -> Option<usize> {
  let Some(token) = pattern.get(pi) else {
    return Some(ti);
  };
  match &token.kind {
    CodeTokKind::Literal =>
      if tokens.get(ti).is_some_and(|t| t.text == token.text) {
        match_seq(pattern, pi + 1, tokens, ti + 1, source, captures)
      } else {
        None
      },
    CodeTokKind::Meta(name) => {
      let ends = meta_ends(tokens, ti);
      match_meta(pattern, pi, tokens, ti, source, captures, name, ends)
    },
    CodeTokKind::SpreadMeta(name) => {
      let mut ends = vec![ti];
      ends.extend(spread_item_ends(tokens, ti));
      match_meta(pattern, pi, tokens, ti, source, captures, name, ends)
    },
  }
}

#[allow(clippy::too_many_arguments)]
fn match_meta(
  pattern: &[CodeTok],
  pi: usize,
  tokens: &[SigTok],
  ti: usize,
  source: &str,
  captures: &mut BTreeMap<String, Capture>,
  name: &str,
  ends: Vec<usize>,
) -> Option<usize> {
  if let Some(existing) = captures.get(name) {
    let len = existing.texts.len();
    let fits = ti + len <= tokens.len()
      && tokens[ti .. ti + len]
        .iter()
        .map(|t| t.text.as_str())
        .eq(existing.texts.iter().map(String::as_str));
    if fits {
      return match_seq(pattern, pi + 1, tokens, ti + len, source, captures);
    }
    return None;
  }
  let anonymous = name.is_empty();
  // Leading comment gaps belong to this capture; a trailing gap is taken
  // only when the next pattern token is a literal (otherwise the next
  // capture's leading gap would carry the same comment twice).
  let include_trailing = pattern
    .get(pi + 1)
    .is_some_and(|t| t.kind == CodeTokKind::Literal);
  for end in ends {
    if !anonymous {
      captures.insert(
        name.to_owned(),
        make_capture(tokens, ti, end, source, pi > 0, include_trailing),
      );
    }
    if let Some(done) = match_seq(pattern, pi + 1, tokens, end, source, captures) {
      return Some(done);
    }
    if !anonymous {
      captures.remove(name);
    }
  }
  None
}

/// The message template when `tokens` are exactly
/// `register_diagnostic ( "…" )` with a quoted literal argument.
fn diagnostic_template(tokens: &[CodeTok]) -> Option<String> {
  fn literal(token: &CodeTok) -> Option<&str> {
    match &token.kind {
      CodeTokKind::Literal => Some(&token.text),
      _ => None,
    }
  }
  let [func, open, message, close] = tokens else {
    return None;
  };
  if literal(func)? != "register_diagnostic" || literal(open)? != "(" || literal(close)? != ")" {
    return None;
  }
  unquote(literal(message)?)
}

fn unquote(raw: &str) -> Option<String> {
  let quote = raw.chars().next()?;
  if quote != '\'' && quote != '"' {
    return None;
  }
  let body = raw.strip_prefix(quote)?.strip_suffix(quote)?;
  let mut out = String::new();
  let mut chars = body.chars();
  while let Some(ch) = chars.next() {
    if ch != '\\' {
      out.push(ch);
      continue;
    }
    match chars.next() {
      Some(next @ ('\'' | '"' | '\\')) => out.push(next),
      Some('n') => out.push('\n'),
      Some(other) => {
        out.push('\\');
        out.push(other);
      },
      None => out.push('\\'),
    }
  }
  Some(out)
}

/// Substitutes `$name` captures (core text) into a diagnostic message
/// template; `$$` is a literal `$`, a missing capture renders empty
/// (mirroring `render`).
fn interpolate(template: &str, captures: &BTreeMap<String, Capture>) -> String {
  let chars: Vec<char> = template.chars().collect();
  let mut out = String::new();
  let mut i = 0usize;
  while i < chars.len() {
    if chars[i] == '$' && chars.get(i + 1) == Some(&'$') {
      out.push('$');
      i += 2;
      continue;
    }
    if chars[i] == '$' {
      let start = i + 1;
      let mut end = start;
      while end < chars.len() && (chars[end].is_alphanumeric() || chars[end] == '_') {
        end += 1;
      }
      if end > start {
        let name: String = chars[start .. end].iter().collect();
        if let Some(capture) = captures.get(&name) {
          out.push_str(&capture.core);
        }
        i = end;
        continue;
      }
    }
    out.push(chars[i]);
    i += 1;
  }
  out
}

fn render(replacement: &[CodeTok], captures: &BTreeMap<String, Capture>) -> String {
  let mut out = String::new();
  for token in replacement {
    if token.ws_before && !out.is_empty() && !out.ends_with(char::is_whitespace) {
      out.push(' ');
    }
    match &token.kind {
      CodeTokKind::Literal => out.push_str(&token.text),
      CodeTokKind::Meta(name) | CodeTokKind::SpreadMeta(name) => {
        if let Some(capture) = captures.get(name) {
          out.push_str(&capture.raw);
        }
      },
    }
  }
  out.trim_end().to_owned()
}

fn constraints_ok(constraints: &[GritConstraint], captures: &BTreeMap<String, Capture>) -> bool {
  constraints.iter().all(|constraint| {
    let Some(capture) = captures.get(&constraint.variable) else {
      return false;
    };
    let text = capture.core.trim();
    match constraint.op {
      GritConstraintOp::Equal => text == constraint.operand,
      GritConstraintOp::NotEqual => text != constraint.operand,
      GritConstraintOp::Contains => {
        let anchored_start = constraint.operand.starts_with('^');
        let rest = constraint
          .operand
          .strip_prefix('^')
          .unwrap_or(&constraint.operand);
        let anchored_end = rest.ends_with('$');
        let needle = rest.strip_suffix('$').unwrap_or(rest);
        match (anchored_start, anchored_end) {
          (true, true) => text == needle,
          (true, false) => text.starts_with(needle),
          (false, true) => text.ends_with(needle),
          (false, false) => text.contains(needle),
        }
      },
    }
  })
}

// The `.grit` file parser

struct GritParser {
  chars: Vec<char>,
  pos: usize,
}

impl GritParser {
  const fn at_end(&self) -> bool {
    self.pos >= self.chars.len()
  }

  fn peek(&self) -> Option<char> {
    self.chars.get(self.pos).copied()
  }

  fn skip_separators(&mut self) {
    loop {
      match self.peek() {
        Some(ch) if ch.is_whitespace() || ch == ';' => self.pos += 1,
        Some('/') if self.chars.get(self.pos + 1) == Some(&'/') => {
          while let Some(ch) = self.peek() {
            if ch == '\n' {
              break;
            }
            self.pos += 1;
          }
        },
        Some('/') if self.chars.get(self.pos + 1) == Some(&'*') => {
          self.pos += 2;
          while self.pos + 1 < self.chars.len()
            && !(self.chars[self.pos] == '*' && self.chars[self.pos + 1] == '/')
          {
            self.pos += 1;
          }
          self.pos = (self.pos + 2).min(self.chars.len());
        },
        _ => break,
      }
    }
  }

  fn skip_trivia(&mut self) {
    // Separators minus `;`: `where`/`or` detection is whitespace-tolerant.
    let saved = self.pos;
    self.skip_separators();
    // Rewind any consumed semicolons so clause parsing reports them.
    while self.pos > saved && self.chars[self.pos - 1] == ';' {
      self.pos -= 1;
    }
  }

  fn starts_word(&self, word: &str) -> bool {
    let word_chars: Vec<char> = word.chars().collect();
    if self.chars.get(self.pos .. self.pos + word_chars.len()) != Some(&word_chars[..]) {
      return false;
    }
    self
      .chars
      .get(self.pos + word_chars.len())
      .is_none_or(|ch| !(ch.is_alphanumeric() || *ch == '_'))
  }

  fn expect_char(&mut self, expected: char, context: &str) -> Result<(), String> {
    self.skip_trivia();
    if self.peek() == Some(expected) {
      self.pos += 1;
      Ok(())
    } else {
      Err(format!(
        "grit parse error at character {}: expected '{expected}' {context}",
        self.pos + 1
      ))
    }
  }

  fn parse_backtick(&mut self, context: &str) -> Result<String, String> {
    self.skip_trivia();
    if self.peek() != Some('`') {
      return Err(format!(
        "grit parse error at character {}: expected a backtick-quoted {context}",
        self.pos + 1
      ));
    }
    self.pos += 1;
    let mut out = String::new();
    loop {
      match self.peek() {
        None => {
          return Err(format!(
            "grit parse error: unterminated backtick-quoted {context}"
          ));
        },
        Some('`') => {
          self.pos += 1;
          return Ok(out);
        },
        Some('\\') if self.chars.get(self.pos + 1) == Some(&'`') => {
          out.push('`');
          self.pos += 2;
        },
        Some(ch) => {
          out.push(ch);
          self.pos += 1;
        },
      }
    }
  }

  fn parse_quoted(&mut self) -> String {
    let quote = self.peek().unwrap_or('"');
    let start = self.pos;
    self.pos += 1;
    while let Some(ch) = self.peek() {
      self.pos += 1;
      if ch == '\\' {
        self.pos = (self.pos + 1).min(self.chars.len());
      } else if ch == quote {
        break;
      }
    }
    self.chars[start .. self.pos.min(self.chars.len())]
      .iter()
      .collect()
  }

  fn parse_name(&mut self) -> String {
    let start = self.pos;
    while let Some(ch) = self.peek() {
      if ch.is_alphanumeric() || ch == '_' {
        self.pos += 1;
      } else {
        break;
      }
    }
    self.chars[start .. self.pos].iter().collect()
  }

  fn parse_clause(&mut self) -> Result<Vec<GritClause>, String> {
    let pattern = self.parse_backtick("pattern")?;
    self.skip_trivia();
    if !self.chars[self.pos ..]
      .iter()
      .take(2)
      .collect::<String>()
      .starts_with("=>")
    {
      return Err(format!(
        "grit parse error at character {}: expected '=>' after the pattern",
        self.pos + 1
      ));
    }
    self.pos += 2;
    self.skip_trivia();
    let replacement = if self.peek() == Some('`') {
      self.parse_backtick("replacement")?
    } else if self.starts_word("register_diagnostic") {
      self.parse_register_diagnostic()?
    } else {
      return Err(format!(
        "grit parse error at character {}: expected a backtick-quoted replacement or `register_diagnostic(...)`",
        self.pos + 1
      ));
    };
    let replacement_tokens = tokenize_code(&replacement);
    let diagnostic = diagnostic_template(&replacement_tokens);
    let mut clauses = vec![GritClause {
      pattern_tokens: tokenize_code(&pattern),
      pattern,
      replacement,
      replacement_tokens,
      constraints: Vec::new(),
      diagnostic,
    }];
    loop {
      self.skip_trivia();
      if self.starts_word("where") {
        self.pos += "where".len();
        let constraints = self.parse_where_block()?;
        if let Some(last) = clauses.last_mut() {
          last.constraints.extend(constraints);
        }
      } else if self.starts_word("or") {
        self.pos += "or".len();
        self.expect_char('{', "to open the `or` alternation")?;
        loop {
          self.skip_separators();
          match self.peek() {
            Some('}') => {
              self.pos += 1;
              break;
            },
            None => {
              return Err("grit parse error: unterminated `or { ... }` block".to_owned());
            },
            _ => clauses.extend(self.parse_clause()?),
          }
        }
      } else {
        break;
      }
    }
    Ok(clauses)
  }

  /// Parses a bare `register_diagnostic("message")` replacement (no
  /// backticks) and returns it in the normalized backticked-body form
  /// `register_diagnostic("message")` so classification is uniform.
  fn parse_register_diagnostic(&mut self) -> Result<String, String> {
    self.pos += "register_diagnostic".len();
    self.skip_trivia();
    self.expect_char('(', "after `register_diagnostic`")?;
    self.skip_trivia();
    let quote = self
      .peek()
      .filter(|ch| *ch == '\'' || *ch == '"')
      .ok_or_else(|| {
        "grit parse error: register_diagnostic expects a string literal message".to_owned()
      })?;
    let start = self.pos;
    self.pos = quoted_end(&self.chars, self.pos, quote);
    let literal: String = self.chars[start .. self.pos].iter().collect();
    self.skip_trivia();
    self.expect_char(')', "to close `register_diagnostic(...)`")?;
    Ok(format!("register_diagnostic({literal})"))
  }

  fn parse_where_block(&mut self) -> Result<Vec<GritConstraint>, String> {
    self.expect_char('{', "to open the `where` block")?;
    let mut constraints = Vec::new();
    loop {
      self.skip_trivia();
      match self.peek() {
        Some('}') => {
          self.pos += 1;
          return Ok(constraints);
        },
        Some(',') => {
          self.pos += 1;
        },
        Some('$') => constraints.push(self.parse_constraint()?),
        None => return Err("grit parse error: unterminated `where { ... }` block".to_owned()),
        Some(ch) => {
          return Err(format!(
            "grit parse error at character {}: unexpected '{ch}' in `where` block",
            self.pos + 1
          ));
        },
      }
    }
  }

  fn parse_constraint(&mut self) -> Result<GritConstraint, String> {
    self.pos += 1; // '$'
    if self.chars[self.pos ..].iter().take(3).collect::<String>() == "..." {
      self.pos += 3;
    }
    let variable = self.parse_name();
    if variable.is_empty() {
      return Err(format!(
        "grit parse error at character {}: expected a metavariable name after '$'",
        self.pos + 1
      ));
    }
    self.skip_trivia();
    let rest: String = self.chars[self.pos ..].iter().take(3).collect();
    let op = if rest.starts_with("!==") || rest.starts_with("!=") {
      self.pos += if rest.starts_with("!==") { 3 } else { 2 };
      GritConstraintOp::NotEqual
    } else if rest.starts_with("<:") {
      self.pos += 2;
      GritConstraintOp::Contains
    } else if rest.starts_with("==") {
      self.pos += 2;
      GritConstraintOp::Equal
    } else if rest.starts_with('=') && !rest.starts_with("=>") {
      self.pos += 1;
      GritConstraintOp::Equal
    } else {
      return Err(format!(
        "grit parse error at character {}: expected '!=', '==' or '<:' in constraint",
        self.pos + 1
      ));
    };
    self.skip_trivia();
    let operand = match self.peek() {
      Some('`') => strip_quotes(&self.parse_backtick("constraint operand")?),
      Some('\'' | '"') => strip_quotes(&self.parse_quoted()),
      _ => {
        let start = self.pos;
        while let Some(ch) = self.peek() {
          if ch == ',' || ch == '}' || ch == '\n' {
            break;
          }
          self.pos += 1;
        }
        self.chars[start .. self.pos]
          .iter()
          .collect::<String>()
          .trim()
          .to_owned()
      },
    };
    Ok(GritConstraint {
      variable,
      op,
      operand,
    })
  }
}

fn strip_quotes(text: &str) -> String {
  let trimmed = text.trim();
  for quote in ['`', '\'', '"'] {
    if trimmed.len() >= 2 && trimmed.starts_with(quote) && trimmed.ends_with(quote) {
      return trimmed[1 .. trimmed.len() - 1].to_owned();
    }
  }
  trimmed.to_owned()
}

#[cfg(test)]
mod tests {
  use super::{apply_grit_rule, parse_grit_rule};

  fn apply(rule: &str, source: &str) -> crate::MigrationResult {
    let parsed = parse_grit_rule(rule).expect("rule parses");
    apply_grit_rule(&parsed, source, togi_syntax::FileKind::Tg)
  }

  fn apply_tgx(rule: &str, source: &str) -> crate::MigrationResult {
    let parsed = parse_grit_rule(rule).expect("rule parses");
    apply_grit_rule(&parsed, source, togi_syntax::FileKind::Tgx)
  }

  #[test]
  fn renames_call_and_leaves_strings_and_comments_alone() {
    let result = apply(
      "// rename it\n`oldFn($arg)` => `newFn($arg)`\n",
      "fn f() = oldFn(x) + oldFn(a + b)\nlet s = 'oldFn(x)'\n// oldFn(y)\nfn g() = oldFn(1)\n",
    );
    assert!(result.changed);
    assert_eq!(result.edits, 3);
    assert_eq!(
      result.output,
      "fn f() = newFn(x) + newFn(a + b)\nlet s = 'oldFn(x)'\n// oldFn(y)\nfn g() = newFn(1)\n"
    );
  }

  #[test]
  fn reorders_arguments() {
    let result = apply(
      "`swap($a, $b)` => `swap($b, $a)`",
      "fn f() = swap(one, two + 3)\n",
    );
    assert_eq!(result.output, "fn f() = swap(two + 3, one)\n");
  }

  #[test]
  fn variadic_spread_carries_all_arguments() {
    let rule = "`foo($...args)` => `bar($...args)`";
    let result = apply(rule, "fn f() = foo(1, x + 2, g(y, z))\nfn h() = foo()\n");
    assert_eq!(
      result.output,
      "fn f() = bar(1, x + 2, g(y, z))\nfn h() = bar()\n"
    );
    assert_eq!(result.edits, 2);
  }

  #[test]
  fn repeated_metavariable_must_match_equal_text() {
    let rule = "`pair($x, $x)` => `pair($x)`";
    assert_eq!(
      apply(rule, "fn f() = pair(a, a)\n").output,
      "fn f() = pair(a)\n"
    );
    let miss = apply(rule, "fn f() = pair(a, b)\n");
    assert!(!miss.changed);
  }

  #[test]
  fn single_metavariable_never_crosses_top_level_comma() {
    let result = apply("`f($x)` => `g($x)`", "fn f() = f(a, b)\nfn h() = f(a)\n");
    assert_eq!(result.output, "fn f() = f(a, b)\nfn h() = g(a)\n");
    assert_eq!(result.edits, 1);
  }

  #[test]
  fn metavariable_spans_nested_calls_without_splitting_on_inner_commas() {
    let result = apply(
      "`fetchData($url, $opts)` => `request($opts, $url)`",
      "fn f() = fetchData(buildUrl(1, 2), makeOpts('a', 'b'))\n",
    );
    assert_eq!(
      result.output,
      "fn f() = request(makeOpts('a', 'b'), buildUrl(1, 2))\n"
    );
    assert_eq!(result.edits, 1);
  }

  #[test]
  fn metavariable_spans_nested_brackets_and_braces() {
    let result = apply(
      "`fetchData($url, $opts)` => `request($opts, $url)`",
      "fn f() = fetchData(arr[f(1, 2)], { a: 1, b: 2 })\n",
    );
    assert_eq!(
      result.output,
      "fn f() = request({ a: 1, b: 2 }, arr[f(1, 2)])\n"
    );
    assert_eq!(result.edits, 1);
  }

  #[test]
  fn or_alternation_and_where_constraints() {
    let rule = "\
`old($x)` => `new($x)` where { $x != `skip` }\n\
or { `legacy($x)` => `modern($x)` }\n";
    let result = apply(rule, "fn f() = old(skip) + old(keep) + legacy(keep)\n");
    assert_eq!(
      result.output,
      "fn f() = old(skip) + new(keep) + modern(keep)\n"
    );
    assert_eq!(result.edits, 2);

    let contains = apply(
      "`old($x)` => `new($x)` where { $x <: `keep` }",
      "fn f() = old(keepMe) + old(dropMe)\n",
    );
    assert_eq!(contains.output, "fn f() = new(keepMe) + old(dropMe)\n");
  }

  #[test]
  fn preserves_comment_before_captured_expression() {
    let result = apply(
      "`oldFn($arg)` => `newFn($arg)`",
      "fn f() = oldFn(/* keep me */ a + b)\n",
    );
    assert_eq!(result.output, "fn f() = newFn(/* keep me */ a + b)\n");
    assert_eq!(result.edits, 1);
  }

  #[test]
  fn arrow_operator_is_a_single_token() {
    let result = apply(
      "`fn($x) -> Int` => `fn($x) -> Number`",
      "let f: fn(Int) -> Int = x => x\n",
    );
    assert_eq!(result.output, "let f: fn(Int) -> Number = x => x\n");
    assert_eq!(result.edits, 1);
  }

  #[test]
  fn contains_constraint_honors_anchors() {
    let exact = apply(
      "`old($x)` => `new($x)` where { $x <: `^keep$` }",
      "fn f() = old(keep) + old(keepMore)\n",
    );
    assert_eq!(exact.output, "fn f() = new(keep) + old(keepMore)\n");
    assert_eq!(exact.edits, 1);

    let prefix = apply(
      "`old($x)` => `new($x)` where { $x <: `^keep` }",
      "fn f() = old(keepMore) + old(aKeep)\n",
    );
    assert_eq!(prefix.output, "fn f() = new(keepMore) + old(aKeep)\n");

    let suffix = apply(
      "`old($x)` => `new($x)` where { $x <: `keep$` }",
      "fn f() = old(akeep) + old(keepMore)\n",
    );
    assert_eq!(suffix.output, "fn f() = new(akeep) + old(keepMore)\n");
  }

  #[test]
  fn nested_same_name_matches_rewrite_bottom_up() {
    let rule = "`wrap($x)` => `box($x)`";
    assert_eq!(
      apply(rule, "fn f() = wrap(wrap(42))\n").output,
      "fn f() = box(box(42))\n"
    );
    assert_eq!(
      apply(rule, "fn f() = wrap(wrap(wrap(1)))\n").output,
      "fn f() = box(box(box(1)))\n"
    );
    // A comment inside the outer capture survives the inner rewrite.
    assert_eq!(
      apply(rule, "fn f() = wrap(/* keep */ wrap(42))\n").output,
      "fn f() = box(/* keep */ box(42))\n"
    );
  }

  #[test]
  fn nested_spread_capture_rewrites_inner_calls() {
    let result = apply(
      "`foo($...args)` => `bar($...args)`",
      "fn f() = foo(foo(1), 2)\n",
    );
    assert_eq!(result.output, "fn f() = bar(bar(1), 2)\n");
  }

  #[test]
  fn swap_rule_terminates_in_one_pass_without_oscillation() {
    let rule = "`swap($a, $b)` => `swap($b, $a)`";
    assert_eq!(
      apply(rule, "fn f() = swap(1, 2)\n").output,
      "fn f() = swap(2, 1)\n"
    );
    assert_eq!(
      apply(rule, "fn f() = swap(swap(1, 2), 3)\n").output,
      "fn f() = swap(3, swap(2, 1))\n"
    );
  }

  #[test]
  fn nested_jsx_elements_rewrite_bottom_up() {
    let parsed = parse_grit_rule(
      "`<OldBox>$x</OldBox>` => `<NewBox>$x</NewBox>`\n\
       or { `<OldBox />` => `<NewBox />` }",
    )
    .expect("rule parses");
    let result = apply_grit_rule(
      &parsed,
      "let el = <OldBox><OldBox /></OldBox>\n",
      togi_syntax::FileKind::Tgx,
    );
    assert_eq!(result.output, "let el = <NewBox><NewBox /></NewBox>\n");
  }

  #[test]
  fn nested_paired_jsx_same_name_matches_balanced_tags() {
    let rule = "`<OldBox>$x</OldBox>` => `<NewBox>$x</NewBox>`";
    let two_deep = apply_tgx(rule, "let a = <OldBox><OldBox>hi</OldBox></OldBox>\n");
    assert_eq!(
      two_deep.output,
      "let a = <NewBox><NewBox>hi</NewBox></NewBox>\n"
    );
    assert_eq!(two_deep.edits, 1);

    let three_deep = apply_tgx(
      rule,
      "let a = <OldBox><OldBox><OldBox>hi</OldBox></OldBox></OldBox>\n",
    );
    assert_eq!(
      three_deep.output,
      "let a = <NewBox><NewBox><NewBox>hi</NewBox></NewBox></NewBox>\n"
    );
    assert_eq!(three_deep.edits, 1);
  }

  #[test]
  fn comparison_operators_inside_capture_are_not_jsx_openings() {
    let rule = "`wrap($x)` => `box($x)`";
    let result = apply(rule, "fn f() = wrap(a < b && c > d)\n");
    assert_eq!(result.output, "fn f() = box(a < b && c > d)\n");
    assert_eq!(result.edits, 1);

    let generic = apply(rule, "fn f() = wrap(make::<Array<Int>>())\n");
    assert_eq!(generic.output, "fn f() = box(make::<Array<Int>>())\n");
  }

  #[test]
  fn metavariable_does_not_cross_a_statement_line_break() {
    // `#76` repro: `$x` must not swallow the preceding statement
    // `bar` and merge two statements into `unwrap(bar (foo))`; it
    // binds to the `(foo)` expression on its own line instead.
    let result = apply(
      "`$x.unwrap()` => `unwrap($x)`",
      "fn f(foo: Opt, bar: Int) -> Int {\n  bar\n  (foo).unwrap()\n}\n",
    );
    assert_eq!(
      result.output,
      "fn f(foo: Opt, bar: Int) -> Int {\n  bar\n  unwrap((foo))\n}\n"
    );
    assert_eq!(result.edits, 1);

    // A line break after an operator is a wrapped expression, not a
    // statement boundary: the capture still spans it.
    let wrapped = apply("`wrap($x)` => `box($x)`", "fn f() = wrap(a +\n  b)\n");
    assert_eq!(wrapped.output, "fn f() = box(a +\n  b)\n");
    assert_eq!(wrapped.edits, 1);
  }

  #[test]
  fn parse_errors_in_target_refuse_rewrite() {
    let result = apply("`oldFn($a)` => `newFn($a)`", "fn broken( {\n");
    assert!(!result.changed);
    assert_eq!(result.edits, 0);
  }

  fn diagnose(rule: &str, source: &str) -> Vec<crate::GritDiagnostic> {
    let parsed = parse_grit_rule(rule).expect("rule parses");
    parsed.diagnose(source, togi_syntax::FileKind::Tg)
  }

  #[test]
  fn bare_register_diagnostic_interpolates_captures() {
    let source = "fn f() {\n  panic('boom')\n}\n";
    let found = diagnose(
      "`panic($msg)` => register_diagnostic(\"no panic: $msg\")",
      source,
    );
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].message, "no panic: 'boom'");
    let range = found[0].range;
    assert_eq!(
      &source[usize::from(range.start()) .. usize::from(range.end())],
      "panic('boom')"
    );
  }

  #[test]
  fn backticked_register_diagnostic_honours_where() {
    let source = "fn f(v) = v.unwrap()\nfn g(w) = w.unwrap()\n";
    let found = diagnose(
      "`= $x.unwrap()` => `register_diagnostic(\"avoid unwrap on $x\")` where { $x != `w` }",
      source,
    );
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].message, "avoid unwrap on v");
  }

  #[test]
  fn apply_skips_diagnostic_clauses() {
    let result = apply(
      "`old($x)` => `new($x)`\n`$y.unwrap()` => register_diagnostic(\"bad unwrap\")",
      "fn f(v) = old(v.unwrap())\n",
    );
    assert_eq!(result.output, "fn f(v) = new(v.unwrap())\n");
    assert_eq!(result.edits, 1);
  }

  #[test]
  fn malformed_rules_are_errors() {
    assert!(parse_grit_rule("").is_err());
    assert!(parse_grit_rule("// only a comment\n").is_err());
    assert!(parse_grit_rule("`oldFn($a)` `newFn($a)`").is_err());
    assert!(parse_grit_rule("`oldFn($a)` => `newFn($a)` trailing").is_err());
    assert!(parse_grit_rule("`` => `x`").is_err());
    assert!(parse_grit_rule("`unterminated").is_err());
  }
}
