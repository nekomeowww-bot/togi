//! The formatter's token-emission core.

use rustc_hash::{FxHashMap, FxHashSet};
use togi_syntax::{TogiSyntaxKind, TogiSyntaxNode};

use super::{
  INDENT,
  pairs::{finish_pairs, match_pairs},
  spacing::flat_len,
  tokens::{Comment, Pair, Tok, collect_tokens},
};

pub struct Formatter<'a> {
  pub toks: Vec<Tok>,
  pub pairs: Vec<Pair>,
  pub open_to_pair: FxHashMap<usize, usize>,
  pub close_to_pair: FxHashMap<usize, usize>,
  pub eof_comments: Vec<Comment>,
  pub out: String,
  pub col: usize,
  pub line_pending_indent: Option<usize>,
  pub cur_line_level: usize,
  pub stmt_level: usize,
  pub at_line_start: bool,
  pub force_break: bool,
  pub stack: Vec<(usize, usize)>, // (pair index, opener line level)
  _source: &'a str,
}

impl<'a> Formatter<'a> {
  pub fn new(root: &TogiSyntaxNode, source: &'a str) -> Self {
    let (mut toks, eof_comments, block_counts) = collect_tokens(root);
    let (mut pairs, open_to_pair, close_to_pair) = match_pairs(&mut toks);
    finish_pairs(&toks, &mut pairs, &block_counts);
    Self {
      toks,
      pairs,
      open_to_pair,
      close_to_pair,
      eof_comments,
      out: String::new(),
      col: 0,
      line_pending_indent: None,
      cur_line_level: 0,
      stmt_level: 0,
      at_line_start: true,
      force_break: false,
      stack: Vec::new(),
      _source: source,
    }
  }

  pub fn run(&mut self) -> String {
    let count = self.toks.len();
    for index in 0 .. count {
      if self.drop_set().contains(&index) {
        // A dropped comma's comments must survive: emit its leading
        // comments (in source order, before the trailing ones) at the
        // nearest valid position — inline after the previous token for
        // block comments, on a fresh arm-level line for line comments
        // or after a preceding line comment (where inline text would be
        // swallowed by that comment).
        let mut comments: Vec<Comment> = self.toks[index].leading_comments.clone();
        comments.extend(self.toks[index].trailing_comments.clone());
        for comment in &comments {
          self.emit_dropped_comma_comment(comment);
        }
        continue;
      }
      self.emit_token(index);
    }
    for comment in self.eof_comments.clone() {
      if !self.out.is_empty() {
        self.newline(0, comment.newlines_before >= 2 && !self.at_line_start);
        self.write_indent_if_pending();
      }
      self.write_text(&comment.text);
      if comment.line {
        self.at_line_start = false;
      }
    }
    while self.out.ends_with('\n') {
      self.out.pop();
    }
    if !self.out.is_empty() {
      self.out.push('\n');
    }
    std::mem::take(&mut self.out)
  }

  /// Indent level for a comment salvaged from a dropped comma: one
  /// below the enclosing multiline pair's opener (the arm/element
  /// level), else a continuation level.
  pub fn dropped_comment_level(&self) -> usize {
    if let Some(&(pair_index, level)) = self.stack.last()
      && self.pairs[pair_index].multiline
    {
      level + 1
    } else {
      self.continuation_level()
    }
  }

  pub fn emit_dropped_comma_comment(&mut self, comment: &Comment) {
    if comment.line || self.force_break {
      if self.line_pending_indent.is_none() && !self.out.is_empty() && !self.at_line_start {
        let level = self.dropped_comment_level();
        self.newline(level, comment.newlines_before >= 2);
      } else if self.line_pending_indent.is_none() && !self.out.is_empty() && self.at_line_start {
        self.line_pending_indent = Some(self.dropped_comment_level());
      }
    } else {
      self.write_space_if_needed();
    }
    self.write_text(&comment.text);
    if comment.line {
      self.force_break = true;
    }
  }

  pub fn drop_set(&self) -> FxHashSet<usize> {
    self
      .pairs
      .iter()
      .flat_map(|pair| pair.drop_commas.iter().copied())
      .collect()
  }

  pub fn write_text(&mut self, text: &str) {
    self.write_indent_if_pending();
    self.out.push_str(text);
    self.col += text.chars().count();
    if text.contains('\n') {
      self.col = text
        .rsplit('\n')
        .next()
        .map_or(0, |last| last.chars().count());
    }
    self.at_line_start = false;
  }

  pub fn write_indent_if_pending(&mut self) {
    if let Some(level) = self.line_pending_indent.take() {
      let spaces = " ".repeat(INDENT * level);
      self.out.push_str(&spaces);
      self.col += INDENT * level;
      self.cur_line_level = level;
    }
  }

  pub fn write_space_if_needed(&mut self) {
    if !self.at_line_start
      && !self.out.is_empty()
      && !self.out.ends_with(' ')
      && !self.out.ends_with('\n')
    {
      self.out.push(' ');
      self.col += 1;
    }
  }

  pub fn newline(&mut self, level: usize, blank: bool) {
    self.out.push('\n');
    if blank {
      self.out.push('\n');
    }
    self.col = 0;
    self.line_pending_indent = Some(level);
    self.cur_line_level = level;
    self.at_line_start = true;
  }

  pub const fn continuation_level(&self) -> usize {
    self.stmt_level + 1
  }

  pub fn segment_len(&self, from: usize) -> usize {
    // operator/comma/closer at the same bracket depth.
    let depth = self.toks[from].depth_before;
    let mut end = from + 1;
    while end < self.toks.len() {
      let tok = &self.toks[end];
      if tok.depth_before < depth {
        break;
      }
      if tok.depth_before == depth
        && (matches!(
          tok.kind,
          TogiSyntaxKind::DOT
            | TogiSyntaxKind::PIPE_GT
            | TogiSyntaxKind::RANGLE2
            | TogiSyntaxKind::R_PAREN
            | TogiSyntaxKind::R_BRACK
            | TogiSyntaxKind::R_CURLY
        ) || tok.is_binary_op
          || tok.structural)
      {
        break;
      }
      end += 1;
    }
    flat_len(&self.toks, from, end)
  }
}
