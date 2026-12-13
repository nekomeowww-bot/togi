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
    Fix,
    SyntaxDiagnostic,
    TextEdit,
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

/// Crate name.
pub const NAME: &str = "togi_syntax";

/// Returns the crate name.
#[must_use]
pub const fn name() -> &'static str {
  NAME
}
