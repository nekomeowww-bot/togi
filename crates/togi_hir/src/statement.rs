use crate::{BinaryOp, ExprId, PatternId, TypeId};

/// A statement inside a body (or a block).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Statement {
  /// `let pattern: Type = init` and `let pattern = init else { … }`.
  Let {
    /// The bound pattern.
    pattern: PatternId,
    /// The initializer expression.
    init: ExprId,
    /// The `: Type` annotation, if any, in the body's type arena.
    ty: Option<TypeId>,
    /// The `else { … }` block (a [`Expr::Block`] expression), if any. Its
    /// scope does not include the pattern's bindings.
    else_block: Option<ExprId>,
  },
  /// `target = value`, or a compound `target += value` (`-=`, `*=`, `/=`,
  /// `%=`). The target reuses the expression arena; resolution decides
  /// whether it may be assigned to.
  Assign {
    /// The target expression (a member or index expression).
    target: ExprId,
    /// The arithmetic operator of a compound assignment; `None` for `=`.
    operator: Option<BinaryOp>,
    /// The assigned value.
    value: ExprId,
  },
  /// An expression evaluated for its side effects.
  Expr(ExprId),
  /// `return` / `return value`.
  Return(Option<ExprId>),
  /// `break`.
  Break,
  /// `continue`.
  Continue,
  /// A local `fn` declaration (ticket 04): hoisted within its block,
  /// callable before its line and mutually recursive with sibling
  /// local `fn`s. `definition` is a [`Expr::Closure`] expression (its
  /// `return_type` carries the written `-> Type`, if any) in the same
  /// arena; emission writes it as a nested JS `function` declaration.
  LocalFn {
    /// The function's name.
    name: String,
    /// The closure expression holding params, return type and body.
    definition: ExprId,
  },
  /// `for pattern in iterable { … }`.
  For {
    /// The loop-variable pattern.
    pattern: PatternId,
    /// What is iterated.
    iterable: ForIterable,
    /// The loop body, a [`Expr::Block`] expression.
    body: ExprId,
  },
  /// `while cond { … }` / `while let pattern = expr { … }`.
  While {
    /// The loop condition.
    condition: IfCondition,
    /// The loop body, a [`Expr::Block`] expression.
    body: ExprId,
  },
  /// A statement outside the lowered subset; the diagnostic is in
  /// [`BodySourceMap::diagnostics`].
  Unsupported {
    /// What kind of statement it is, e.g. `handle statements`.
    message: String,
  },
}

/// What a `for` statement iterates.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ForIterable {
  /// An arbitrary iterable expression.
  Expr(ExprId),
  /// `start..end` / `start..=end`: a counting loop (ADR-0008); both bounds
  /// are expressions.
  Range {
    /// The inclusive start bound.
    start: ExprId,
    /// The end bound (exclusive for `..`, inclusive for `..=`).
    end: ExprId,
    /// Whether the end bound is included (`..=`).
    inclusive: bool,
  },
}

/// The condition of an `if` or `while`: a plain expression, or
/// `let pattern = expr` (an `if let` / `while let`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum IfCondition {
  /// A plain boolean expression.
  Expr(ExprId),
  /// `let pattern = value`: binds on a match; non-matching patterns take
  /// the `else` branch (or end a `while let` loop).
  Let {
    /// The pattern to match.
    pattern: PatternId,
    /// The subject expression.
    value: ExprId,
  },
}
