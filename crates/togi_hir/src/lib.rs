//! HIR: the lowering of a module's CST into an item tree plus per-body
//! expression/pattern/type arenas (ADR-0035: HIR stores only position-free
//! data, never tree nodes or text ranges, so it can be `Eq + Hash`, live in
//! salsa memos, and be backdated when an edit only shifts text).
//!
//! Every CST position lives in a sibling source map:
//! [`module_item_tree_with_source_map`] returns a [`ModuleItemTree`] plus a
//! [`ModuleItemTreeSourceMap`], `function_body_with_source_map` returns a
//! [`Body`] plus a [`BodySourceMap`], and the plain queries
//! (`module_item_tree`, `function_body`) project the position-free half. An
//! edit that only adds a comment above a function therefore leaves the plain
//! results equal and salsa backdates everything downstream of them; only
//! consumers of the source maps (diagnostics, codegen spans) re-run.
//!
//! The lowered subset is still growing by ticket: `fn` items (block or
//! `= expr` bodies), parameters with type annotations, closures with both
//! body forms, blocks/`let`-`else`/`for`/`while`/`break`/`continue`/
//! `return` statements, all binary/unary operators and `|>`, plain and
//! interpolated strings, all number literal forms, booleans, records,
//! arrays, tuples, `if`/`unsafe` expressions, `new`, index access, tuple/
//! record/literal patterns, top-level `let`/assignment/expression
//! statements, and the type level (`struct`/`enum`/alias declarations,
//! imports) far enough to resolve names. Struct/enum construction and
//! matching (including the built-in `Option`/`Result`), `match`, `?`,
//! `.try` and `.await` are lowered.
//! Everything else becomes a `togi/unsupported` diagnostic (in the relevant
//! source map) and an `Unsupported` HIR node, never a panic.

mod lowering;
mod resolution;

use togi_db::Diagnostic;
use togi_syntax::TextRange;

pub use crate::{
  lowering::{
    function_body,
    function_body_with_source_map,
    module_diagnostics,
    module_exports,
    module_item_tree,
    module_item_tree_with_source_map,
  },
  resolution::{BUILTIN_TYPES, JS_GLOBALS, resolve_body, resolve_module},
};

/// Index of an item within its module's item tree.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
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
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ExprId(
  /// The index.
  pub u32,
);

impl ExprId {
  /// The numeric index.
  #[must_use]
  pub fn index(self) -> usize {
    usize::try_from(self.0).unwrap_or(usize::MAX)
  }
}

/// Index of a pattern within a body's arena.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PatternId(
  /// The index.
  pub u32,
);

impl PatternId {
  /// The numeric index.
  #[must_use]
  pub fn index(self) -> usize {
    usize::try_from(self.0).unwrap_or(usize::MAX)
  }
}

/// Index of a type within a type arena (the item tree's or a body's).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TypeId(
  /// The index.
  pub u32,
);

impl TypeId {
  /// The numeric index.
  #[must_use]
  pub fn index(self) -> usize {
    usize::try_from(self.0).unwrap_or(usize::MAX)
  }
}

/// One item of a module, in source order. Bodies are not part of the item
/// tree: `function_body` lowers them on demand, so editing a body does not
/// touch the tree its importers depend on.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Item {
  /// A top-level `fn` declaration.
  Function(FnItem),
  /// A top-level statement (`let`, assignment or expression statement).
  TopLevel(TopLevelItem),
  /// An `import` declaration. Its bindings are recorded for name resolution
  /// and checked and emitted against the target module (ADR-0031).
  Import(ImportItem),
  /// An `export { … }` declaration, exporting local names or re-exporting
  /// them from another module (`source` is set for the re-export form).
  ExportNamed(ExportNamedItem),
  /// An `export * …` declaration (`name` is set for `export * as ns`).
  ExportAll(ExportAllItem),
  /// An `export default expr` declaration (ADR-0018); the expression is
  /// its body (see `function_body`).
  ExportDefault(ExportDefaultItem),
  /// A `struct` declaration. Erased from JavaScript; construction is a
  /// neutral call/path form that name resolution classifies (see
  /// [`ResolvedBody`]).
  Struct(StructItem),
  /// An `enum` declaration. Erased from JavaScript; variants are neutral
  /// call/path forms that name resolution classifies (ADR-0020/0021).
  Enum(EnumItem),
  /// A `type` alias declaration.
  TypeAlias(TypeAliasItem),
  /// An `effect` declaration (ADR-0016): its operations are values in
  /// the module's value namespace.
  Effect(EffectItem),
  /// An `effect alias` declaration (`effect App = Async + Log`).
  EffectAlias(EffectAliasItem),
  /// Anything not lowered yet; the diagnostic lives in
  /// [`ModuleItemTreeSourceMap::diagnostics`].
  Unsupported(UnsupportedItem),
}

impl Item {
  /// This item's ID.
  #[must_use]
  pub const fn id(&self) -> ItemId {
    match self {
      Self::Function(item) => item.id,
      Self::TopLevel(item) => item.id,
      Self::Import(item) => item.id,
      Self::ExportNamed(item) => item.id,
      Self::ExportAll(item) => item.id,
      Self::ExportDefault(item) => item.id,
      Self::Struct(item) => item.id,
      Self::Enum(item) => item.id,
      Self::TypeAlias(item) => item.id,
      Self::Effect(item) => item.id,
      Self::EffectAlias(item) => item.id,
      Self::Unsupported(item) => item.id,
    }
  }
}

/// A `fn` declaration's signature: everything but the body.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct FnItem {
  /// The item's ID.
  pub id: ItemId,
  /// The function name (the method name for a method declaration).
  pub name: String,
  /// The `Type::` receiver when this is a method or associated
  /// function declaration (`fn Type::name(…)`); `None` for a plain
  /// function.
  pub receiver: Option<MethodReceiver>,
  /// Parameters, in order. Their type annotations index the item tree's
  /// type arena.
  pub params: Vec<Param>,
  /// Whether declared `export`.
  pub exported: bool,
  /// The `->` return type, if any.
  pub return_type: Option<TypeId>,
  /// The declared effect row (`with …`), if written; its type
  /// arguments index the item tree's type arena.
  pub effects: Option<Vec<EffectTermHir>>,
  /// Generic parameter names (`<T, E>`), which bind in the type namespace
  /// for this item's signature and body.
  pub generic_params: Vec<String>,
  /// Whether declared `#[test]` (ADR-0032): a test function, omitted
  /// from normal emission and emitted by `togi test`.
  pub is_test: bool,
}

