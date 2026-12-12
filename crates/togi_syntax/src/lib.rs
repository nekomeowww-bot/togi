//! Lexer, parser, and lossless CST for `.tg` / `.tgx` sources.
//!
//! The tree types live on `biome_rowan` (ADR-0026). Syntax kinds, typed AST nodes
//! and node factories are generated from `togi.ungram`; see `togi_syntax_codegen`.

#[macro_use]
mod generated;
mod syntax;

pub use biome_rowan::{AstNode, SyntaxResult, TextRange, TextSize, TriviaPieceKind};

pub use crate::{
  generated::{node_factory as make, *},
  syntax::*,
};

/// Crate name.
pub const NAME: &str = "togi_syntax";

/// Returns the crate name.
#[must_use]
pub const fn name() -> &'static str {
  NAME
}
