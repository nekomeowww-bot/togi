//! Lexer, parser, and lossless CST for `.tg` / `.tgx` sources.
//!
//! [`parse`] never fails and never panics: broken input produces bogus nodes and
//! diagnostics, and the tree always holds every byte of the input.
//!
//! The tree types live on `biome_rowan` and the parser on `biome_parser`
//! (ADR-0026). Syntax kinds, typed AST nodes and node factories are generated from
//! `togi.ungram`; see `togi_syntax_codegen`.

#[macro_use]
mod generated;
mod diagnostics;
mod doc_comments;
mod grammar;
mod language;
mod lexer;
mod parser;
mod token_source;

use biome_parser::{event::process, tree_sink::LosslessTreeSink};
pub use biome_rowan::{AstNode, SyntaxResult, TextRange, TextSize, TriviaPieceKind};

pub use crate::{
  diagnostics::{
    BRACE_INTERPOLATION_CODE,
    BRACE_INTERPOLATION_MESSAGE,
    EscapedSource,
    Fix,
    FixSafety,
    SyntaxDiagnostic,
    TextEdit,
    error_code_url,
    escape_terminal_controls,
    help_text,
    install_terminal_hook,
    render_report,
    render_terminal_report,
    source_span,
  },
  generated::{node_factory as make, *},
  language::*,
};

/// Which dialect a source file is written in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FileKind {
  /// `.tg`: `<` is always an operator or a generic bracket.
  Tg,
  /// `.tgx`: also accepts JSX.
  Tgx,
}

impl FileKind {
  /// The file kind for a path's extension, if it is a togi source.
  #[must_use]
  pub fn from_extension(extension: &str) -> Option<Self> {
    match extension {
      "tg" => Some(Self::Tg),
      "tgx" => Some(Self::Tgx),
      _ => None,
    }
  }
}

/// The result of parsing: a lossless tree and the problems found.
#[derive(Debug, Clone)]
pub struct Parse {
  root: TogiSyntaxNode,
  diagnostics: Vec<SyntaxDiagnostic>,
}

impl Parse {
  /// The root node of the lossless tree.
  #[must_use]
  pub fn syntax(&self) -> TogiSyntaxNode {
    self.root.clone()
  }

  /// The typed root of the tree.
  ///
  /// # Panics
  ///
  /// Never: the parser always produces a module root.
  #[must_use]
  pub fn tree(&self) -> TogiModule {
    TogiModule::unwrap_cast(self.root.clone())
  }

  /// Problems found while parsing, in source order.
  #[must_use]
  pub fn diagnostics(&self) -> &[SyntaxDiagnostic] {
    &self.diagnostics
  }

  /// Whether any problem was found.
  #[must_use]
  pub const fn has_errors(&self) -> bool {
    !self.diagnostics.is_empty()
  }
}

/// Parses `source` as the given kind of file.
#[must_use]
pub fn parse(source: &str, file_kind: FileKind) -> Parse {
  let mut parser = parser::TogiParser::new(source, file_kind);
  grammar::parse_module(&mut parser);
  let parser::Finished {
    events,
    diagnostics,
    trivia,
    mut fixes,
  } = parser.finish();
  let mut sink = LosslessTreeSink::<TogiLanguage, TogiSyntaxFactory>::new(source, &trivia);
  process(&mut sink, events, diagnostics);
  let (root, diagnostics) = sink.finish();
  let diagnostics = suppress_cascades(source, &root, diagnostics);
  let diagnostics = diagnostics
    .into_iter()
    .map(|diagnostic| {
      let mut diagnostic_fixes = Vec::new();
      if let Some(position) = fixes
        .iter()
        .position(|(range, _)| Some(*range) == diagnostic.span())
      {
        diagnostic_fixes.push(fixes.remove(position).1);
      }
      SyntaxDiagnostic::new(diagnostic, diagnostic_fixes)
    })
    .collect();
  Parse { root, diagnostics }
}