/// The built-in derives a `#[derive(...)]` attribute requested
/// (ADR-0009): a fixed set, no user-defined derives.
#[allow(
  clippy::struct_excessive_bools,
  reason = "four independent derive traits, one flag each"
)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct DeriveFlags {
  /// `Eq`: structural `==`/`!=`.
  pub eq: bool,
  /// `Inspect`: `Type::inspect(value) -> String`.
  pub inspect: bool,
  /// `Decode`: `Type::decode(raw) -> Result<Type, String>`.
  pub decode: bool,
  /// `Encode`: `Type::encode(value) -> Unknown`.
  pub encode: bool,
}

impl FnItem {
  /// Whether this item is a method or associated function declaration.
  #[must_use]
  pub const fn is_method(&self) -> bool {
    self.receiver.is_some()
  }

  /// Whether the first parameter is `self` (a method, as opposed to an
  /// associated function without a receiver value).
  #[must_use]
  pub fn has_self(&self) -> bool {
    self.receiver.is_some()
      && self
        .params
        .first()
        .is_some_and(|param| param.name == "self")
  }

  /// The JavaScript name of this item: the plain name for a function,
  /// `Type$name` for a method (the provisional emission shape of ADR-0005).
  #[must_use]
  pub fn js_name(&self) -> String {
    self.receiver.as_ref().map_or_else(
      || self.name.clone(),
      |receiver| format!("{}${}", receiver.base_name(), self.name),
    )
  }

  /// Whether this item is exported from its module as a JavaScript
  /// value: a plain `export fn`, an `export fn Type::name`, or any
  /// method (exported or not) of an exported type — an exported
  /// type's methods are exported under their `Type$name` name.
  #[must_use]
  pub fn is_exported_value(&self, tree: &ModuleItemTree) -> bool {
    if self.is_method() {
      let type_exported = self.receiver.as_ref().is_some_and(|receiver| {
        let base = receiver.base_name();
        tree.items.iter().any(|item| match item {
          Item::Struct(item) => item.name == base && item.exported,
          Item::Enum(item) => item.name == base && item.exported,
          _ => false,
        })
      });
      self.exported || type_exported
    } else {
      self.exported
    }
  }
}

/// The `Type::` receiver of a method declaration (`fn Type::name(…)`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct MethodReceiver {
  /// The receiver type as written, in the item tree's type arena
  /// (a reference type: `Pair`, `Pair<T>`, …).
  pub ty: TypeId,
  /// The receiver's name path segments as written (`["Pair"]`,
  /// `["shapes", "Shape"]`).
  pub names: Vec<String>,
  /// The receiver's written type arguments, in the item tree's arena.
  pub args: Vec<TypeId>,
}

impl MethodReceiver {
  /// The receiver type's (last) name segment as written.
  #[must_use]
  pub fn base_name(&self) -> &str {
    self.names.last().map_or("", String::as_str)
  }

  /// Whether the receiver names a generic type with no written type
  /// arguments (`fn Pair::swap(…)`), in which case the type's own
  /// parameters are in scope for the method.
  #[must_use]
  pub const fn has_written_args(&self) -> bool {
    !self.args.is_empty()
  }
}

/// A top-level statement item.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct TopLevelItem {
  /// The item's ID.
  pub id: ItemId,
}

/// One local binding an `import` introduces.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ImportBinding {
  /// The exported name in the source module (`default` for a default
  /// import, `*` for a namespace import).
  pub imported: String,
  /// The local name the binding is usable under (the alias if renamed).
  pub local: String,
  /// Which import form introduced it.
  pub kind: ImportBindingKind,
}

/// Which `import` form introduced a binding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ImportBindingKind {
  /// `import Name from '…'`.
  Default,
  /// `import { name } from '…'`.
  Named,
  /// `import * as Name from '…'`.
  Namespace,
}

/// An `import` declaration. Imports bind in both namespaces (ADR-0023).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ImportItem {
  /// The item's ID.
  pub id: ItemId,
  /// The local bindings, in source order (empty for a side-effect import).
  pub bindings: Vec<ImportBinding>,
  /// The module specifier text, decoded, e.g. `./a.tg`.
  pub source: Option<String>,
}

/// One specifier of an `export { … }` declaration.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ExportSpecifierItem {
  /// The local name, or the name imported from the source module for a
  /// re-export (`default` included).
  pub name: String,
  /// The exported name (`as …`), or `None` when it is `name` itself.
  pub alias: Option<String>,
}

impl ExportSpecifierItem {
  /// The exported name: the alias when written, else `name`.
  #[must_use]
  pub fn exported(&self) -> &str {
    self.alias.as_deref().unwrap_or(&self.name)
  }
}

/// An `export { … }` declaration (ADR-0018).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ExportNamedItem {
  /// The item's ID.
  pub id: ItemId,
  /// The specifiers, in source order.
  pub specifiers: Vec<ExportSpecifierItem>,
  /// The re-export source, decoded, when written (`from '…'`).
  pub source: Option<String>,
}

/// An `export * …` declaration (ADR-0018).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ExportAllItem {
  /// The item's ID.
  pub id: ItemId,
  /// The namespace name for `export * as ns from '…'`.
  pub name: Option<String>,
  /// The module specifier text, decoded.
  pub source: Option<String>,
}

/// An `export default expr` declaration (ADR-0018).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ExportDefaultItem {
  /// The item's ID.
  pub id: ItemId,
}

/// A `struct` declaration.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct StructItem {
  /// The item's ID.
  pub id: ItemId,
  /// The struct name.
  pub name: String,
  /// Whether declared `export`.
  pub exported: bool,
  /// Generic parameter names.
  pub generic_params: Vec<String>,
  /// Fields, in declaration order; a bare field type (newtype) has no name.
  pub fields: Vec<TypeField>,
  /// The `#[derive(...)]` traits requested on this struct.
  pub derives: DeriveFlags,
}

