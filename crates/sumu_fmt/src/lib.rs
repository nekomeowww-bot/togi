//! Formatter for `.tg` / `.tgx` sources (sumu).
//!
//! The formatter works on the lossless CST from `togi_syntax`: every
//! significant token of the source is re-emitted verbatim (including string
//! contents, escapes and comments) while inter-token whitespace is
//! regenerated in the canonical style of ADR-0037 — 2-space indentation,
//! no semicolons, uniform trailing commas on multiline lists, `} else {`
//! on one line, newline-separated `match`/`handle` arms when multiline,
//! and operator-led continuation lines for chains and pipelines. The
//! target line width is [`MAX_WIDTH`] columns. Input with parse errors
//! is refused rather than formatted.

use std::{collections::HashMap, fmt};

/// Which dialect a source file is written in (re-exported from
/// `togi_syntax` for formatter callers).
pub use togi_syntax::FileKind;
use togi_syntax::{
  TogiSyntaxElement,
  TogiSyntaxKind,
  TogiSyntaxNode,
  TogiSyntaxToken,
  TriviaPieceKind,
};

/// The maximum line width (in columns) the formatter aims for (ADR-0037).
pub const MAX_WIDTH: usize = 100;

/// The indentation unit, in spaces.
pub const INDENT: usize = 2;

/// A formatting failure: the input did not parse, or the formatted output
/// would not round-trip to the same tokens.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FormatError {
  /// Human-readable error messages (parser diagnostics or an internal
  /// round-trip failure note).
  pub messages: Vec<String>,
}

impl FormatError {
  const fn new(messages: Vec<String>) -> Self {
    Self { messages }
  }
}

impl fmt::Display for FormatError {
  fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    if self.messages.len() == 1 {
      write!(f, "{}", self.messages[0])
    } else {
      write!(f, "{} formatting errors", self.messages.len())
    }
  }
}

impl std::error::Error for FormatError {}

/// Formats `source` (a `.tg` or `.tgx` file) in the canonical style.
///
/// String literals, escapes and comments are preserved verbatim. An
/// intentional blank line is preserved (runs of blank lines collapse to
/// one). The output always parses to the same token sequence as the input
/// (modulo commas in `match`/`handle` arm lists and trailing commas).
///
/// # Errors
///
/// Returns [`FormatError`] when `source` has parse errors, or when the
/// formatted output would not round-trip (never silently corrupt).
pub fn format_source(source: &str, kind: FileKind) -> Result<String, FormatError> {
  let parsed = togi_syntax::parse(source, kind);
  if parsed.has_errors() {
    return Err(FormatError::new(
      parsed
        .diagnostics()
        .iter()
        .map(|diagnostic| diagnostic.message().to_owned())
        .collect(),
    ));
  }
  let formatted = Formatter::new(&parsed.syntax(), source).run();
  // Round-trip guard: the output must re-parse cleanly to the same tokens.
  let reparsed = togi_syntax::parse(&formatted, kind);
  if reparsed.has_errors()
    || significant_texts(&reparsed.syntax()) != significant_texts(&parsed.syntax())
  {
    return Err(FormatError::new(vec![
      "internal error: formatted output does not round-trip".to_owned(),
    ]));
  }
  Ok(formatted)
}

/// Crate name.
pub const NAME: &str = "sumu_fmt";

/// Returns the crate name.
#[must_use]
pub const fn name() -> &'static str {
  NAME
}

/// Returns the name of the `togi_syntax` dependency.
#[must_use]
pub const fn togi_syntax_name() -> &'static str {
  togi_syntax::name()
}

/// Returns the name of the `togi_db` dependency.
#[must_use]
pub const fn togi_db_name() -> &'static str {
  togi_db::name()
}

