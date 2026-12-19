//! Token emission for the formatter.

use togi_syntax::TogiSyntaxKind;

use super::{formatter::Formatter, pairs::Break, spacing::needs_space};

impl Formatter<'_> {
  pub fn emit_token(&mut self, index: usize) {
    let tok = self.toks[index].clone();
    let prev_is_jsx_text =
      index > 0 && self.toks[index - 1].kind == TogiSyntaxKind::JSX_TEXT_LITERAL;
    let is_jsx_text = tok.kind == TogiSyntaxKind::JSX_TEXT_LITERAL;

    if is_jsx_text || prev_is_jsx_text {
      self.line_pending_indent = None;
      for comment in &tok.leading_comments {
        self.write_space_if_needed();
        self.write_text(&comment.text);
      }
      self.write_text(&tok.effective_text);
      self.emit_trailing_comments(index);
      return;
    }

    let brk = if index == 0 && !tok.leading_comments.is_empty() {
      Break::Structural(0)
    } else {
      self.decide_break(index)
    };
    let after_opener = index > 0 && self.open_to_pair.contains_key(&(index - 1));
    let blank_before = tok.leading_newlines >= 2 && index > 0 && !after_opener;

    let cont_level = self.continuation_level();
    if let Some(&pair_index) = self.close_to_pair.get(&index)
      && self.pairs[pair_index].insert_trailing_comma
      && !self.force_break
    {
      self.out.push(',');
      self.col += 1;
    }

    let mut mode = brk;
    let mut first_comment = true;
    for comment in &tok.leading_comments.clone() {
      match mode {
        Break::Inline => {
          self.write_space_if_needed();
          self.write_text(&comment.text);
          if comment.line {
            mode = Break::Continuation(cont_level);
          }
        },
        Break::Structural(level) | Break::Continuation(level) => {
          if !(first_comment && index == 0) {
            let blank = comment.newlines_before >= 2;
            self.newline(level, blank && !self.out.is_empty());
            self.write_indent_if_pending();
          }
          self.write_text(&comment.text);
          if comment.line {}
        },
      }
      first_comment = false;
    }

    match mode {
      Break::Inline => {
        if index > 0 && !self.at_line_start && needs_space(&self.toks[index - 1], &tok) {
          self.out.push(' ');
          self.col += 1;
        }
        self.write_indent_if_pending();
      },
      Break::Structural(level) => {
        self.stmt_level = level;
        let at_start_with_comments = index == 0 && !tok.leading_comments.is_empty();
        if self.line_pending_indent.is_none() && !at_start_with_comments {
          let blank = if tok.leading_comments.is_empty() {
            blank_before
          } else {
            tok.leading_tail_newlines >= 2
          };
          self.newline(level, blank);
        } else if !tok.leading_comments.is_empty() {
          self.newline(level, tok.leading_tail_newlines >= 2);
        }
        self.write_indent_if_pending();
      },
      Break::Continuation(level) => {
        if self.line_pending_indent.is_none() {
          let blank = !tok.leading_comments.is_empty() && tok.leading_tail_newlines >= 2;
          self.newline(level, blank);
        }
        self.write_indent_if_pending();
      },
    }
    if matches!(mode, Break::Structural(_)) {
      self.stmt_level = self.cur_line_level;
    }

    self.write_text(&tok.effective_text);
    self.force_break = false;

    if let Some(&pair_index) = self.open_to_pair.get(&index) {
      self.stack.push((pair_index, self.cur_line_level));
    }
    if self.close_to_pair.contains_key(&index) {
      self
        .stack
        .retain(|&(pair_index, _)| self.pairs[pair_index].close != index);
    }
    self.emit_trailing_comments(index);
  }

  pub fn emit_trailing_comments(&mut self, index: usize) {
    let comments = self.toks[index].trailing_comments.clone();
    for comment in &comments {
      self.write_space_if_needed();
      self.write_text(&comment.text);
      if comment.line {
        self.force_break = true;
      }
    }
  }
}