/// An `enum` declaration.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct EnumItem {
  /// The item's ID.
  pub id: ItemId,
  /// The enum name.
  pub name: String,
  /// Whether declared `export`.
  pub exported: bool,
  /// Generic parameter names.
  pub generic_params: Vec<String>,
  /// The discriminant key for variants with data: `type` by default, or
  /// the `#[tag('…')]` argument (ADR-0020).
  pub tag: String,
  /// Variants, in declaration order.
  pub variants: Vec<EnumVariant>,
  /// The `#[derive(...)]` traits requested on this enum.
  pub derives: DeriveFlags,
}

/// One enum variant.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct EnumVariant {
  /// The variant name.
  pub name: String,
  /// Fields, in declaration order; a bare field type has no name.
  pub fields: Vec<TypeField>,
}

/// One named-or-bare field of a `struct` or enum variant.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct TypeField {
  /// The field name, if written (`x: Number`).
  pub name: Option<String>,
  /// The field's type, in the owning arena.
  pub ty: TypeId,
}

/// A `type` alias declaration.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct TypeAliasItem {
  /// The item's ID.
  pub id: ItemId,
  /// The alias name.
  pub name: String,
  /// Whether declared `export`.
  pub exported: bool,
  /// Generic parameter names.
  pub generic_params: Vec<String>,
  /// The aliased type, in the item tree's type arena.
  pub ty: TypeId,
}

/// One term of an effect row as written (`Log`, `State<String>`, or the
/// effect variable `e`): a name with type arguments in the owning
/// arena. Lowering is neutral about what the name resolves to.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct EffectTermHir {
  /// The effect name (or lowercase effect variable) as written.
  pub name: String,
  /// Type arguments, in the owning arena.
  pub args: Vec<TypeId>,
}

/// An `effect` declaration (ADR-0016).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct EffectItem {
  /// The item's ID.
  pub id: ItemId,
  /// The effect name.
  pub name: String,
  /// Whether declared `export` (the effect and its operations are
  /// exported).
  pub exported: bool,
  /// Generic parameter names (`<S>`) if the effect is generic.
  pub generic_params: Vec<String>,
  /// Operations, in declaration order.
  pub operations: Vec<EffectOperation>,
}

/// One operation of an [`EffectItem`]: a `fn` operation (plain handler
/// clause) or a `ctl` operation (one-shot `resume`, ADR-0016).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct EffectOperation {
  /// The operation name (a value in the module's value namespace).
  pub name: String,
  /// Whether declared `ctl`.
  pub ctl: bool,
  /// Parameters, in order; their types index the item tree's arena.
  pub params: Vec<Param>,
  /// The `->` return type, if any.
  pub return_type: Option<TypeId>,
}

/// An `effect alias` declaration (`effect App = Async + Js + Log`,
/// ADR-0007), expanded where used.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct EffectAliasItem {
  /// The item's ID.
  pub id: ItemId,
  /// The alias name.
  pub name: String,
  /// Whether declared `export`.
  pub exported: bool,
  /// Generic parameter names (`<S>`), if the alias is generic.
  pub generic_params: Vec<String>,
  /// The aliased row terms, in the item tree's arena.
  pub effects: Vec<EffectTermHir>,
}

/// An item outside the lowered subset.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct UnsupportedItem {
  /// The item's ID.
  pub id: ItemId,
  /// What kind of item it is, e.g. `struct declarations`.
  pub kind: String,
}

/// A module's items and names, without bodies and without any CST positions.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ModuleItemTree {
  /// Every item in source order.
  pub items: Vec<Item>,
  /// The module's type arena; item signatures reference it by [`TypeId`].
  pub types: Vec<Type>,
}

impl ModuleItemTree {
  /// The type with this ID.
  ///
  /// # Panics
  ///
  /// If `id` was not minted by this tree's lowering.
  #[must_use]
  pub fn ty(&self, id: TypeId) -> &Type {
    &self.types[id_index(id.0)]
  }
}

/// A module item tree plus its source map: the full result of lowering a
/// module's items.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ModuleItemTreeWithSourceMap {
  /// The position-free item tree.
  pub tree: ModuleItemTree,
  /// Every CST position the tree was lowered from.
  pub source_map: ModuleItemTreeSourceMap,
}

/// All CST positions for a module's items, parallel to the item tree.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ModuleItemTreeSourceMap {
  /// `togi/unsupported` diagnostics for items (and `fn` headers) outside the
  /// subset, in source order.
  pub diagnostics: Vec<Diagnostic>,
  /// Per-item positions, parallel to [`ModuleItemTree::items`].
  pub items: Vec<ItemSourceMap>,
  /// CST ranges of the item tree's type arena, parallel to
  /// [`ModuleItemTree::types`]. A reference type's range is its first name
  /// token, which is where unresolved-type diagnostics point.
  pub type_ranges: Vec<TextRange>,
}

impl ModuleItemTreeSourceMap {
  /// The positions of the item with this ID.
  ///
  /// # Panics
  ///
  /// If `id` was not minted by this tree's lowering.
  #[must_use]
  pub fn item(&self, id: ItemId) -> &ItemSourceMap {
    &self.items[id.index()]
  }

  /// The CST range of the type with this ID.
  ///
  /// # Panics
  ///
  /// If `id` was not minted by this tree's lowering.
  #[must_use]
  pub fn type_range(&self, id: TypeId) -> TextRange {
    self.type_ranges[id_index(id.0)]
  }
}