// ---------------------------------------------------------------------------
// Token collection
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct Comment {
  text: String,
  line: bool,
  newlines_before: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PairCategory {
  Block,
  OpList,
  Arms,
  CommaList,
  TupleList,
  Single,
}

#[derive(Debug, Clone)]
struct Pair {
  open: usize,
  close: usize,
  category: PairCategory,
  multiline: bool,
  empty: bool,
  top_commas: Vec<usize>,
  insert_trailing_comma: bool,
  drop_commas: Vec<usize>,
}

#[derive(Debug, Clone)]
#[expect(clippy::struct_excessive_bools)]
struct Tok {
  kind: TogiSyntaxKind,
  text: String,
  effective_text: String,
  parent: Option<TogiSyntaxKind>,
  leading_newlines: usize,
  leading_tail_newlines: usize,
  leading_comments: Vec<Comment>,
  trailing_comments: Vec<Comment>,
  trailing_line_comment: bool,
  boundary_start: usize,
  depth_before: usize,
  is_unary_op: bool,
  is_binary_op: bool,
  is_pipe_closer: bool,
  element_list: Option<TogiSyntaxKind>,
  structural: bool,
  in_type: bool,
  in_jsx: bool,
  in_jsx_attr_init: bool,
  in_jsx_namespace: bool,
  in_template: bool,
  in_template_element: bool,
  in_single_line_template: bool,
  in_pipe_closure: bool,
  enclosing_pair: Option<usize>,
}

impl Tok {
  const fn has_comment(&self) -> bool {
    !self.leading_comments.is_empty() || !self.trailing_comments.is_empty()
  }

  fn has_line_comment(&self) -> bool {
    self.leading_comments.iter().any(|c| c.line) || self.trailing_line_comment
  }
}

macro_rules! extract_comments {
  ($pieces:expr) => {{
    let mut comments: Vec<Comment> = Vec::new();
    let mut newlines = 0usize;
    let mut pending = 0usize;
    for piece in $pieces {
      match piece.kind() {
        TriviaPieceKind::Newline => {
          newlines += 1;
          pending += 1;
        },
        kind if kind.is_comment() => {
          comments.push(Comment {
            text: piece.text().to_owned(),
            line: !piece.text().starts_with("/*"),
            newlines_before: pending,
          });
          pending = 0;
        },
        _ => {},
      }
    }
    (comments, newlines, pending)
  }};
}

fn collect_raw_tokens(node: &TogiSyntaxNode, out: &mut Vec<TogiSyntaxToken>) {
  for element in node.children_with_tokens() {
    match element {
      TogiSyntaxElement::Token(token) => out.push(token),
      TogiSyntaxElement::Node(child) => collect_raw_tokens(&child, out),
    }
  }
}

fn first_index_of(node: &TogiSyntaxNode, offset_to_index: &HashMap<u32, usize>) -> Option<usize> {
  let first = node.first_token()?;
  offset_to_index
    .get(&u32::from(first.text_range().start()))
    .copied()
}

fn mark_tokens(
  root: &TogiSyntaxNode,
  raw_len: usize,
  offset_to_index: &HashMap<u32, usize>,
) -> (
  Vec<bool>,
  Vec<Option<TogiSyntaxKind>>,
  HashMap<usize, usize>,
) {
  // Mark first tokens of structural nodes and list elements.
  let mut structural = vec![false; raw_len];
  let mut element_list: Vec<Option<TogiSyntaxKind>> = vec![None; raw_len];
  let mut block_stmt_counts: HashMap<usize, usize> = HashMap::new();
  for node in root.descendants() {
    let node_kind = node.kind();
    if STRUCTURAL_KINDS.contains(&node_kind)
      && let Some(index) = first_index_of(&node, offset_to_index)
    {
      structural[index] = true;
    }
    if node_kind.is_list()
      && (BREAK_LIST_KINDS.contains(&node_kind) || COMMA_LIST_KINDS.contains(&node_kind))
    {
      for child in node.children() {
        if let Some(index) = first_index_of(&child, offset_to_index) {
          element_list[index] = Some(node_kind);
        }
      }
    }
    if node_kind == TogiSyntaxKind::TOGI_BLOCK_EXPRESSION
      && let Some(index) = first_index_of(&node, offset_to_index)
    {
      let count = node
        .children()
        .find(|child| child.kind() == TogiSyntaxKind::TOGI_STATEMENT_LIST)
        .map_or(0, |list| list.children().count());
      block_stmt_counts.insert(index, count);
    }
  }

  (structural, element_list, block_stmt_counts)
}

fn bracket_depths(raw: &[TogiSyntaxToken]) -> Vec<usize> {
  let mut depths = Vec::with_capacity(raw.len());
  let mut depth = 0usize;
  for token in raw {
    depths.push(depth);
    match token.kind() {
      TogiSyntaxKind::L_PAREN | TogiSyntaxKind::L_CURLY | TogiSyntaxKind::L_BRACK => depth += 1,
      TogiSyntaxKind::R_PAREN | TogiSyntaxKind::R_CURLY | TogiSyntaxKind::R_BRACK => {
        depth = depth.saturating_sub(1);
      },
      _ => {},
    }
  }

  depths
}

/// Template membership of a token, per enclosing template (nearest
/// first): a token is inside a template *element* when a
/// `TogiTemplateElement` ancestor is consumed by the
/// `TogiTemplateExpression` above it. The head token itself belongs to
/// no element. The second result records whether any such enclosing
/// template is single-line (its head is a `TOGI_STRING_HEAD`, backtick
/// heads included): a line break anywhere inside its elements — between
/// the head's `{` and the tail's `}` — terminates the string, so no
/// break may ever be generated there.
fn template_membership(token: &TogiSyntaxToken) -> (bool, bool) {
  let mut in_element = false;
  let mut in_single = false;
  let mut seen_element = false;
  for node in token.ancestors() {
    match node.kind() {
      TogiSyntaxKind::TOGI_TEMPLATE_ELEMENT => seen_element = true,
      TogiSyntaxKind::TOGI_TEMPLATE_EXPRESSION if seen_element => {
        in_element = true;
        seen_element = false;
        if node
          .first_token()
          .is_some_and(|first| first.kind() == TogiSyntaxKind::TOGI_STRING_HEAD)
        {
          in_single = true;
        }
      },
      _ => {},
    }
  }
  (in_element, in_single)
}

fn collect_tokens(root: &TogiSyntaxNode) -> (Vec<Tok>, Vec<Comment>, HashMap<usize, usize>) {
  let mut raw: Vec<TogiSyntaxToken> = Vec::new();
  collect_raw_tokens(root, &mut raw);
  raw.retain(|token| token.kind() != TogiSyntaxKind::EOF);
  // EOF leading trivia (trailing comments at end of file).
  let (eof_comments, eof_newlines, _) = match root.last_token() {
    Some(last) if last.kind() == TogiSyntaxKind::EOF => {
      extract_comments!(last.leading_trivia().pieces())
    },
    _ => (Vec::new(), 0, 0),
  };

  let offset_to_index: HashMap<u32, usize> = raw
    .iter()
    .enumerate()
    .map(|(index, token)| (u32::from(token.text_range().start()), index))
    .collect();
  let index_of = |node: &TogiSyntaxNode| -> Option<usize> {
    let first = node.first_token()?;
    offset_to_index
      .get(&u32::from(first.text_range().start()))
      .copied()
  };

  let (structural, element_list, block_stmt_counts) =
    mark_tokens(root, raw.len(), &offset_to_index);
  let depths = bracket_depths(&raw);

  let mut toks: Vec<Tok> = Vec::with_capacity(raw.len());
  for (index, token) in raw.iter().enumerate() {
    let parent_node = token.parent();
    let parent = parent_node.as_ref().map(TogiSyntaxNode::kind);
    let ancestors: Vec<TogiSyntaxKind> = token.ancestors().map(|node| node.kind()).collect();
    let (in_template_element, in_single_line_template) = template_membership(token);
    let (leading_comments, leading_newlines, leading_tail_newlines) =
      extract_comments!(token.leading_trivia().pieces());
    let (trailing_comments, _, _) = extract_comments!(token.trailing_trivia().pieces());
    let trailing_line_comment = trailing_comments.iter().any(|c| c.line);
    let skipped: String = token
      .trailing_trivia()
      .pieces()
      .filter(|piece| piece.kind() == TriviaPieceKind::Skipped)
      .map(|piece| piece.text().to_owned())
      .collect();
    let range_start = token.text_range().start();
    let is_unary_op = matches!(
      token.kind(),
      TogiSyntaxKind::MINUS | TogiSyntaxKind::PLUS | TogiSyntaxKind::BANG
    ) && parent.is_some_and(|kind| {
      (kind == TogiSyntaxKind::TOGI_UNARY_EXPRESSION
        || kind == TogiSyntaxKind::TOGI_LITERAL_PATTERN)
        && parent_node.as_ref().is_some_and(|node| {
          node
            .first_token()
            .is_some_and(|first| first.text_range().start() == range_start)
        })
    });
    let is_binary_op = parent == Some(TogiSyntaxKind::TOGI_BINARY_EXPRESSION)
      && BINARY_OP_KINDS.contains(&token.kind());
    let is_pipe_closer = parent == Some(TogiSyntaxKind::TOGI_PIPE_CLOSURE_EXPRESSION)
      && token.kind() == TogiSyntaxKind::PIPE
      && parent_node
        .as_ref()
        .and_then(TogiSyntaxNode::first_token)
        .is_some_and(|first| first.text_range().start() != range_start);
    let boundary_start = token
      .ancestors()
      .find(|node| BOUNDARY_KINDS.contains(&node.kind()))
      .and_then(|node| index_of(&node))
      .unwrap_or(0);
    let contains = |set: &[TogiSyntaxKind]| ancestors.iter().any(|kind| set.contains(kind));
    toks.push(Tok {
      kind: token.kind(),
      text: token.text_trimmed().to_owned(),
      effective_text: format!("{}{skipped}", token.text_trimmed()),
      parent,
      leading_newlines,
      leading_tail_newlines,
      leading_comments,
      trailing_comments,
      trailing_line_comment,
      boundary_start,
      depth_before: depths[index],
      is_unary_op,
      is_binary_op,
      is_pipe_closer,
      element_list: element_list[index],
      structural: structural[index],
      in_type: contains(TYPE_KINDS),
      in_jsx: contains(JSX_KINDS),
      in_jsx_attr_init: contains(&[TogiSyntaxKind::TOGI_JSX_ATTRIBUTE_INITIALIZER_CLAUSE]),
      in_jsx_namespace: contains(&[TogiSyntaxKind::TOGI_JSX_NAMESPACE_NAME]),
      in_template: contains(&[TogiSyntaxKind::TOGI_TEMPLATE_EXPRESSION]),
      in_template_element,
      in_single_line_template,
      in_pipe_closure: contains(&[TogiSyntaxKind::TOGI_PIPE_CLOSURE_EXPRESSION]),
      enclosing_pair: None,
    });
  }
  let _ = eof_newlines;
  (toks, eof_comments, block_stmt_counts)
}

fn significant_texts(root: &TogiSyntaxNode) -> Vec<String> {
  let mut all_tokens: Vec<TogiSyntaxToken> = Vec::new();
  collect_raw_tokens(root, &mut all_tokens);
  let mut texts = Vec::new();
  for token in &all_tokens {
    if token.kind() == TogiSyntaxKind::EOF || token.kind() == TogiSyntaxKind::COMMA {
      continue;
    }
    let skipped: String = token
      .trailing_trivia()
      .pieces()
      .filter(|piece| piece.kind() == TriviaPieceKind::Skipped)
      .map(|piece| piece.text().to_owned())
      .collect();
    texts.push(format!("{}{skipped}", token.text_trimmed()));
  }
  texts
}

// ---------------------------------------------------------------------------
// Kind sets
// ---------------------------------------------------------------------------

const STRUCTURAL_KINDS: &[TogiSyntaxKind] = &[
  TogiSyntaxKind::TOGI_IMPORT_DECLARATION,
  TogiSyntaxKind::TOGI_EXPORT_NAMED_DECLARATION,
  TogiSyntaxKind::TOGI_EXPORT_ALL_DECLARATION,
  TogiSyntaxKind::TOGI_EXPORT_DEFAULT_DECLARATION,
  TogiSyntaxKind::TOGI_FN_DECLARATION,
  TogiSyntaxKind::TOGI_STRUCT_DECLARATION,
  TogiSyntaxKind::TOGI_ENUM_DECLARATION,
  TogiSyntaxKind::TOGI_TYPE_ALIAS_DECLARATION,
  TogiSyntaxKind::TOGI_LET_STATEMENT,
  TogiSyntaxKind::TOGI_FOR_STATEMENT,
  TogiSyntaxKind::TOGI_WHILE_STATEMENT,
  TogiSyntaxKind::TOGI_RETURN_STATEMENT,
  TogiSyntaxKind::TOGI_BREAK_STATEMENT,
  TogiSyntaxKind::TOGI_CONTINUE_STATEMENT,
  TogiSyntaxKind::TOGI_ASSIGNMENT_STATEMENT,
  TogiSyntaxKind::TOGI_EXPRESSION_STATEMENT,
  TogiSyntaxKind::TOGI_EFFECT_DECLARATION,
  TogiSyntaxKind::TOGI_EFFECT_ALIAS_DECLARATION,
  TogiSyntaxKind::TOGI_MATCH_ARM,
  TogiSyntaxKind::TOGI_OPERATION_CLAUSE,
  TogiSyntaxKind::TOGI_RETURN_CLAUSE,
  TogiSyntaxKind::TOGI_ENUM_VARIANT,
  TogiSyntaxKind::TOGI_EFFECT_FN_OPERATION,
  TogiSyntaxKind::TOGI_EFFECT_CTL_OPERATION,
];

const BREAK_LIST_KINDS: &[TogiSyntaxKind] = &[
  TogiSyntaxKind::TOGI_ITEM_LIST,
  TogiSyntaxKind::TOGI_STATEMENT_LIST,
  TogiSyntaxKind::TOGI_MATCH_ARM_LIST,
  TogiSyntaxKind::TOGI_HANDLER_CLAUSE_LIST,
  TogiSyntaxKind::TOGI_VARIANT_LIST,
  TogiSyntaxKind::TOGI_EFFECT_OPERATION_LIST,
  TogiSyntaxKind::TOGI_ATTRIBUTE_LIST,
];

const COMMA_LIST_KINDS: &[TogiSyntaxKind] = &[
  TogiSyntaxKind::TOGI_PARAMETER_LIST,
  TogiSyntaxKind::TOGI_ARGUMENT_LIST,
  TogiSyntaxKind::TOGI_ARRAY_ELEMENT_LIST,
  TogiSyntaxKind::TOGI_ARRAY_PATTERN_ELEMENT_LIST,
  TogiSyntaxKind::TOGI_RECORD_MEMBER_LIST,
  TogiSyntaxKind::TOGI_RECORD_PATTERN_FIELD_LIST,
  TogiSyntaxKind::TOGI_VARIANT_PATTERN_FIELD_LIST,
  TogiSyntaxKind::TOGI_PATTERN_LIST,
  TogiSyntaxKind::TOGI_TUPLE_ELEMENT_LIST,
  TogiSyntaxKind::TOGI_TUPLE_TYPE_ELEMENT_LIST,
  TogiSyntaxKind::TOGI_FUNCTION_TYPE_PARAMETER_LIST,
  TogiSyntaxKind::TOGI_ATTRIBUTE_ARGUMENT_LIST,
  TogiSyntaxKind::TOGI_IMPORT_SPECIFIER_LIST,
  TogiSyntaxKind::TOGI_EXPORT_SPECIFIER_LIST,
  TogiSyntaxKind::TOGI_FIELD_LIST,
  TogiSyntaxKind::TOGI_PIPE_PARAMETER_LIST,
];

const BOUNDARY_KINDS: &[TogiSyntaxKind] = &[
  TogiSyntaxKind::TOGI_IMPORT_DECLARATION,
  TogiSyntaxKind::TOGI_EXPORT_NAMED_DECLARATION,
  TogiSyntaxKind::TOGI_EXPORT_ALL_DECLARATION,
  TogiSyntaxKind::TOGI_EXPORT_DEFAULT_DECLARATION,
  TogiSyntaxKind::TOGI_FN_DECLARATION,
  TogiSyntaxKind::TOGI_STRUCT_DECLARATION,
  TogiSyntaxKind::TOGI_ENUM_DECLARATION,
  TogiSyntaxKind::TOGI_TYPE_ALIAS_DECLARATION,
  TogiSyntaxKind::TOGI_EFFECT_DECLARATION,
  TogiSyntaxKind::TOGI_EFFECT_ALIAS_DECLARATION,
  TogiSyntaxKind::TOGI_LET_STATEMENT,
  TogiSyntaxKind::TOGI_FOR_STATEMENT,
  TogiSyntaxKind::TOGI_WHILE_STATEMENT,
  TogiSyntaxKind::TOGI_RETURN_STATEMENT,
  TogiSyntaxKind::TOGI_ASSIGNMENT_STATEMENT,
  TogiSyntaxKind::TOGI_EXPRESSION_STATEMENT,
  TogiSyntaxKind::TOGI_MATCH_ARM,
  TogiSyntaxKind::TOGI_OPERATION_CLAUSE,
  TogiSyntaxKind::TOGI_RETURN_CLAUSE,
  TogiSyntaxKind::TOGI_ENUM_VARIANT,
  TogiSyntaxKind::TOGI_EFFECT_FN_OPERATION,
  TogiSyntaxKind::TOGI_EFFECT_CTL_OPERATION,
  TogiSyntaxKind::TOGI_FIELD,
  TogiSyntaxKind::TOGI_RECORD_FIELD,
  TogiSyntaxKind::TOGI_PARAMETER,
  TogiSyntaxKind::TOGI_IMPORT_SPECIFIER,
  TogiSyntaxKind::TOGI_EXPORT_SPECIFIER,
  TogiSyntaxKind::TOGI_JSX_ATTRIBUTE,
  TogiSyntaxKind::TOGI_NAMED_ARGUMENT,
];

const TYPE_KINDS: &[TogiSyntaxKind] = &[
  TogiSyntaxKind::TOGI_REFERENCE_TYPE,
  TogiSyntaxKind::TOGI_RECORD_TYPE,
  TogiSyntaxKind::TOGI_LITERAL_TYPE,
  TogiSyntaxKind::TOGI_TUPLE_TYPE,
  TogiSyntaxKind::TOGI_PARENTHESIZED_TYPE,
  TogiSyntaxKind::TOGI_FUNCTION_TYPE,
  TogiSyntaxKind::TOGI_FUNCTION_TYPE_PARAMETERS,
  TogiSyntaxKind::TOGI_FUNCTION_TYPE_PARAMETER_LIST,
  TogiSyntaxKind::TOGI_UNION_TYPE,
  TogiSyntaxKind::TOGI_UNION_TYPE_LIST,
  TogiSyntaxKind::TOGI_REFINEMENT_TYPE,
  TogiSyntaxKind::TOGI_TYPE_ARGUMENTS,
  TogiSyntaxKind::TOGI_TYPE_ARGUMENT_LIST,
  TogiSyntaxKind::TOGI_TURBOFISH,
  TogiSyntaxKind::TOGI_TYPE_PARAMETERS,
  TogiSyntaxKind::TOGI_GENERIC_PARAMETER_LIST,
  TogiSyntaxKind::TOGI_GENERIC_PARAMETER,
  TogiSyntaxKind::TOGI_TYPE_ANNOTATION,
  TogiSyntaxKind::TOGI_RETURN_TYPE,
  TogiSyntaxKind::TOGI_TYPE_NAME_LIST,
  TogiSyntaxKind::TOGI_METHOD_RECEIVER,
];

const JSX_KINDS: &[TogiSyntaxKind] = &[
  TogiSyntaxKind::TOGI_JSX_ELEMENT_EXPRESSION,
  TogiSyntaxKind::TOGI_JSX_FRAGMENT_EXPRESSION,
  TogiSyntaxKind::TOGI_JSX_SELF_CLOSING_ELEMENT_EXPRESSION,
  TogiSyntaxKind::TOGI_JSX_OPENING_ELEMENT,
  TogiSyntaxKind::TOGI_JSX_OPENING_FRAGMENT,
  TogiSyntaxKind::TOGI_JSX_CLOSING_ELEMENT,
  TogiSyntaxKind::TOGI_JSX_CLOSING_FRAGMENT,
  TogiSyntaxKind::TOGI_JSX_NAME,
  TogiSyntaxKind::TOGI_JSX_MEMBER_NAME,
  TogiSyntaxKind::TOGI_JSX_NAMESPACE_NAME,
  TogiSyntaxKind::TOGI_JSX_TEXT,
  TogiSyntaxKind::TOGI_JSX_EXPRESSION_CHILD,
  TogiSyntaxKind::TOGI_JSX_ATTRIBUTE,
  TogiSyntaxKind::TOGI_JSX_ATTRIBUTE_INITIALIZER_CLAUSE,
  TogiSyntaxKind::TOGI_JSX_EXPRESSION_ATTRIBUTE_VALUE,
  TogiSyntaxKind::TOGI_JSX_SPREAD_ATTRIBUTE,
  TogiSyntaxKind::TOGI_JSX_STRING,
  TogiSyntaxKind::TOGI_JSX_ATTRIBUTE_LIST,
  TogiSyntaxKind::TOGI_JSX_CHILD_LIST,
];

const BINARY_OP_KINDS: &[TogiSyntaxKind] = &[
  TogiSyntaxKind::STAR,
  TogiSyntaxKind::STAR2,
  TogiSyntaxKind::SLASH,
  TogiSyntaxKind::PERCENT,
  TogiSyntaxKind::PLUS,
  TogiSyntaxKind::MINUS,
  TogiSyntaxKind::L_ANGLE,
  TogiSyntaxKind::R_ANGLE,
  TogiSyntaxKind::LTEQ,
  TogiSyntaxKind::GTEQ,
  TogiSyntaxKind::EQ2,
  TogiSyntaxKind::NEQ,
  TogiSyntaxKind::AMP2,
  TogiSyntaxKind::PIPE2,
];

const ASSIGN_OP_KINDS: &[TogiSyntaxKind] = &[
  TogiSyntaxKind::EQ,
  TogiSyntaxKind::PLUS_EQ,
  TogiSyntaxKind::MINUS_EQ,
  TogiSyntaxKind::STAR_EQ,
  TogiSyntaxKind::SLASH_EQ,
  TogiSyntaxKind::PERCENT_EQ,
];

const fn is_wordlike(kind: TogiSyntaxKind) -> bool {
  matches!(
    kind,
    TogiSyntaxKind::IDENT
      | TogiSyntaxKind::FN_KW
      | TogiSyntaxKind::LET_KW
      | TogiSyntaxKind::MUT_KW
      | TogiSyntaxKind::IF_KW
      | TogiSyntaxKind::ELSE_KW
      | TogiSyntaxKind::MATCH_KW
      | TogiSyntaxKind::FOR_KW
      | TogiSyntaxKind::WHILE_KW
      | TogiSyntaxKind::BREAK_KW
      | TogiSyntaxKind::CONTINUE_KW
      | TogiSyntaxKind::IN_KW
      | TogiSyntaxKind::RETURN_KW
      | TogiSyntaxKind::STRUCT_KW
      | TogiSyntaxKind::ENUM_KW
      | TogiSyntaxKind::TYPE_KW
      | TogiSyntaxKind::EFFECT_KW
      | TogiSyntaxKind::CTL_KW
      | TogiSyntaxKind::HANDLE_KW
      | TogiSyntaxKind::WITH_KW
      | TogiSyntaxKind::IMPORT_KW
      | TogiSyntaxKind::FROM_KW
      | TogiSyntaxKind::EXPORT_KW
      | TogiSyntaxKind::DEFAULT_KW
      | TogiSyntaxKind::NEW_KW
      | TogiSyntaxKind::UNSAFE_KW
      | TogiSyntaxKind::SELF_KW
      | TogiSyntaxKind::TRUE_KW
      | TogiSyntaxKind::FALSE_KW
      | TogiSyntaxKind::AWAIT_KW
      | TogiSyntaxKind::TRY_KW
      | TogiSyntaxKind::WHERE_KW
      | TogiSyntaxKind::PUB_KW
      | TogiSyntaxKind::CLASS_KW
      | TogiSyntaxKind::IMPL_KW
      | TogiSyntaxKind::AS_KW
      | TogiSyntaxKind::JSX_IDENT
  )
}

const fn is_literal(kind: TogiSyntaxKind) -> bool {
  matches!(
    kind,
    TogiSyntaxKind::TOGI_NUMBER_LITERAL
      | TogiSyntaxKind::TOGI_STRING_LITERAL
      | TogiSyntaxKind::TOGI_RAW_STRING_LITERAL
      | TogiSyntaxKind::TOGI_MULTILINE_STRING_LITERAL
      | TogiSyntaxKind::TOGI_RAW_MULTILINE_STRING_LITERAL
      | TogiSyntaxKind::TOGI_STRING_TAIL
      | TogiSyntaxKind::TOGI_MULTILINE_STRING_TAIL
      | TogiSyntaxKind::JSX_STRING_LITERAL
  )
}

const fn is_value_end(kind: TogiSyntaxKind) -> bool {
  is_wordlike(kind)
    || matches!(
      kind,
      TogiSyntaxKind::R_PAREN
        | TogiSyntaxKind::R_BRACK
        | TogiSyntaxKind::R_CURLY
        | TogiSyntaxKind::R_ANGLE
        | TogiSyntaxKind::RANGLE2
        | TogiSyntaxKind::QUESTION
    )
    || is_literal(kind)
}

// ---------------------------------------------------------------------------
// Spacing
// ---------------------------------------------------------------------------

fn space_early(prev: &Tok, cur: &Tok) -> Option<bool> {
  use TogiSyntaxKind as K;
  if prev.kind == K::UNICODE_BOM {
    return Some(false);
  }
  if cur.kind == K::JSX_TEXT_LITERAL || prev.kind == K::JSX_TEXT_LITERAL {
    return Some(false);
  }
  if matches!(
    prev.kind,
    K::TOGI_STRING_HEAD
      | K::TOGI_MULTILINE_STRING_HEAD
      | K::TOGI_STRING_MIDDLE
      | K::TOGI_MULTILINE_STRING_MIDDLE
  ) {
    return Some(false);
  }
  if matches!(
    cur.kind,
    K::TOGI_STRING_MIDDLE
      | K::TOGI_STRING_TAIL
      | K::TOGI_MULTILINE_STRING_MIDDLE
      | K::TOGI_MULTILINE_STRING_TAIL
  ) {
    return Some(false);
  }
  if matches!(cur.kind, K::COMMA | K::SEMICOLON) {
    return Some(false);
  }
  if matches!(cur.kind, K::R_PAREN | K::R_BRACK) {
    return Some(false);
  }
  if cur.kind == K::R_CURLY {
    let jsx_brace = cur.parent.is_some_and(|kind| {
      matches!(
        kind,
        K::TOGI_JSX_EXPRESSION_CHILD
          | K::TOGI_JSX_EXPRESSION_ATTRIBUTE_VALUE
          | K::TOGI_JSX_SPREAD_ATTRIBUTE
      )
    });
    return Some(!jsx_brace && prev.kind != K::L_CURLY);
  }
  if matches!(prev.kind, K::L_PAREN | K::L_BRACK) {
    return Some(false);
  }
  if prev.kind == K::L_CURLY {
    // JSX expression braces hug their contents; other braces get a space.
    let jsx_brace = prev.parent.is_some_and(|kind| {
      matches!(
        kind,
        K::TOGI_JSX_EXPRESSION_CHILD
          | K::TOGI_JSX_EXPRESSION_ATTRIBUTE_VALUE
          | K::TOGI_JSX_SPREAD_ATTRIBUTE
      )
    });
    return Some(!jsx_brace);
  }
  if matches!(cur.kind, K::DOT | K::COLON2) {
    return Some(false);
  }
  if matches!(prev.kind, K::COLON2 | K::DOT) {
    return Some(false);
  }
  if matches!(cur.kind, K::DOT2 | K::DOT2EQ) {
    return Some(false);
  }
  if matches!(prev.kind, K::DOT2 | K::DOT2EQ | K::DOT3) {
    return Some(false);
  }
  if cur.kind == K::QUESTION {
    return Some(false);
  }
  if prev.kind == K::HASH {
    return Some(false);
  }
  if prev.kind == K::L_ANGLE && (prev.in_type || prev.in_jsx) {
    return Some(false);
  }
  if cur.kind == K::EQ && cur.in_jsx_attr_init {
    return Some(false);
  }
  if prev.kind == K::EQ && prev.in_jsx_attr_init {
    return Some(false);
  }
  if cur.kind == K::L_CURLY && cur.in_jsx && prev.kind == K::R_ANGLE {
    return Some(false);
  }
  if cur.in_jsx_attr_init
    && (cur.kind == K::L_CURLY || cur.kind == K::L_ANGLE)
    && prev.kind == K::EQ
  {
    return Some(false);
  }
  None
}

fn needs_space(prev: &Tok, cur: &Tok) -> bool {
  use TogiSyntaxKind as K;
  if let Some(space) = space_early(prev, cur) {
    return space;
  }
  if cur.kind == K::L_PAREN {
    if prev.kind == K::RETURN_KW && prev.parent == Some(K::TOGI_RETURN_CLAUSE) {
      return false;
    }
    return !(is_value_end(prev.kind) && !is_wordlike(prev.kind)
      || prev.kind == K::IDENT
      || prev.kind == K::FN_KW);
  }
  if cur.kind == K::L_BRACK {
    return !is_value_end(prev.kind);
  }
  if cur.kind == K::L_ANGLE {
    if prev.is_binary_op || ASSIGN_OP_KINDS.contains(&prev.kind) || prev.kind == K::COMMA {
      return true;
    }
    if cur.in_type || cur.in_jsx || prev.kind == K::COLON2 {
      return false;
    }
    return true;
  }
  if cur.kind == K::R_ANGLE {
    if prev.kind == K::L_ANGLE || cur.in_type || cur.in_jsx {
      return false;
    }
    return true;
  }
  if cur.kind == K::RANGLE2 || prev.kind == K::RANGLE2 {
    return true;
  }
  if cur.kind == K::SLASH && cur.in_jsx {
    return false;
  }
  if prev.kind == K::SLASH && prev.in_jsx {
    return false;
  }
  if cur.kind == K::COLON {
    return false;
  }
  if prev.kind == K::COLON {
    return !prev.in_jsx_namespace;
  }
  if prev.is_unary_op {
    return false;
  }
  if cur.in_pipe_closure && cur.is_pipe_closer {
    return false;
  }
  if prev.in_pipe_closure && prev.kind == K::PIPE && !prev.is_pipe_closer {
    return false;
  }
  if prev.is_pipe_closer {
    return true;
  }
  if prev.kind == K::COMMA {
    return true;
  }
  if prev.is_binary_op || cur.is_binary_op {
    return true;
  }
  if (prev.kind == K::PLUS && prev.parent == Some(K::TOGI_EFFECT_SUM))
    || (cur.kind == K::PLUS && cur.parent == Some(K::TOGI_EFFECT_SUM))
  {
    return true;
  }
  if ASSIGN_OP_KINDS.contains(&prev.kind) || ASSIGN_OP_KINDS.contains(&cur.kind) {
    return true;
  }
  if matches!(prev.kind, K::FAT_ARROW | K::THIN_ARROW | K::PIPE_GT)
    || matches!(cur.kind, K::FAT_ARROW | K::THIN_ARROW | K::PIPE_GT)
  {
    return true;
  }
  if prev.kind == K::PIPE || cur.kind == K::PIPE {
    return true;
  }
  if cur.kind == K::L_CURLY {
    return true;
  }
  if cur.kind == K::HASH {
    return true;
  }
  if cur.kind == K::STAR && matches!(prev.kind, K::IMPORT_KW | K::EXPORT_KW) {
    return true;
  }
  if is_value_end(prev.kind) {
    return is_wordlike(cur.kind) || is_literal(cur.kind);
  }
  // prev is an operator-ish token not covered above (e.g. `*` in a type):
  // separate wordlike neighbours, hug everything else.
  is_wordlike(cur.kind) || is_literal(cur.kind)
}

// ---------------------------------------------------------------------------
// Pairs
// ---------------------------------------------------------------------------

const fn pair_category(parent: Option<TogiSyntaxKind>) -> PairCategory {
  use TogiSyntaxKind as K;
  match parent {
    Some(K::TOGI_BLOCK_EXPRESSION) => PairCategory::Block,
    Some(K::TOGI_EFFECT_DECLARATION) => PairCategory::OpList,
    Some(K::TOGI_MATCH_EXPRESSION | K::TOGI_HANDLE_EXPRESSION) => PairCategory::Arms,
    Some(K::TOGI_TUPLE_EXPRESSION | K::TOGI_TUPLE_PATTERN | K::TOGI_TUPLE_TYPE) =>
      PairCategory::TupleList,
    Some(
      K::TOGI_RECORD_EXPRESSION
      | K::TOGI_RECORD_PATTERN
      | K::TOGI_ARRAY_EXPRESSION
      | K::TOGI_ARRAY_PATTERN
      | K::TOGI_PARAMETERS
      | K::TOGI_CALL_ARGUMENTS
      | K::TOGI_NAMED_IMPORTS
      | K::TOGI_EXPORT_NAMED_DECLARATION
      | K::TOGI_STRUCT_FIELDS
      | K::TOGI_VARIANT_FIELDS
      | K::TOGI_VARIANT_PATTERN_ARGUMENTS
      | K::TOGI_RECORD_TYPE
      | K::TOGI_FUNCTION_TYPE_PARAMETERS
      | K::TOGI_ATTRIBUTE_ARGUMENTS
      | K::TOGI_ENUM_DECLARATION,
    ) => PairCategory::CommaList,
    _ => PairCategory::Single,
  }
}

fn flat_len(toks: &[Tok], from: usize, to_exclusive: usize) -> usize {
  // Length decisions must be stable across formats: the formatter itself
  // adds trailing commas and removes `match`/`handle` arm commas, so
  // those commas are not counted (element separator commas are present
  // in both runs and are counted).
  let mut len = 0usize;
  let mut last: Option<usize> = None;
  let mut index = from;
  while index < to_exclusive {
    let tok = &toks[index];
    if tok.kind == TogiSyntaxKind::COMMA {
      let arm_separator = matches!(
        tok.parent,
        Some(
          TogiSyntaxKind::TOGI_MATCH_ARM
            | TogiSyntaxKind::TOGI_OPERATION_CLAUSE
            | TogiSyntaxKind::TOGI_RETURN_CLAUSE,
        )
      );
      let next_is_closer = toks.get(index + 1).is_some_and(|next| {
        matches!(
          next.kind,
          TogiSyntaxKind::R_PAREN | TogiSyntaxKind::R_BRACK | TogiSyntaxKind::R_CURLY
        )
      });
      if !arm_separator && !next_is_closer {
        len += 1;
      }
      index += 1;
      continue;
    }
    if let Some(prev) = last
      && needs_space(&toks[prev], tok)
    {
      len += 1;
    }
    len += tok.effective_text.chars().count();
    last = Some(index);
    index += 1;
  }
  len
}

// ---------------------------------------------------------------------------
// Formatter
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Break {
  Inline,
  Structural(usize),
  Continuation(usize),
}

fn match_pairs(toks: &mut [Tok]) -> (Vec<Pair>, HashMap<usize, usize>, HashMap<usize, usize>) {
  // Pair matching + enclosing pair per token.
  let mut pairs: Vec<Pair> = Vec::new();
  let mut opener_stack: Vec<usize> = Vec::new();
  let mut enclosing: Vec<Option<usize>> = vec![None; toks.len()];
  let mut open_to_pair: HashMap<usize, usize> = HashMap::new();
  let mut close_to_pair: HashMap<usize, usize> = HashMap::new();
  for (index, tok) in toks.iter().enumerate() {
    match tok.kind {
      TogiSyntaxKind::L_PAREN | TogiSyntaxKind::L_CURLY | TogiSyntaxKind::L_BRACK => {
        enclosing[index] = opener_stack.last().copied();
        let pair_index = pairs.len();
        pairs.push(Pair {
          open: index,
          close: usize::MAX,
          category: pair_category(tok.parent),
          multiline: false,
          empty: true,
          top_commas: Vec::new(),
          insert_trailing_comma: false,
          drop_commas: Vec::new(),
        });
        open_to_pair.insert(index, pair_index);
        opener_stack.push(pair_index);
      },
      TogiSyntaxKind::R_PAREN | TogiSyntaxKind::R_CURLY | TogiSyntaxKind::R_BRACK => {
        if let Some(pair_index) = opener_stack.pop() {
          pairs[pair_index].close = index;
          close_to_pair.insert(index, pair_index);
          enclosing[index] = Some(pair_index);
        }
      },
      _ => {
        enclosing[index] = opener_stack.last().copied();
      },
    }
  }
  for (index, enclosed) in enclosing.iter().enumerate() {
    toks[index].enclosing_pair = *enclosed;
  }
  // Top-level commas + emptiness per pair.
  for pair in &mut pairs {
    if pair.close == usize::MAX {
      continue;
    }
    let inner_depth = toks[pair.open].depth_before + 1;
    pair.empty = pair.close == pair.open + 1;
    for (offset, tok) in toks[pair.open + 1 .. pair.close].iter().enumerate() {
      if tok.kind == TogiSyntaxKind::COMMA && tok.depth_before == inner_depth {
        pair.top_commas.push(pair.open + 1 + offset);
      }
    }
  }
  (pairs, open_to_pair, close_to_pair)
}

fn finish_pairs(toks: &[Tok], pairs: &mut [Pair], block_counts: &HashMap<usize, usize>) {
  // Multiline decisions, innermost first.
  let mut order: Vec<usize> = (0 .. pairs.len()).collect();
  order.sort_by_key(|&index| pairs[index].close - pairs[index].open);
  for &pair_index in &order {
    let (open, close, category) = {
      let pair = &pairs[pair_index];
      (pair.open, pair.close, pair.category)
    };
    if close == usize::MAX {
      continue;
    }
    let has_line_comment = (open + 1 ..= close).any(|index| toks[index].has_line_comment());
    let has_multi_token = (open + 1 .. close).any(|index| toks[index].text.contains('\n'));
    let orig_multi = (open + 1 ..= close).any(|index| toks[index].leading_newlines > 0);
    let child_multi = pairs.iter().enumerate().any(|(other_index, other)| {
      other_index != pair_index && other.multiline && other.open > open && other.close < close
    });
    let boundary = toks[open].boundary_start;
    let prefix = flat_len(toks, boundary, close + 1) + INDENT * toks[open].depth_before;
    let too_long = prefix > MAX_WIDTH;
    let empty = close == open + 1;
    let stmts = block_counts.get(&open).copied().unwrap_or(0);
    let single_force = orig_multi || has_line_comment || has_multi_token || child_multi;
    let multiline = match category {
      PairCategory::Block =>
        has_line_comment
          || (!empty && (orig_multi || has_multi_token || child_multi || too_long || stmts > 1)),
      PairCategory::OpList =>
        has_line_comment || (!empty && (orig_multi || child_multi || too_long)),
      PairCategory::Arms | PairCategory::CommaList | PairCategory::TupleList =>
        has_line_comment || (!empty && (orig_multi || has_multi_token || child_multi || too_long)),
      PairCategory::Single => !empty && single_force,
    };
    // Pairs inside a template interpolation never break by width or by a
    // child's breaks: their width measurement starts at the enclosing
    // statement boundary and so counts preceding string text, and a break
    // inside a single-line interpolation would terminate the string (and
    // not round-trip). Inside a multi-line template only the original
    // layout (an original line break, or a line comment) may keep a pair
    // multiline. Commas inside interpolations are preserved as written.
    let multiline = if toks[open].in_single_line_template {
      false
    } else if toks[open].in_template_element {
      !empty && (orig_multi || has_line_comment)
    } else {
      multiline
    };
    pairs[pair_index].multiline = multiline;
    // Comma handling.
    let top_commas = pairs[pair_index].top_commas.clone();
    let ends_with_comma =
      !top_commas.is_empty() && *top_commas.last().expect("non-empty checked") == close - 1;
    let element_count = if empty {
      0
    } else if ends_with_comma {
      top_commas.len()
    } else {
      top_commas.len() + 1
    };
    if category == PairCategory::Arms && multiline {
      pairs[pair_index].drop_commas = top_commas;
    } else if matches!(category, PairCategory::CommaList | PairCategory::TupleList) {
      if multiline {
        pairs[pair_index].insert_trailing_comma =
          !empty && !ends_with_comma && !toks[close - 1].trailing_line_comment;
      } else if ends_with_comma
        && !(category == PairCategory::TupleList && element_count == 1)
        && top_commas.iter().all(|&comma| !toks[comma].has_comment())
      {
        let last = *top_commas.last().expect("non-empty checked");
        pairs[pair_index].drop_commas.push(last);
      }
    }
    if toks[open].in_template_element {
      pairs[pair_index].drop_commas.clear();
      pairs[pair_index].insert_trailing_comma = false;
    }
  }
}

struct Formatter<'a> {
  toks: Vec<Tok>,
  pairs: Vec<Pair>,
  open_to_pair: HashMap<usize, usize>,
  close_to_pair: HashMap<usize, usize>,
  eof_comments: Vec<Comment>,
  out: String,
  col: usize,
  line_pending_indent: Option<usize>,
  cur_line_level: usize,
  stmt_level: usize,
  at_line_start: bool,
  force_break: bool,
  stack: Vec<(usize, usize)>, // (pair index, opener line level)
  _source: &'a str,
}

