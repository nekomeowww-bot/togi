use crate::{ExprId, PatternId};

/// A pattern in a `let`, `for`, `if let` or `while let`.
///
/// Lowering is neutral about constructors: a bare identifier stays
/// [`Pattern::Identifier`] and a name followed by `(` or `::` stays
/// [`Pattern::PathVariant`] until name resolution classifies them (see
/// [`ResolvedBody`]). [`Pattern::Bind`] is the unambiguous binding form
/// produced for record-pattern shorthands (`{ name }`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Pattern {
  /// `name` or `mut name` as a record-pattern shorthand: always a binding.
  Bind {
    /// The bound name.
    name: String,
    /// Whether declared `mut`.
    mutable: bool,
  },
  /// A bare identifier pattern (`name`, `mut name`): resolution decides
  /// whether it binds or is a bare variant (ADR-0023's stopgap).
  Identifier {
    /// The name.
    name: String,
    /// Whether declared `mut` (always binds).
    mutable: bool,
  },
  /// `_`.
  Wildcard,
  /// `..` (only meaningful inside a tuple pattern, as a rest element).
  Rest,
  /// `(a, b)`: elements destructure by index.
  Tuple(
    /// The sub-patterns, in order.
    Vec<PatternId>,
  ),
  /// `[a, b]`, `[first, ..rest]`: elements destructure by index, a `..rest`
  /// element takes the slice between the elements around it.
  Array(
    /// The elements, in order.
    Vec<ArrayPatternElement>,
  ),
  /// `p | q`: matches when any alternative matches; every alternative must
  /// bind the same names (checked by resolution).
  Or(
    /// The alternatives, in order.
    Vec<PatternId>,
  ),
  /// `1..5` / `1..=5`: literal range endpoints (resolution/codegen treat
  /// non-literal endpoints as always-matching bounds, a case the parser
  /// already diagnoses).
  Range {
    /// The start endpoint pattern.
    start: PatternId,
    /// The end endpoint pattern.
    end: PatternId,
    /// Whether the end is included (`..=`).
    inclusive: bool,
  },
  /// `{ key: renamed, .. }`: fields destructure by key.
  Record {
    /// The field patterns, in order (`..` is not a field).
    fields: Vec<RecordPatternField>,
    /// Whether a `..` rest element was written (remaining fields ignored).
    has_rest: bool,
  },
  /// A literal pattern (`1`, `-1`, `'a'`, `true`); matches by equality.
  Literal(LiteralPattern),
  /// A path pattern (`Circle(r)`, `Rect { width, height }`,
  /// `Shape::Empty`, `Some(x)`, `String(s)`, `Number::NaN`): resolution
  /// classifies it as a constructor pattern, a type-test pattern
  /// (ADR-0019) or a numeric constant (ADR-0025).
  PathVariant {
    /// The path segments as written (`["Shape", "Circle"]`).
    segments: Vec<String>,
    /// The written fields, in order (`..` is not a field).
    fields: Vec<PathVariantField>,
    /// Whether a `(…)` or `{ … }` argument list was written
    /// (distinguishes `Number::NaN` from `Number::NaN()`).
    has_arguments: bool,
    /// Whether the fields were written in braces (`Rect { width }`)
    /// rather than parentheses (`Circle(r)`): named-field patterns use
    /// braces, a single unnamed field parentheses (ADR-0021).
    brace_fields: bool,
    /// Whether a `..` rest element was written (`Rect { width, .. }`).
    has_rest: bool,
  },
  /// A pattern outside the lowered subset; the diagnostic is in
  /// [`BodySourceMap::diagnostics`].
  Unsupported {
    /// What kind of pattern it is, e.g. `variant patterns`.
    message: String,
  },
}

/// One element of an array pattern.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ArrayPatternElement {
  /// A plain element pattern.
  Pattern(
    /// The sub-pattern.
    PatternId,
  ),
  /// A `..rest` element (the pattern is `None` for a bare `..`): takes the
  /// slice between the elements before and after it.
  Rest(
    /// The rest target pattern, if one was written.
    Option<PatternId>,
  ),
}

