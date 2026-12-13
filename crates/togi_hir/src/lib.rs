//! HIR: the lowering of a module's CST into an item tree plus per-body
//! expression/pattern arenas, with a side table from every arena ID back to
//! its CST text range (ADR-0035: HIR stores ranges, never tree nodes, so it
//! can be `Eq + Hash` and live in salsa memos).
//!
//! This ticket lowers only the tracer subset: `fn` items (block or `= expr`
//! bodies), top-level `let` and expression statements, identifier patterns,
//! calls, member access, paths, plain string and number literals. Everything
//! else becomes a `togi/unsupported` diagnostic and an `Unsupported` HIR node,
//! never a panic. Later tickets widen the match arms in `lowering` without
//! changing these shapes.

mod lowering;

use togi_db::Diagnostic;
use togi_syntax::TextRange;

pub use crate::lowering::{function_body, module_diagnostics, module_exports, module_item_tree};

/// Index of an item within its module's item tree.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ItemId(
  /// The index.
  pub u32,
);

impl ItemId {
  /// The item at this ID in `tree`, if it exists.
  #[must_use]
  pub fn get<'a>(&self, tree: &'a ModuleItemTree) -> Option<&'a Item> {
    tree.items.get(self.index())
  }

  /// The numeric index.
  #[must_use]
  pub fn index(self) -> usize {
    usize::try_from(self.0).unwrap_or(usize::MAX)
  }
}

/// Index of an expression within a body's arena.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ExprId(
  /// The index.
  pub u32,
);

/// Index of a pattern within a body's arena.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PatternId(
  /// The index.
  pub u32,
);

/// One item of a module, in source order. Bodies are not part of the item
/// tree: `function_body` lowers them on demand, so editing a body does not
/// touch the tree its importers depend on.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Item {
  /// A top-level `fn` declaration.
  Function(FnItem),
  /// A top-level statement (`let` or expression statement).
  TopLevel(TopLevelItem),
  /// Anything the tracer subset does not lower; the diagnostic lives in
  /// [`ModuleItemTree::diagnostics`].
  Unsupported(UnsupportedItem),
}

impl Item {
  /// This item's ID.
  #[must_use]
  pub const fn id(&self) -> ItemId {
    match self {
      Self::Function(item) => item.id,
      Self::TopLevel(item) => item.id,
      Self::Unsupported(item) => item.id,
    }
  }
}

/// A `fn` declaration's signature: everything but the body.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct FnItem {
  /// The item's ID.
  pub id: ItemId,
  /// The function name.
  pub name: String,
  /// The name token's CST range, for source maps.
  pub name_range: TextRange,
  /// Parameters, in order.
  pub params: Vec<Param>,
  /// Whether declared `export`.
  pub exported: bool,
  /// The declaration's CST range.
  pub range: TextRange,
}

/// A top-level statement item.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct TopLevelItem {
  /// The item's ID.
  pub id: ItemId,
  /// The statement's CST range.
  pub range: TextRange,
}

/// An item outside the lowered subset.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct UnsupportedItem {
  /// The item's ID.
  pub id: ItemId,
  /// What kind of item it is, e.g. `struct declarations`.
  pub kind: String,
  /// The item's CST range.
  pub range: TextRange,
}

/// A module's items and names, without bodies.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ModuleItemTree {
  /// Every item in source order.
  pub items: Vec<Item>,
  /// `togi/unsupported` diagnostics for items (and `fn` headers) outside the
  /// subset, in source order.
  pub diagnostics: Vec<Diagnostic>,
}

/// A module's exported names. For this ticket: exported `fn` names only;
/// re-exports and `export { … }` arrive with module resolution.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ModuleExports {
  /// The exported names, in declaration order.
  pub names: Vec<String>,
}

/// One function parameter. (Types are lowered by later tickets; the tracer
/// subset keeps only the name.)
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Param {
  /// The parameter name.
  pub name: String,
  /// The name token's CST range, for source maps.
  pub range: TextRange,
}