/// The CST positions of one item.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct ItemSourceMap {
  /// The whole declaration's range.
  pub range: TextRange,
  /// The declared name token's range (`fn`/`struct`/`enum`/`type` items).
  pub name: Option<TextRange>,
  /// The `Type` of a method receiver (`fn Type::name`), for receiver
  /// diagnostics; `None` for non-methods.
  pub receiver: Option<TextRange>,
  /// Parameter name ranges, parallel to the item's parameters.
  pub params: Vec<TextRange>,
  /// Generic parameter name ranges, parallel to the item's generic params.
  pub generic_params: Vec<TextRange>,
  /// Imported local-name ranges, parallel to the item's import bindings.
  pub imports: Vec<TextRange>,
  /// Exported specifier name ranges, parallel to an `export { … }` item's
  /// specifiers (the imported/local name token).
  pub specifiers: Vec<TextRange>,
  /// The module source string's range, for an import or re-export item.
  pub source: Option<TextRange>,
  /// Field-name ranges of a `struct`/`enum` item: one inner vec per
  /// variant for an enum (parallel to its variants' fields), one inner
  /// vec for a struct. A bare field's range is the whole field.
  pub field_ranges: Vec<Vec<TextRange>>,
  /// The declared effect row's whole range (`with …`) of a `fn` item,
  /// when written.
  pub effects: Option<TextRange>,
  /// The range of the last signature element written before an effect
  /// row would go (the return type, else the parameters) of a `fn`
  /// item: the missing-effects fix inserts after it.
  pub signature_tail: Option<TextRange>,
  /// The `#[tag('…')]` string token's range, when the item is an enum
  /// with an explicit tag.
  pub tag: Option<TextRange>,
}

/// A module's exported names, fully expanded through re-exports
/// (`module_exports` below). Position-free like the rest of HIR, so an
/// edit to a body leaves it equal and salsa backdates its importers.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct ModuleExports {
  /// Every exported name (value and type, `default` included), in the
  /// order they were brought in, without duplicates.
  pub names: Vec<String>,
  /// The exported names that carry a JavaScript value: `fn`s, top-level
  /// `let`s, `export default` expressions, and re-exports of those.
  /// Type declarations are erased from `.js`, so they are not here.
  pub value_names: Vec<String>,
  /// The exported names that carry a type: `struct`/`enum` names and
  /// type aliases (and re-exports of those).
  pub type_names: Vec<String>,
  /// Whether an `export *` (or an unresolved target) may bring in names
  /// this table cannot list; importers then skip the missing-export
  /// check for names not found above.
  pub has_unknown_star: bool,
}

impl ModuleExports {
  /// Whether `name` is exported by this module in either namespace.
  #[must_use]
  pub fn exports(&self, name: &str) -> bool {
    self.has_unknown_star || self.names.iter().any(|exported| exported == name)
  }

  /// Whether `name` is exported as a JavaScript value.
  #[must_use]
  pub fn exports_value(&self, name: &str) -> bool {
    self.value_names.iter().any(|exported| exported == name)
  }
}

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

/// A lowered function or top-level statement body.
///
/// Statements plus an optional tail expression (the block's last
/// expression, or the `= expr` body), over shared expression, pattern and
/// type arenas. Position-free: every CST range for this body lives in
/// [`BodySourceMap`].
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Body {
  /// Parameters (empty for top-level statements). Their annotations index
  /// this body's type arena (re-lowered from the signature; see lowering).
  pub params: Vec<Param>,
  /// Generic parameter names of the owning `fn`, which bind type names in
  /// annotations inside the body.
  pub generic_params: Vec<String>,
  /// The `->` return type, if any, in this body's type arena.
  pub return_type: Option<TypeId>,
  /// The owning `fn`'s declared effect row (`with …`), if written; its
  /// type arguments index this body's type arena.
  pub effects: Option<Vec<EffectTermHir>>,
  /// `#[requires(...)]` clauses, in source order (ADR-0029). Their
  /// expressions live in this body's arena and resolve in the parameter
  /// scope.
  pub requires: Vec<ContractClause>,
  /// `#[ensures(...)]` clauses, in source order (ADR-0029). Their
  /// expressions live in this body's arena and resolve in the parameter
  /// scope plus a `result` binding for the return value.
  pub ensures: Vec<ContractClause>,
  /// Refinement guards (ADR-0029) from the signature's parameter and
  /// return annotations (`Int where 0 <= self`, directly or through a
  /// `type` alias of this module), in source order. Their expressions
  /// live in this body's arena and resolve with `self` bound to the
  /// guarded value.
  pub refinements: Vec<RefinementGuard>,
  /// Statements before the tail, in order.
  pub statements: Vec<Statement>,
  /// The body's result expression, if any.
  pub tail: Option<ExprId>,
  /// Expression arena; [`ExprId`] indexes it.
  pub exprs: Vec<Expr>,
  /// Pattern arena; [`PatternId`] indexes it.
  pub patterns: Vec<Pattern>,
  /// Type arena; [`TypeId`] indexes it.
  pub types: Vec<Type>,
}

impl Body {
  /// An empty body (used for unsupported items).
  #[must_use]
  pub const fn empty(params: Vec<Param>) -> Self {
    Self {
      params,
      generic_params: Vec::new(),
      return_type: None,
      effects: None,
      requires: Vec::new(),
      ensures: Vec::new(),
      refinements: Vec::new(),
      statements: Vec::new(),
      tail: None,
      exprs: Vec::new(),
      patterns: Vec::new(),
      types: Vec::new(),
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

  /// The type with this ID.
  ///
  /// # Panics
  ///
  /// If `id` was not minted by this body's lowering.
  #[must_use]
  pub fn ty(&self, id: TypeId) -> &Type {
    &self.types[id_index(id.0)]
  }
}

/// A body plus its source map: the full result of lowering one body.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct BodyWithSourceMap {
  /// The position-free body.
  pub body: Body,
  /// Every CST position the body was lowered from.
  pub source_map: BodySourceMap,
}

/// All CST positions for one body, parallel to its arenas.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct BodySourceMap {
  /// `togi/unsupported` diagnostics found while lowering this body.
  pub diagnostics: Vec<Diagnostic>,
  /// CST ranges of the expression arena, parallel to [`Body::exprs`].
  pub expr_ranges: Vec<TextRange>,
  /// CST ranges of the pattern arena, parallel to [`Body::patterns`].
  pub pattern_ranges: Vec<TextRange>,
  /// CST ranges of the type arena, parallel to [`Body::types`]. A reference
  /// type's range is its first name token.
  pub type_ranges: Vec<TextRange>,
  /// Parameter name ranges, parallel to [`Body::params`].
  pub param_ranges: Vec<TextRange>,
  /// Generic parameter name ranges, parallel to [`Body::generic_params`].
  pub generic_param_ranges: Vec<TextRange>,
  /// Closure parameter name ranges, parallel to [`Body::exprs`] (empty for
  /// every non-closure expression, parallel to that closure's parameters).
  pub closure_param_ranges: Vec<Vec<TextRange>>,
  /// `#[requires(...)]` clause ranges, parallel to [`Body::requires`].
  pub requires_ranges: Vec<TextRange>,
  /// `#[ensures(...)]` clause ranges, parallel to [`Body::ensures`].
  pub ensures_ranges: Vec<TextRange>,
  /// Refinement predicate ranges, parallel to [`Body::refinements`].
  pub refinement_ranges: Vec<TextRange>,
}