/// One written field of a [`Pattern::PathVariant`], before resolution.
///
/// An explicit `name: pattern` field carries its name; any other field
/// (punned, positional, nested) carries `None` and resolution later
/// assigns it to a declared field of the constructor it resolves to.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PathVariantField {
  /// The written field name (`width: w`), if any.
  pub name: Option<String>,
  /// The field's pattern.
  pub pattern: PatternId,
}

/// A resolved variant/struct pattern.
///
/// Its target plus the sub-patterns for the fields that were written
/// (punned, positional, renamed or nested; a `..` rest simply leaves
/// fields out). Produced by name resolution ([`ResolvedPattern`]),
/// not by lowering.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct VariantPatternInfo {
  /// The constructor this pattern matches.
  pub target: ConstructorTarget,
  /// The field patterns, in writing order.
  pub fields: Vec<VariantPatternField>,
}

/// One field of a variant pattern.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct VariantPatternField {
  /// The runtime key to extract from the subject, or `None` when the
  /// field is the subject itself (a newtype struct, `Some(x)`).
  pub key: Option<String>,
  /// The pattern the field's value matches against.
  pub pattern: PatternId,
}

/// A qualified numeric constant matched in a pattern (ADR-0025).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NumberConstant {
  /// `Number::NaN`: matches only `NaN` (`SameValueZero`).
  NaN,
  /// `Number::Infinity`: matches only `Infinity`.
  Infinity,
}

/// What kind of constructor a [`ConstructorTarget`] describes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ConstructorKind {
  /// A `struct` name: an object literal, or the bare value for a
  /// one-field (newtype) struct (ADR-0021).
  Struct,
  /// A user `enum` variant: a string, or `{ tag: 'Name', … }` (ADR-0020).
  Variant,
  /// `Some(x)`: the value itself (ADR-0015).
  Some,
  /// `None`: `undefined` (ADR-0015).
  None,
  /// `Ok(x)`: `{ ok: true, value: x }` (ADR-0015).
  Ok,
  /// `Err(e)`: `{ ok: false, error: e }` (ADR-0015).
  Err,
}

/// A resolved constructor target, with everything codegen needs to emit
/// the runtime representation and to extract pattern fields: the
/// declared field names in order (`None` for a bare field type).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ConstructorTarget {
  /// Which representation this constructor has.
  pub kind: ConstructorKind,
  /// The owning `enum` name (`""` for a struct and for `Option`/`Result`
  /// built-ins, whose `kind` already says which).
  pub enum_name: String,
  /// The struct or the variant name (`Some`, `Ok`, …).
  pub name: String,
  /// The discriminant key for a user variant with data (`type` unless
  /// `#[tag('…')]` says otherwise); `""` for other kinds.
  pub tag: String,
  /// Declared fields, in order; `None` for a bare field type.
  pub fields: Vec<Option<String>>,
  /// Struct-level `#[invariant(...)]` predicate texts (ADR-0029),
  /// empty for enums and built-ins.
  pub invariants: Vec<String>,
}

/// One argument of a call, positional or named (`radius: 1`). Named
/// arguments are part of the neutral form; resolution allows them only
/// on constructor calls.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum CallArg {
  /// A positional argument.
  Positional(ExprId),
  /// A spread argument (`f(...args)`).
  Spread(ExprId),
  /// A named argument (`radius: 1`).
  Named {
    /// The field name.
    key: String,
    /// The argument expression.
    value: ExprId,
  },
}

/// One field of a record pattern.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RecordPatternField {
  /// The field key (decoded, e.g. `Content-Type`).
  pub key: String,
  /// The pattern the field's value matches against.
  pub pattern: PatternId,
}

/// A literal pattern's value.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum LiteralPattern {
  /// A string literal, escapes already decoded.
  String(String),
  /// A number literal exactly as written, with a leading `-` if written
  /// (`-1`, `0xFF`, `1_000`).
  Number(String),
  /// `true` / `false`.
  Bool(bool),
}
