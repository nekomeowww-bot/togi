use crate::{EffectTermHir, PatternId, TypeField, TypeId};

/// One function or closure parameter.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Param {
  /// The parameter name. For a pattern parameter this is a fresh
  /// placeholder (`$param<index>`, unwritable in source): the pattern
  /// itself is destructured by a synthetic `let` at the top of the body
  /// (see lowering), so resolution, types and codegen only ever see
  /// ordinary bindings.
  pub name: String,
  /// Whether declared `mut` (`mut x`).
  pub mutable: bool,
  /// The `: Type` annotation, if any, in the owning arena.
  pub ty: Option<TypeId>,
  /// The parameter pattern, when written as one, in the owning body's
  /// pattern arena. Always `None` in an item tree (signatures carry no
  /// patterns; `pattern_text` is the display form there).
  pub pattern: Option<PatternId>,
  /// The written pattern text (whitespace collapsed), for diagnostics
  /// and type dumps; `None` for a plain name parameter.
  pub pattern_text: Option<String>,
}

/// A lowered type. Only lowered far enough to resolve names: composite
/// forms keep their structure so every referenced name is checked, but
/// nothing here is type-checked.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Type {
  /// `Number`, `Array<String>`, `THREE.Mesh`: a dotted name path (first
  /// segment is the name that resolution checks) with type arguments.
  Reference {
    /// Name path segments, e.g. `["THREE", "Mesh"]`.
    names: Vec<String>,
    /// Type arguments, in the owning arena.
    args: Vec<TypeId>,
  },
  /// `(A, B)` (the unit type `()` is the empty tuple).
  Tuple(Vec<TypeId>),
  /// `{ name: String, … }`.
  Record(Vec<TypeField>),
  /// A literal type, exactly as written (`'left'`, `200`, `true`).
  Literal(String),
  /// `fn(A) -> B with Log` (the row is empty when no `with` was
  /// written: a pure function type).
  Function {
    /// Parameter types, in the owning arena.
    params: Vec<TypeId>,
    /// Return type, in the owning arena.
    ret: Option<TypeId>,
    /// The effect row terms, in the owning arena.
    effects: Vec<EffectTermHir>,
  },
  /// `A | B`.
  Union(Vec<TypeId>),
  /// `T where predicate` (ADR-0029): the inner type is kept (so its
  /// names resolve). The predicate expression itself lives in a function
  /// body's [`Body::refinements`] guards, lowered where an expression
  /// arena exists; the item tree records only the base type.
  Refined(TypeId),
  /// A type outside the lowered subset; see the source map's diagnostics.
  Unsupported {
    /// What kind of type it is, e.g. `refinement types`.
    message: String,
  },
}