/// Boundary node kinds for cascade suppression (ADR-0008, B8): a statement,
/// item, arm or clause. A generic parse error after an earlier diagnostic
/// in the same boundary on the same line is a cascade of recovery, not a
/// second mistake, and is dropped; the same error on the next line (or in
/// the next statement) is reported. Habit diagnostics always stand.
const CASCADE_BOUNDARIES: &[TogiSyntaxKind] = &[
  TogiSyntaxKind::TOGI_LET_STATEMENT,
  TogiSyntaxKind::TOGI_RETURN_STATEMENT,
  TogiSyntaxKind::TOGI_FOR_STATEMENT,
  TogiSyntaxKind::TOGI_WHILE_STATEMENT,
  TogiSyntaxKind::TOGI_ASSIGNMENT_STATEMENT,
  TogiSyntaxKind::TOGI_EXPRESSION_STATEMENT,
  TogiSyntaxKind::TOGI_BREAK_STATEMENT,
  TogiSyntaxKind::TOGI_CONTINUE_STATEMENT,
  TogiSyntaxKind::TOGI_BOGUS_STATEMENT,
  TogiSyntaxKind::TOGI_FN_DECLARATION,
  TogiSyntaxKind::TOGI_STRUCT_DECLARATION,
  TogiSyntaxKind::TOGI_ENUM_DECLARATION,
  TogiSyntaxKind::TOGI_TYPE_ALIAS_DECLARATION,
  TogiSyntaxKind::TOGI_EFFECT_DECLARATION,
  TogiSyntaxKind::TOGI_EFFECT_ALIAS_DECLARATION,
  TogiSyntaxKind::TOGI_IMPORT_DECLARATION,
  TogiSyntaxKind::TOGI_EXPORT_NAMED_DECLARATION,
  TogiSyntaxKind::TOGI_EXPORT_ALL_DECLARATION,
  TogiSyntaxKind::TOGI_EXPORT_DEFAULT_DECLARATION,
  TogiSyntaxKind::TOGI_BOGUS_ITEM,
  TogiSyntaxKind::TOGI_MATCH_ARM,
  TogiSyntaxKind::TOGI_BOGUS_MATCH_ARM,
  TogiSyntaxKind::TOGI_OPERATION_CLAUSE,
  TogiSyntaxKind::TOGI_RETURN_CLAUSE,
  TogiSyntaxKind::TOGI_ENUM_VARIANT,
];

/// Drops generic cascade diagnostics (see [`CASCADE_BOUNDARIES`]). Habit
/// diagnostics (a message in `diagnostics::HABIT_CODES`) and the first
/// diagnostic of each (boundary, line) pair stand.
fn suppress_cascades(
  source: &str,
  root: &TogiSyntaxNode,
  diagnostics: Vec<biome_parser::diagnostic::ParseDiagnostic>,
) -> Vec<biome_parser::diagnostic::ParseDiagnostic> {
  use std::collections::BTreeSet;

  let boundaries: Vec<TextRange> = root
    .descendants()
    .filter(|node| CASCADE_BOUNDARIES.contains(&node.kind()))
    .map(|node| node.text_range_with_trivia())
    .collect();
  let line_of = |offset: u32| -> u32 {
    let end = (offset as usize).min(source.len());
    u32::try_from(source[.. end].bytes().filter(|&byte| byte == b'\n').count()).unwrap_or(u32::MAX)
  };
  let mut seen: BTreeSet<(u32, u32, u32)> = BTreeSet::new();
  let mut kept = Vec::new();
  for diagnostic in diagnostics {
    let Some(range) = diagnostic.span() else {
      kept.push(diagnostic);
      continue;
    };
    let message = diagnostic.message.to_string();
    let is_habit = diagnostics::HABIT_CODES
      .iter()
      .any(|(prefix, _)| message.starts_with(prefix));
    // The smallest boundary containing the diagnostic, if any.
    let group = boundaries
      .iter()
      .filter(|boundary| range.start() >= boundary.start() && range.end() <= boundary.end())
      .min_by_key(|boundary| u32::from(boundary.end()) - u32::from(boundary.start()))
      .map_or((u32::MAX, 0), |boundary| {
        (u32::from(boundary.start()), u32::from(boundary.end()))
      });
    let line = line_of(u32::from(range.start()));
    let key = (group.0, group.1, line);
    if !is_habit && seen.contains(&key) {
      continue;
    }
    seen.insert(key);
    kept.push(diagnostic);
  }
  kept
}

/// Crate name.
pub const NAME: &str = "togi_syntax";

/// Returns the crate name.
#[must_use]
pub const fn name() -> &'static str {
  NAME
}