impl<'a> Formatter<'a> {
  fn new(root: &TogiSyntaxNode, source: &'a str) -> Self {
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

  fn run(&mut self) -> String {
    let count = self.toks.len();
    for index in 0 .. count {
      if self.drop_set().contains(&index) {
        // Dropped comma: emit its comments inline so nothing is lost.
        let comments: Vec<Comment> = self.toks[index].trailing_comments.clone();
        for comment in &comments {
          self.write_space_if_needed();
          self.write_text(&comment.text);
          if comment.line {
            self.force_break = true;
          }
        }
        continue;
      }
      self.emit_token(index);
    }
    // Trailing comments (EOF leading trivia).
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
    // Exactly one trailing newline (empty input stays empty).
    while self.out.ends_with('\n') {
      self.out.pop();
    }
    if !self.out.is_empty() {
      self.out.push('\n');
    }
    std::mem::take(&mut self.out)
  }

  fn drop_set(&self) -> std::collections::HashSet<usize> {
    self
      .pairs
      .iter()
      .flat_map(|pair| pair.drop_commas.iter().copied())
      .collect()
  }

  fn write_text(&mut self, text: &str) {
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

  fn write_indent_if_pending(&mut self) {
    if let Some(level) = self.line_pending_indent.take() {
      let spaces = " ".repeat(INDENT * level);
      self.out.push_str(&spaces);
      self.col += INDENT * level;
      self.cur_line_level = level;
    }
  }

  fn write_space_if_needed(&mut self) {
    if !self.at_line_start
      && !self.out.is_empty()
      && !self.out.ends_with(' ')
      && !self.out.ends_with('\n')
    {
      self.out.push(' ');
      self.col += 1;
    }
  }

  fn newline(&mut self, level: usize, blank: bool) {
    self.out.push('\n');
    if blank {
      self.out.push('\n');
    }
    self.col = 0;
    self.line_pending_indent = Some(level);
    self.cur_line_level = level;
    self.at_line_start = true;
  }

  const fn continuation_level(&self) -> usize {
    self.stmt_level + 1
  }

  fn segment_len(&self, from: usize) -> usize {
    // Flat length of the segment starting at `from`, up to the next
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

  /// Break decision inside template interpolations. A chunk token
  /// (`}…` middle/tail) must hug the expression before it, and no break
  /// may be generated inside a single-line interpolation at all — a
  /// newline there terminates the string and the output would not
  /// re-parse. Inside a multi-line template's interpolation only breaks
  /// present in the source (and breaks forced by a line comment) are
  /// preserved; width-driven and pair-driven breaks are suppressed
  /// because their column/width accounting counts string text as code.
  const fn template_break(&self, tok: &Tok) -> Option<Break> {
    let is_template_chunk = matches!(
      tok.kind,
      TogiSyntaxKind::TOGI_STRING_MIDDLE
        | TogiSyntaxKind::TOGI_STRING_TAIL
        | TogiSyntaxKind::TOGI_MULTILINE_STRING_MIDDLE
        | TogiSyntaxKind::TOGI_MULTILINE_STRING_TAIL
    );
    if tok.in_single_line_template {
      return Some(Break::Inline);
    }
    if is_template_chunk {
      return Some(if self.force_break {
        Break::Continuation(self.continuation_level())
      } else {
        Break::Inline
      });
    }
    if tok.in_template_element {
      return Some(if self.force_break || tok.leading_newlines > 0 {
        Break::Continuation(self.continuation_level())
      } else {
        Break::Inline
      });
    }
    None
  }

  fn decide_break(&self, index: usize) -> Break {
    if index == 0 {
      return Break::Inline;
    }
    let tok = &self.toks[index];
    let prev = &self.toks[index - 1];
    if tok.kind == TogiSyntaxKind::ELSE_KW {
      return Break::Inline;
    }
    if let Some(brk) = self.template_break(tok) {
      return brk;
    }
    // Closing bracket of a multiline pair goes on its own line.
    if let Some(&pair_index) = self.close_to_pair.get(&index) {
      let pair = &self.pairs[pair_index];
      if pair.multiline && !pair.empty {
        let level = self
          .stack
          .iter()
          .find(|&&(stack_pair, _)| stack_pair == pair_index)
          .map_or(0, |&(_, level)| level);
        return Break::Structural(level);
      }
      return Break::Inline;
    }
    // First token inside a pair.
    if let Some(&pair_index) = self.open_to_pair.get(&(index - 1)) {
      let pair = &self.pairs[pair_index];
      if pair.multiline && !pair.empty {
        return Break::Structural(self.cur_line_level + 1);
      }
      return Break::Inline;
    }
    if prev.kind == TogiSyntaxKind::COMMA
      && self
        .stack
        .last()
        .is_some_and(|&(pair_index, _)| self.pairs[pair_index].multiline)
      && tok.element_list.is_some()
    {
      let level = self.stack.last().map_or(0, |&(_, level)| level + 1);
      return Break::Structural(level);
    }
    // Element / structural starts.
    if tok.element_list.is_some() || tok.structural {
      if let Some(&(pair_index, level)) = self.stack.last() {
        let pair = &self.pairs[pair_index];
        if pair.multiline {
          return Break::Structural(level + 1);
        }
        // Inside a single-line pair a nested opener may still need a break
        // for a block-relative statement; blocks are multiline when they
        // hold more than one statement, so inline is right here.
        if tok.element_list.is_some() {
          return Break::Inline;
        }
      } else {
        return Break::Structural(0);
      }
    }
    if self.force_break {
      return Break::Continuation(self.continuation_level());
    }
    // Inside a single-line pair, stay on the line.
    if let Some(&(pair_index, _)) = self.stack.last()
      && !self.pairs[pair_index].multiline
    {
      return Break::Inline;
    }
    // An item keyword after its attributes starts a new line at the
    // statement level, not a continuation line.
    if tok.leading_newlines > 0
      && prev.kind == TogiSyntaxKind::R_BRACK
      && prev.parent == Some(TogiSyntaxKind::TOGI_ATTRIBUTE)
    {
      return Break::Structural(self.stmt_level);
    }
    // Preserve an original break (continuation), except inside template
    // interpolation braces which are not real bracket pairs.
    let orig_newline = tok.leading_newlines > 0;
    if orig_newline {
      if tok.in_template {
        let inner_pair_in_template = tok.enclosing_pair.is_some_and(|pair_index| {
          let opener = self.pairs[pair_index].open;
          self.toks[opener].in_template
        });
        if !inner_pair_in_template {
          return Break::Inline;
        }
      }
      return Break::Continuation(self.continuation_level());
    }
    if let Some(brk) = self.width_break(index, tok) {
      return brk;
    }
    Break::Inline
  }

  fn width_break(&self, index: usize, tok: &Tok) -> Option<Break> {
    // Width-driven chain / pipeline breaks.
    let is_chain_op = matches!(
      tok.kind,
      TogiSyntaxKind::DOT | TogiSyntaxKind::PIPE_GT | TogiSyntaxKind::RANGLE2
    ) && !tok.in_type
      && !matches!(
        tok.parent,
        Some(
          TogiSyntaxKind::TOGI_AWAIT_EXPRESSION
            | TogiSyntaxKind::TOGI_TRY_EXPRESSION
            // A JSX tag name (`THREE.Mesh`) is one name, not a chain.
            | TogiSyntaxKind::TOGI_JSX_MEMBER_NAME
        )
      );
    let is_binary_only = tok.is_binary_op
      && matches!(
        tok.kind,
        TogiSyntaxKind::STAR
          | TogiSyntaxKind::STAR2
          | TogiSyntaxKind::SLASH
          | TogiSyntaxKind::PERCENT
          | TogiSyntaxKind::EQ2
          | TogiSyntaxKind::NEQ
          | TogiSyntaxKind::AMP2
          | TogiSyntaxKind::PIPE2
          | TogiSyntaxKind::LTEQ
          | TogiSyntaxKind::GTEQ
          | TogiSyntaxKind::R_ANGLE
      );
    if (is_chain_op || is_binary_only) && self.col + self.segment_len(index) > MAX_WIDTH {
      return Some(Break::Continuation(self.continuation_level()));
    }
    None
  }

  fn emit_token(&mut self, index: usize) {
    let tok = self.toks[index].clone();
    let prev_is_jsx_text =
      index > 0 && self.toks[index - 1].kind == TogiSyntaxKind::JSX_TEXT_LITERAL;
    let is_jsx_text = tok.kind == TogiSyntaxKind::JSX_TEXT_LITERAL;

    // JSX text is verbatim; nothing is inserted around it.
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

    // Emit leading comments.
    let cont_level = self.continuation_level();
    // Insert a trailing comma before the closer of a multiline list,
    // attached to the last element's line.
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
          if comment.line {
            // stays in break mode for the following token/comments
          }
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
        // Comments may already have moved us to a fresh line at `level`.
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

    // Stack maintenance.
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

  fn emit_trailing_comments(&mut self, index: usize) {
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
#[cfg(test)]
mod tests {
  use super::{NAME, name, togi_db_name, togi_syntax_name};

  #[test]
  fn name_is_stable() {
    assert_eq!(name(), "sumu_fmt");
    assert_eq!(NAME, "sumu_fmt");
    assert_eq!(togi_syntax_name(), "togi_syntax");
    assert_eq!(togi_db_name(), "togi_db");
  }
}
