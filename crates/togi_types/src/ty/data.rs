use super::{DeclKey, EffectRow, RowTail, Type};

/// One interned type shape. See [`Type`] for the handle.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum TypeData {
  /// `Never`: the type of `panic`, `return`, `break`, …
  Never,
  /// `Unknown`: untrusted values (ADR-0004). Accepts any argument, but a
  /// value of type `Unknown` fits nothing else without narrowing.
  Unknown,
  /// `Extern`: the interim type of everything that comes from JavaScript
  /// (globals, npm imports, members of extern values) until ADR-0019's
  /// shadow-TypeScript checking lands. Assignable to and from any type
  /// with no diagnostic — the documented hole.
  Extern,
  /// `()`.
  Unit,
  /// `Bool`.
  Bool,
  /// `Number`.
  Number,
  /// `Int`: a qualifier on `Number` (ADR-0017). An `Int` is usable where
  /// a `Number` is expected; the reverse needs a conversion.
  Int,
  /// `BigInt`.
  BigInt,
  /// `String`.
  Str,
  /// `Array<T>`.
  Array(Box<Type>),
  /// `Map<K, V>`.
  Map(Box<Type>, Box<Type>),
  /// `Set<T>`.
  Set(Box<Type>),
  /// `Promise<T>`.
  Promise(Box<Type>),
  /// `(A, B)` — a tuple type (the unit type is [`TypeData::Unit`]).
  Tuple(Vec<Type>),
  /// `fn(A, B) -> R with Log`: the effect row is checked (ADR-0007).
  Function {
    /// Parameter types, in order.
    params: Vec<Type>,
    /// The return type.
    ret: Box<Type>,
    /// The function's effect row.
    effects: EffectRow,
  },
  /// `{ name: String, … }` with a [`RowTail`].
  Record {
    /// Fields in declaration order.
    fields: Vec<(String, Type)>,
    /// Closed, open, or a row variable.
    tail: RowTail,
  },
  /// A nominal application: a `struct`/`enum` declaration (or the core
  /// `Option`/`Result`) with generic arguments.
  Nominal {
    /// The declaration this application is of.
    decl: DeclKey,
    /// The declared name (for printing; the identity is `decl`).
    name: String,
    /// Generic arguments, in declaration order.
    args: Vec<Type>,
  },
  /// A generic parameter of a declaration: `owner` is
  /// `module path#item name`, `index` its position. Rigid while
  /// checking the declaring item; instantiated to a fresh variable at
  /// each use.
  Param {
    /// The declaring item's owner key.
    owner: String,
    /// The parameter's index within the declaration.
    index: u32,
    /// The written name (`T`), for printing.
    name: String,
  },
  /// An inference variable (internal to body checking).
  Var(u32),
  /// A literal type exactly as written (`'left'`, `200`, `true`); these
  /// only matter as members of a literal union.
  Literal(String),
  /// `A | B`: written unions (literal unions in practice; general unions
  /// from annotations are kept as written).
  Union(Vec<Type>),
}