/// What a refinement guard checks (ADR-0029).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RefinementTarget {
  /// The parameter at this index in [`Body::params`].
  Param(usize),
  /// The function's return value.
  Return,
}

/// One refinement predicate (`T where expr`, ADR-0029) guarding a
/// parameter or the return type of the owning function.
///
/// The predicate expression lives in the owning [`Body`]'s arena; it
/// resolves and checks with `self` bound to the guarded value (the
/// parameter's base type, resp. the return type).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RefinementGuard {
  /// The guarded parameter or return value.
  pub target: RefinementTarget,
  /// The predicate expression, pure and `Bool`-typed.
  pub expr: ExprId,
}

/// One `#[requires(...)]` / `#[ensures(...)]` clause (ADR-0029).
///
/// An optional `name:` label and the clause expression, lowered into
/// the owning function's [`Body`] arena so it participates in name
/// resolution and source mapping like any other expression. The clause
/// range lives in [`BodySourceMap`].
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ContractClause {
  /// The clause label (`#[requires(valid: …)]` -> `Some("valid")`);
  /// `None` for an unnamed clause.
  pub name: Option<String>,
  /// The clause expression.
  pub expr: ExprId,
}

impl BodySourceMap {
  /// The CST range of the expression with this ID.
  ///
  /// # Panics
  ///
  /// If `id` was not minted by this body's lowering.
  #[must_use]
  pub fn expr_range(&self, id: ExprId) -> TextRange {
    self.expr_ranges[id_index(id.0)]
  }

  /// The CST range of the pattern with this ID.
  ///
  /// # Panics
  ///
  /// If `id` was not minted by this body's lowering.
  #[must_use]
  pub fn pattern_range(&self, id: PatternId) -> TextRange {
    self.pattern_ranges[id_index(id.0)]
  }

  /// The CST range of the type with this ID.
  ///
  /// # Panics
  ///
  /// If `id` was not minted by this body's lowering.
  #[must_use]
  pub fn type_range(&self, id: TypeId) -> TextRange {
    self.type_ranges[id_index(id.0)]
  }

  /// The CST range of the `index`-th parameter of the body.
  ///
  /// # Panics
  ///
  /// If `index` is out of range for this body's parameters.
  #[must_use]
  pub fn param_range(&self, index: usize) -> TextRange {
    self.param_ranges[index]
  }
}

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
    /// The target expression (a name, member or index expression).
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
  /// `{ name, key: renamed, .. }`: fields destructure by key.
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
  /// The struct name, or the variant name (`Some`, `Ok`, …).
  pub name: String,
  /// The discriminant key for a user variant with data (`type` unless
  /// `#[tag('…')]` says otherwise); `""` for other kinds.
  pub tag: String,
  /// Declared fields, in order; `None` for a bare field type.
  pub fields: Vec<Option<String>>,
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

/// A binary operator. `==`/`!=` follow ADR-0025 at codegen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BinaryOp {
  /// `+`
  Add,
  /// `-`
  Subtract,
  /// `*`
  Multiply,
  /// `**`
  Power,
  /// `/`
  Divide,
  /// `%`
  Remainder,
  /// `<`
  LessThan,
  /// `>`
  GreaterThan,
  /// `<=`
  LessOrEqual,
  /// `>=`
  GreaterOrEqual,
  /// `==`
  Equal,
  /// `!=`
  NotEqual,
  /// `&&`
  And,
  /// `||`
  Or,
}

/// A unary operator.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum UnaryOp {
  /// `-`
  Negate,
  /// `+`
  Plus,
  /// `!`
  Not,
}

/// One member of a record expression.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum RecordField {
  /// A `key: value` or shorthand field.
  Field {
    /// The field key (decoded, e.g. `Content-Type`).
    key: String,
    /// The field's value expression (a shorthand `{ name }` lowers to a
    /// [`Expr::Name`] of the same name).
    value: ExprId,
  },
  /// A `...base` spread member; later members override its fields.
  Spread(
    /// The spread argument expression.
    ExprId,
  ),
}

impl RecordField {
  /// The expression this member evaluates (its value, or its spread
  /// argument).
  #[must_use]
  pub const fn value(&self) -> ExprId {
    match self {
      Self::Field { value, .. } | Self::Spread(value) => *value,
    }
  }
}

/// One arm of a [`Expr::Match`].
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct MatchArm {
  /// The arm's pattern.
  pub pattern: PatternId,
  /// The `if guard` expression, if any. It resolves (and binds) in a
  /// scope that includes the pattern's bindings.
  pub guard: Option<ExprId>,
  /// The arm body: a [`Expr::Block`] for a `{ … }` body, otherwise the
  /// body expression.
  pub body: ExprId,
}

/// One clause of a [`Expr::Handle`].
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum HandlerClause {
  /// `op(params) => body`: handles one operation of one effect; name
  /// resolution and typing decide which effect the operation belongs
  /// to. The parameters bind like a closure's (their annotations
  /// index the body's type arena).
  Operation {
    /// The operation name as written.
    name: String,
    /// The clause parameters, in order.
    params: Vec<Param>,
    /// The clause body expression.
    body: ExprId,
  },
  /// `return(value) => body`: transforms the handled expression's
  /// result (identity when absent, ADR-0007).
  Return {
    /// The clause parameters (usually one), in order.
    params: Vec<Param>,
    /// The clause body expression.
    body: ExprId,
  },
}

/// The tag of a JSX element: an HTML/intrinsic name kept as a string, a
/// component reference (a `PascalCase` name or a member chain such as
/// `UI.Card`) lowered as an ordinary value expression, or a fragment.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum JsxTag {
  /// `<div>`, `<my-element>`, `<svg:path>`: the tag name as written.
  Intrinsic(String),
  /// `<Badge>`, `<UI.Card>`: the tag expression (a name or member chain).
  Component(ExprId),
  /// `<>…</>`.
  Fragment,
}

