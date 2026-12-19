//! Text-edit plumbing shared by the built-in migrations.

use togi_syntax::{TogiSyntaxElement, TogiSyntaxNode, TogiSyntaxToken};

use super::MigrationResult;

/// One replacement of `source[start..end]` (byte offsets, trimmed ranges).
pub struct Edit {
  pub start: usize,
  pub end: usize,
  pub replacement: String,
}

pub fn finish(source: &str, mut edits: Vec<Edit>) -> MigrationResult {
  edits.sort_by_key(|e| (e.start, e.end));
  let mut output = String::with_capacity(source.len());
  let mut cursor = 0usize;
  let mut applied = 0usize;
  for edit in edits {
    if edit.start < cursor || edit.end > source.len() {
      continue; // overlapping edit (e.g. nested closures): keep the first
    }
    output.push_str(&source[cursor .. edit.start]);
    output.push_str(&edit.replacement);
    cursor = edit.end;
    applied += 1;
  }
  output.push_str(&source[cursor ..]);
  let changed = applied > 0 && output != source;
  MigrationResult {
    changed,
    output: if changed { output } else { source.to_owned() },
    edits: applied,
  }
}

pub fn collect_tokens(node: &TogiSyntaxNode, out: &mut Vec<TogiSyntaxToken>) {
  for element in node.children_with_tokens() {
    match element {
      TogiSyntaxElement::Token(token) => out.push(token),
      TogiSyntaxElement::Node(child) => collect_tokens(&child, out),
    }
  }
}

pub fn all_tokens(root: &TogiSyntaxNode) -> Vec<TogiSyntaxToken> {
  let mut out = Vec::new();
  collect_tokens(root, &mut out);
  out
}

pub fn token_edit(token: &TogiSyntaxToken, replacement: String) -> Edit {
  let range = token.text_trimmed_range();
  Edit {
    start: u32::from(range.start()) as usize,
    end: u32::from(range.end()) as usize,
    replacement,
  }
}
