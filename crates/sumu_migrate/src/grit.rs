//! A focused GritQL rewrite engine over `togi_syntax`'s lossless token stream.
//!
//! A `.grit` file holds one or more rewrite clauses,
//! `` `pattern` => `replacement` ``, optionally followed by `where { ... }`
//! constraints and `or { ... }` alternation clauses. Patterns and
//! replacements are tokenized like togi/JS code: `$name` matches one balanced
//! expression (never crossing a top-level comma or an unmatched closer),
//! `$...name` matches zero or more comma-separated items, and a repeated
//! `$name` must capture equal token text. Matching runs over significant
//! CST tokens only, so comments are skipped and string literals are single
//! opaque tokens that can never match partially. Files with parse errors
//! are never rewritten.

use std::collections::BTreeMap;

use togi_syntax::{FileKind, TogiSyntaxKind};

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
  pattern_tokens: Vec<CodeTok>,
  replacement_tokens: Vec<CodeTok>,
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
  /// `$x <: operand`: the capture text contains the operand (a plain-text
  /// reading of `GritQL`'s `regex` containment, optional `^`/`$` anchors stripped).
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
          edits.push(super::edit::Edit {
            start: tokens[cursor].start,
            end: tokens[end - 1].end,
            replacement: render(&clause.replacement_tokens, &captures),
          });
          cursor = end;
        } else {
          cursor += 1;
        }
      }
    }
    finish(source, edits)
  }
}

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
        "...", "=>", "===", "!==", "==", "!=", "<=", ">=", "&&", "||", "++", "--", "+=", "-=",
        "*=", "/=", "%=", "**", "|>", "?.", "::", "..",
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

#[derive(Debug, Clone)]
struct SigTok {
  kind: TogiSyntaxKind,
  text: String,
  start: usize,
  end: usize,
}

fn significant_tokens(source: &str, kind: FileKind) -> Option<Vec<SigTok>> {
  let parsed = togi_syntax::parse(source, kind);
  if parsed.has_errors() {
    return None;
  }
  let mut tokens = Vec::new();
  for token in super::edit::all_tokens(&parsed.syntax()) {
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
    let range = token.text_trimmed_range();
    tokens.push(SigTok {
      kind: token.kind(),
      text: token.text_trimmed().to_owned(),
      start: u32::from(range.start()) as usize,
      end: u32::from(range.end()) as usize,
    });
  }
  Some(tokens)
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
  matches!(kind, TogiSyntaxKind::COMMA | TogiSyntaxKind::SEMICOLON)
}

/// End positions (exclusive token indices) a single metavariable starting
/// at `start` may capture: it grows token by token but never crosses a
/// top-level comma, semicolon, or unmatched closer.
fn meta_ends(tokens: &[SigTok], start: usize) -> Vec<usize> {
  let mut ends = Vec::new();
  let mut depth = 0i32;
  let mut j = start;
  while j < tokens.len() {
    let kind = tokens[j].kind;
    if depth == 0 && (is_close(kind) || is_top_stop(kind)) {
      break;
    }
    if is_open(kind) {
      depth += 1;
    } else if is_close(kind) {
      depth -= 1;
    }
    j += 1;
    ends.push(j);
  }
  ends
}

/// End positions of the comma-separated items a spread starting at `start`
/// may capture (0 items yields no positions; the caller also tries `start`).
fn spread_item_ends(tokens: &[SigTok], start: usize) -> Vec<usize> {
  let mut ends = Vec::new();
  let mut depth = 0i32;
  let mut item_start = start;
  let mut j = start;
  while j < tokens.len() {
    let kind = tokens[j].kind;
    if depth == 0 && is_close(kind) {
      break;
    }
    if depth == 0 && kind == TogiSyntaxKind::SEMICOLON {
      break;
    }
    if depth == 0 && kind == TogiSyntaxKind::COMMA {
      if j > item_start {
        ends.push(j);
      }
      item_start = j + 1;
    } else if is_open(kind) {
      depth += 1;
    } else if is_close(kind) {
      depth -= 1;
    }
    j += 1;
  }
  if j > item_start {
    ends.push(j);
  }
  ends
}

// Matching

#[derive(Debug, Clone)]
struct Capture {
  texts: Vec<String>,
  raw: String,
}

fn make_capture(tokens: &[SigTok], start: usize, end: usize, source: &str) -> Capture {
  Capture {
    texts: tokens[start .. end]
      .iter()
      .map(|t| t.text.clone())
      .collect(),
    raw: if end > start {
      source[tokens[start].start .. tokens[end - 1].end].to_owned()
    } else {
      String::new()
    },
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
  for end in ends {
    if !anonymous {
      captures.insert(name.to_owned(), make_capture(tokens, ti, end, source));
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
    match constraint.op {
      GritConstraintOp::Equal => capture.raw.trim() == constraint.operand,
      GritConstraintOp::NotEqual => capture.raw.trim() != constraint.operand,
      GritConstraintOp::Contains => {
        let needle = constraint
          .operand
          .strip_prefix('^')
          .unwrap_or(&constraint.operand);
        let needle = needle.strip_suffix('$').unwrap_or(needle);
        capture.raw.contains(needle)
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
    let replacement = self.parse_backtick("replacement")?;
    let replacement_tokens = tokenize_code(&replacement);
    let mut clauses = vec![GritClause {
      pattern_tokens: tokenize_code(&pattern),
      pattern,
      replacement,
      replacement_tokens,
      constraints: Vec::new(),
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
  fn parse_errors_in_target_refuse_rewrite() {
    let result = apply("`oldFn($a)` => `newFn($a)`", "fn broken( {\n");
    assert!(!result.changed);
    assert_eq!(result.edits, 0);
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