/// One attribute of a JSX element.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum JsxAttribute {
  /// `name=value` (a shorthand boolean lowers to `true`).
  Field {
    /// The attribute name as written (decoded).
    key: String,
    /// The attribute value expression.
    value: ExprId,
  },
  /// `{...expr}`.
  Spread(
    /// The spread argument expression.
    ExprId,
  ),
}

impl JsxAttribute {
  /// The expression this attribute evaluates (its value, or its spread
  /// argument).
  #[must_use]
  pub const fn value(&self) -> ExprId {
    match self {
      Self::Field { value, .. } | Self::Spread(value) => *value,
    }
  }
}

/// An expression in a body arena.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Expr {
  /// A bare name.
  Name(String),
  /// A `::` path (`Shape::Circle`, `Number::NaN`, a namespace path):
  /// resolution classifies it as a constructor or a numeric constant, or
  /// reports it unsupported. Lowering never decides.
  Path(
    /// The path segments, in order.
    Vec<String>,
  ),
  /// A plain string literal, escapes already decoded.
  StringLiteral(String),
  /// A number literal exactly as written in source (`1_000`, `0xFF_FF`, `10n`).
  /// Codegen keeps this spelling in the output.
  NumberLiteral(String),
  /// `true` / `false`.
  BooleanLiteral(bool),
  /// `left op right`.
  Binary {
    /// The operator.
    op: BinaryOp,
    /// The left operand.
    left: ExprId,
    /// The right operand.
    right: ExprId,
  },
  /// `op argument` (`-`, `+`, `!`).
  Unary {
    /// The operator.
    op: UnaryOp,
    /// The operand.
    arg: ExprId,
  },
  /// `[a, b]`.
  Array(
    /// The element expressions, in order.
    Vec<ExprId>,
  ),
  /// `(a, b)` (and `()` / `(a,)`): tuples become JavaScript arrays.
  Tuple(
    /// The element expressions, in order.
    Vec<ExprId>,
  ),
  /// `{ key: value, pun }`.
  Record {
    /// The fields, in order.
    fields: Vec<RecordField>,
  },
  /// `'text {expr} more'`: template-literal parts. `quasis.len()` is
  /// always `exprs.len() + 1`; quasi text is decoded.
  Template {
    /// The literal chunks around the interpolations.
    quasis: Vec<String>,
    /// The interpolated expressions, in order.
    exprs: Vec<ExprId>,
  },
  /// `if cond { … } else if … { … } else { … }`. Branches are
  /// [`Expr::Block`] expressions; an `else if` chain is an `If` expression.
  If {
    /// The condition.
    condition: IfCondition,
    /// The `then` block.
    then_branch: ExprId,
    /// The `else` block (or `else if`), when written.
    else_branch: Option<ExprId>,
  },
  /// `left |> right`: `right(left)` when `right` is a call (the value
  /// becomes its first argument), otherwise `right(left)`.
  Pipe {
    /// The piped value.
    left: ExprId,
    /// The receiving expression (usually a call).
    right: ExprId,
  },
  /// `start..end` / `start..=end`. In a `for` iterable a range lowers
  /// to [`ForIterable::Range`] (a counting loop); anywhere else it is
  /// a value of type `Array<Int>`.
  Range {
    /// The inclusive start bound.
    start: ExprId,
    /// The end bound (exclusive for `..`, inclusive for `..=`).
    end: ExprId,
    /// Whether the end bound is included (`..=`).
    inclusive: bool,
  },
  /// `...base`: only meaningful as an array element, where it becomes a
  /// JavaScript spread element; call and record spreads have their own
  /// forms ([`CallArg::Spread`], [`RecordField::Spread`]).
  Spread(
    /// The spread argument expression.
    ExprId,
  ),
  /// `new callee(args…)`.
  New {
    /// The constructor expression.
    callee: ExprId,
    /// The argument expressions, in order.
    args: Vec<ExprId>,
  },
  /// `object[index]`.
  Index {
    /// The object expression.
    object: ExprId,
    /// The index expression.
    index: ExprId,
  },
  /// `unsafe { … }`: emits its body unchanged (ticket 03).
  Unsafe(
    /// The block expression.
    ExprId,
  ),
  /// `match subject { pattern if guard => body, … }`.
  Match {
    /// The matched value.
    subject: ExprId,
    /// The arms, in order. A non-match at runtime falls through to a
    /// thrown `Error` (exhaustiveness needs types).
    arms: Vec<MatchArm>,
  },
  // A constructor call is an ordinary `Call` whose callee resolution
  // classified as a constructor (see `ResolvedBody`); a constructor used
  // as a value is a classified `Name`, `Path` or `Member` (ADR-0021).
  /// `expr?`: early-returns from the enclosing function on `None` /
  /// `Err` (ADR-0013's companion; inference types the operand and
  /// codegen emits only the check its type calls for).
  Propagate(
    /// The operand expression.
    ExprId,
  ),
  /// `expr.try`: catches anything thrown evaluating the operand and
  /// produces a `Result` (ADR-0013).
  Try(
    /// The operand expression.
    ExprId,
  ),
  /// `expr.await`: awaits a `Promise` (ADR-0007). A function or closure
  /// whose own body contains one is emitted `async` at codegen.
  Await(
    /// The operand expression.
    ExprId,
  ),
  /// `return` / `return value` as a `Never` expression (ADR-0008): usable
  /// as a match-arm body or an `= expr` body, and flattened to a statement
  /// in any other expression position.
  Return(
    /// The returned value, if written.
    Option<ExprId>,
  ),
  /// `break` as a `Never` expression (ADR-0008).
  Break,
  /// `continue` as a `Never` expression (ADR-0008).
  Continue,
  /// `object.name`.
  Member {
    /// The object expression.
    object: ExprId,
    /// The member name.
    name: String,
  },
  /// `callee(args…)`, with named arguments preserved neutrally.
  Call {
    /// The callee expression.
    callee: ExprId,
    /// The argument expressions, as written.
    args: Vec<CallArg>,
    /// Turbofish type arguments written on the callee
    /// (`id::<String>(…)`), indexing the body's type arena; empty when
    /// none were written. Type-checking consumes them; emission erases
    /// them.
    type_args: Vec<TypeId>,
    /// Whether the fields were written in braces (`Point { x: 1 }`)
    /// rather than parentheses (`UserId('a')`): named-field
    /// construction uses braces, a single unnamed field parentheses
    /// (ADR-0021).
    brace_fields: bool,
  },
  /// `x => expr` / `(params) => { … }` (an arrow closure). The body is an
  /// expression in the same arena: the expression body directly, a
  /// [`Expr::Block`] for a block closure.
  Closure {
    /// Parameters, in order. Their annotations index the body's type arena.
    params: Vec<Param>,
    /// The `->` return type, if any (arrows declare none; always `None`).
    return_type: Option<TypeId>,
    /// The declared effect row (`with …`), if written.
    effects: Option<Vec<EffectTermHir>>,
    /// The closure body expression.
    body: ExprId,
  },
  /// `handle expr { clauses }` (ADR-0007): runs `expr` with handlers
  /// for the effects the clauses name installed.
  Handle {
    /// The handled expression.
    expr: ExprId,
    /// The handler clauses, in order.
    clauses: Vec<HandlerClause>,
  },
  /// A JSX element or fragment (`.tgx` files only, ADR-0018): the tag,
  /// the attributes in writing order, and the children (JSX text already
  /// trimmed/collapsed per the standard JSX whitespace rules, `{expr}`
  /// children and nested elements). Emission lowers it to a call of the
  /// configured JSX runtime (`react/jsx-runtime` by default).
  Jsx {
    /// The element tag.
    tag: JsxTag,
    /// The attributes, in writing order.
    attributes: Vec<JsxAttribute>,
    /// The children, in writing order.
    children: Vec<ExprId>,
  },
  /// `{ statements; tail }` as an expression: a closure/`fn` body, an
  /// `if`/`else` branch, a loop body, or an `unsafe` body.
  Block {
    /// Statements before the tail, in order.
    statements: Vec<Statement>,
    /// The block's result expression, if any.
    tail: Option<ExprId>,
  },
  /// An expression outside the lowered subset; the diagnostic is in
  /// [`BodySourceMap::diagnostics`]. Emission is blocked while one exists
  /// anywhere in the module, so this node never reaches JavaScript output.
  Unsupported {
    /// What kind of expression it is, e.g. `if expressions`.
    message: String,
  },
}