/// A lowered function or top-level statement body: statements plus an
/// optional tail expression (the block's last expression, or the `= expr`
/// body), over shared expression and pattern arenas.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Body {
  /// Parameters (empty for top-level statements).
  pub params: Vec<Param>,
  /// Statements before the tail, in order.
  pub statements: Vec<Statement>,
  /// The body's result expression, if any.
  pub tail: Option<ExprId>,
  /// Expression arena; [`ExprId`] indexes it.
  pub exprs: Vec<Expr>,
  /// Pattern arena; [`PatternId`] indexes it.
  pub patterns: Vec<Pattern>,
  /// `togi/unsupported` diagnostics found while lowering this body.
  pub diagnostics: Vec<Diagnostic>,
  expr_ranges: Vec<TextRange>,
  pattern_ranges: Vec<TextRange>,
}

impl Body {
  /// An empty body (used for unsupported items).
  #[must_use]
  pub const fn empty(params: Vec<Param>) -> Self {
    Self {
      params,
      statements: Vec::new(),
      tail: None,
      exprs: Vec::new(),
      patterns: Vec::new(),
      diagnostics: Vec::new(),
      expr_ranges: Vec::new(),
      pattern_ranges: Vec::new(),
    }
  }

  /// The expression with this ID.
  ///
  /// # Panics
  ///
  /// If `id` was not minted by this body; IDs are only created by lowering.
  #[must_use]
  pub fn expr(&self, id: ExprId) -> &Expr {
    &self.exprs[id_index(id.0)]
  }

  /// The pattern with this ID.
  ///
  /// # Panics
  ///
  /// If `id` was not minted by this body; IDs are only created by lowering.
  #[must_use]
  pub fn pattern(&self, id: PatternId) -> &Pattern {
    &self.patterns[id_index(id.0)]
  }

  /// The CST range of the expression with this ID (the side table).
  ///
  /// # Panics
  ///
  /// If `id` was not minted by this body; IDs are only created by lowering.
  #[must_use]
  pub fn expr_range(&self, id: ExprId) -> TextRange {
    self.expr_ranges[id_index(id.0)]
  }

  /// The CST range of the pattern with this ID (the side table).
  ///
  /// # Panics
  ///
  /// If `id` was not minted by this body; IDs are only created by lowering.
  #[must_use]
  pub fn pattern_range(&self, id: PatternId) -> TextRange {
    self.pattern_ranges[id_index(id.0)]
  }
}

/// A statement inside a body.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Statement {
  /// `let pattern = init`.
  Let {
    /// The bound pattern.
    pattern: PatternId,
    /// The initializer expression.
    init: ExprId,
  },
  /// An expression evaluated for its side effects.
  Expr(ExprId),
  /// A statement outside the lowered subset; the diagnostic is in
  /// [`Body::diagnostics`].
  Unsupported {
    /// What kind of statement it is, e.g. `for statements`.
    message: String,
  },
}

/// A pattern in a `let`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Pattern {
  /// `name` or `mut name`.
  Bind {
    /// The bound name.
    name: String,
    /// Whether declared `mut`.
    mutable: bool,
  },
  /// `_`.
  Wildcard,
  /// A pattern outside the lowered subset; the diagnostic is in
  /// [`Body::diagnostics`].
  Unsupported {
    /// What kind of pattern it is, e.g. `tuple patterns`.
    message: String,
  },
}

/// An expression in a body arena.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Expr {
  /// A bare name.
  Name(String),
  /// A plain string literal, escapes already decoded.
  StringLiteral(String),
  /// A number literal exactly as written in source (`1_000`, `0xFF_FF`, `10n`);
  /// codegen normalizes it for JavaScript.
  NumberLiteral(String),
  /// `object.name`.
  Member {
    /// The object expression.
    object: ExprId,
    /// The member name.
    name: String,
  },
  /// `callee(args…)`.
  Call {
    /// The callee expression.
    callee: ExprId,
    /// The argument expressions, in order.
    args: Vec<ExprId>,
  },
  /// An expression outside the lowered subset; the diagnostic is in
  /// [`Body::diagnostics`]. Emission is blocked while one exists anywhere in
  /// the module, so this node never reaches JavaScript output.
  Unsupported {
    /// What kind of expression it is, e.g. `if expressions`.
    message: String,
  },
}

fn id_index(id: u32) -> usize {
  usize::try_from(id).unwrap_or(usize::MAX)
}

/// Crate name.
pub const NAME: &str = "togi_hir";

/// Returns the crate name.
#[must_use]
pub const fn name() -> &'static str {
  NAME
}

#[cfg(test)]
mod tests {
  use super::name;

  #[test]
  fn name_is_stable() {
    assert_eq!(name(), "togi_hir");
  }
}