/// The diagnostics of resolving one module: duplicate items and unresolved
/// type names in signatures and type declarations.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ModuleResolution {
  /// Resolution diagnostics, in source order.
  pub diagnostics: Vec<Diagnostic>,
}

/// A resolved method or associated function: a `Type::name` path
/// naming a declaration in the module that declares `Type` (ADR-0005).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct MethodTarget {
  /// The JavaScript name (`Type$name`).
  pub js_name: String,
  /// The declaring type's declared name.
  pub type_name: String,
  /// The method name.
  pub method: String,
  /// The declaring module's package-relative path (`DeclKey` module).
  pub module: String,
  /// The method item's index in its declaring module.
  pub item: u32,
  /// Whether a caller in another module may use it (the method is
  /// exported, or its type is).
  pub exported: bool,
  /// Whether the method takes `self` as its first parameter.
  pub has_self: bool,
}

/// How name resolution classified one expression.
///
/// Either a constructor (the expression is a callee, a constructor
/// value, or a nullary variant), a method/associated function path
/// (`Type::name`), or a qualified numeric constant
/// (`Number::NaN` / `Number::Infinity` as a value).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ResolvedExpr {
  /// The expression names this constructor.
  Constructor(
    /// The resolved constructor.
    ConstructorTarget,
  ),
  /// The expression names this method or associated function.
  Method(
    /// The resolved method.
    MethodTarget,
  ),
  /// `Number::NaN` / `Number::Infinity`: the JavaScript global's name.
  Number(
    /// `NaN` or `Infinity`.
    String,
  ),
  /// A call to the built-in `panic`/`unreachable` (ADR-0013): emitted as
  /// an inline `throw new Error(…)` statement, never a helper.
  Never(
    /// Which built-in.
    NeverKind,
  ),
  /// `Map::new()` / `Set::new()`: the built-in associated constructor
  /// of a native JavaScript collection (emits `new Map()` /
  /// `new Set()`). The payload is the JavaScript global's name.
  BuiltinNew(
    /// `Map` or `Set`.
    String,
  ),
  /// The expression names this effect operation (bare `log(…)` or
  /// qualified `Log::log(…)`).
  Operation(
    /// The resolved operation.
    OperationTarget,
  ),
  /// The expression names a derived associated function
  /// (`Type::encode(…)`, `Type::decode(…)`, `Type::inspect(…)`):
  /// synthesized by the compiler from the type's `#[derive(...)]`
  /// (ADR-0009), emitted as `Type$encode` etc.
  Derived(
    /// The resolved derived function.
    DerivedTarget,
  ),
  /// The built-in `inspect(value, expected)` test assertion
  /// (ADR-0032): `inspect<T>(value: T, expected: String) -> ()`.
  InspectBuiltin,
}

/// Which derived associated function a [`DerivedTarget`] names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DerivedKind {
  /// `Type::encode(value: Type) -> Unknown`.
  Encode,
  /// `Type::decode(raw: Unknown) -> Result<Type, String>`.
  Decode,
  /// `Type::inspect(value: Type) -> String`.
  Inspect,
}

impl DerivedKind {
  /// The associated function name as written (`encode`, …).
  #[must_use]
  pub const fn name(self) -> &'static str {
    match self {
      Self::Encode => "encode",
      Self::Decode => "decode",
      Self::Inspect => "inspect",
    }
  }
}

/// A derived associated function resolved on a declared type
/// (ADR-0009): no `fn` item declares it; codegen and `.d.ts` emission
/// synthesize `Type$name` from the type declaration.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct DerivedTarget {
  /// The declaring type's declared name.
  pub type_name: String,
  /// Which derived function this is.
  pub kind: DerivedKind,
  /// The declaring module's package-relative path.
  pub module: String,
  /// The type item's index in its declaring module.
  pub item: u32,
  /// Whether a caller in another module may use it (its type is
  /// exported).
  pub exported: bool,
}

impl DerivedTarget {
  /// The JavaScript name (`Type$encode`).
  #[must_use]
  pub fn js_name(&self) -> String {
    format!("{}${}", self.type_name, self.kind.name())
  }
}

/// An effect operation an expression resolves to (ADR-0016),
/// traced to its declaration.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct OperationTarget {
  /// The declaring effect's declared name (`Log`).
  pub effect: String,
  /// The operation name (`log`).
  pub operation: String,
  /// The declaring module's package-relative path.
  pub module: String,
  /// The [`Item::Effect`] item's index in its declaring module.
  pub item: u32,
  /// Whether a caller in another module may perform it (the effect
  /// is exported, which exports its operations).
  pub exported: bool,
  /// Whether the operation is a `ctl` operation.
  pub ctl: bool,
}

/// Which `Never`-returning built-in a name denotes (ADR-0013).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NeverKind {
  /// `panic(message)`.
  Panic,
  /// `unreachable()` / `unreachable(message)`.
  Unreachable,
}

/// How name resolution classified one pattern.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ResolvedPattern {
  /// A constructor pattern, with its field runtime keys assigned.
  Constructor(
    /// The resolved pattern: target plus written fields with keys.
    VariantPatternInfo,
  ),
  /// A qualified numeric constant pattern (ADR-0025).
  NumberConstant(
    /// Which constant.
    NumberConstant,
  ),
  /// A type-test pattern (`String(s)`, ADR-0019): the first written
  /// field's pattern is the subject pattern.
  TypeTest,
}

/// The result of resolving one body.
///
/// Resolution diagnostics plus the constructor classification side
/// tables codegen consumes, keyed by arena IDs of the neutral body
/// lowering produced; a classified expression or pattern is never
/// also a plain name/binding.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ResolvedBody {
  /// Resolution diagnostics, in source order.
  pub diagnostics: Vec<Diagnostic>,
  /// Constructor classifications by expression, in traversal order.
  pub exprs: Vec<(ExprId, ResolvedExpr)>,
  /// Constructor classifications by pattern, in traversal order.
  pub patterns: Vec<(PatternId, ResolvedPattern)>,
  /// Bare-variant candidate sets by expression, for names several
  /// enums in scope provide (ADR-0023): resolution runs before types,
  /// so it records every candidate (the `exprs` classification is the
  /// first) and type inference makes the final choice from the
  /// expected type. Only names with more than one candidate appear.
  pub expr_candidates: Vec<(ExprId, Vec<ConstructorTarget>)>,
  /// Bare-variant candidate sets by pattern, likewise.
  pub pattern_candidates: Vec<(PatternId, Vec<ConstructorTarget>)>,
}

/// Whether `specifier` names a togi module inside the package.
///
/// That is a relative path (`./…` or `../…`) ending in `.tg` or `.tgx`
/// (ADR-0031). Anything else — a bare package (`react`), a `node:` module,
/// a non-togi relative path (`./styles.css`) — passes through unchecked.
#[must_use]
pub fn is_togi_specifier(specifier: &str) -> bool {
  (specifier.starts_with("./") || specifier.starts_with("../"))
    && std::path::Path::new(specifier)
      .extension()
      .is_some_and(|ext| ext.eq_ignore_ascii_case("tg") || ext.eq_ignore_ascii_case("tgx"))
}

/// The package-relative path a relative togi `specifier` names.
///
/// `.` and `..` segments are folded lexically (`..` past the package root
/// is kept, so the result simply matches no file). `None` for a specifier
/// that is not a relative togi path (see [`is_togi_specifier`]).
#[must_use]
pub fn resolve_togi_specifier(from_path: &str, specifier: &str) -> Option<String> {
  if !is_togi_specifier(specifier) {
    return None;
  }
  let mut segments: Vec<&str> = from_path
    .rsplit_once('/')
    .map_or_else(Vec::new, |(dir, _)| dir.split('/').collect());
  for segment in specifier.split('/') {
    match segment {
      "" | "." => {},
      ".." =>
        if matches!(segments.last().copied(), Some("..") | None) {
          segments.push("..");
        } else {
          segments.pop();
        },
      segment => segments.push(segment),
    }
  }
  Some(segments.join("/"))
}

/// The JavaScript specifier for `specifier`: a relative `.tg`/`.tgx` path
/// rewritten to `.js` (ADR-0031), everything else unchanged.
#[must_use]
pub fn rewrite_specifier(specifier: &str) -> String {
  specifier
    .strip_suffix(".tgx")
    .or_else(|| specifier.strip_suffix(".tg"))
    .map_or_else(|| specifier.to_owned(), |stem| format!("{stem}.js"))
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

  #[test]
  fn specifiers_resolve_inside_the_package() {
    use super::{is_togi_specifier, resolve_togi_specifier, rewrite_specifier};

    assert!(is_togi_specifier("./a.tg"));
    assert!(is_togi_specifier("../lib/b.tgx"));
    assert!(!is_togi_specifier("react"));
    assert!(!is_togi_specifier("node:fs"));
    assert!(!is_togi_specifier("./styles.css"));
    assert!(!is_togi_specifier("a.tg"));

    assert_eq!(
      resolve_togi_specifier("main.tg", "./a.tg").as_deref(),
      Some("a.tg")
    );
    assert_eq!(
      resolve_togi_specifier("src/main.tg", "./sub/../a.tg").as_deref(),
      Some("src/a.tg")
    );
    assert_eq!(
      resolve_togi_specifier("src/deep/main.tg", "../../a.tg").as_deref(),
      Some("a.tg")
    );
    assert_eq!(
      resolve_togi_specifier("main.tg", "../a.tg").as_deref(),
      Some("../a.tg")
    );
    assert_eq!(resolve_togi_specifier("main.tg", "react"), None);

    assert_eq!(rewrite_specifier("./a.tg"), "./a.js");
    assert_eq!(rewrite_specifier("../a.tgx"), "../a.js");
    assert_eq!(rewrite_specifier("node:fs"), "node:fs");
    assert_eq!(rewrite_specifier("./styles.css"), "./styles.css");
  }
}
