use std::{cell::RefCell, sync::Arc};

use rustc_hash::FxHashMap;

use super::{DeclKey, EffectRow, RowTail, TypeData};

thread_local! {
  static INTERN: RefCell<FxHashMap<TypeData, Arc<TypeData>>> =
    RefCell::new(FxHashMap::default());
}

/// An interned type: a cheap cloneable handle on shared [`TypeData`].
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Type(Arc<TypeData>);

impl Type {
  /// Interns `data`, returning the shared handle for that shape.
  #[must_use]
  pub fn new(data: TypeData) -> Self {
    INTERN.with(|cache| {
      let mut cache = cache.borrow_mut();
      if let Some(hit) = cache.get(&data) {
        return Self(hit.clone());
      }
      let arc = Arc::new(data);
      cache.insert((*arc).clone(), arc.clone());
      Self(arc)
    })
  }

  /// The shared shape behind this handle.
  #[must_use]
  pub fn data(&self) -> &TypeData {
    &self.0
  }

  /// `Never`.
  #[must_use]
  pub fn never() -> Self {
    Self::new(TypeData::Never)
  }

  /// `Unknown`.
  #[must_use]
  pub fn unknown() -> Self {
    Self::new(TypeData::Unknown)
  }

  /// `Extern` (the interim JavaScript-boundary type).
  #[must_use]
  pub fn extern_() -> Self {
    Self::new(TypeData::Extern)
  }

  /// `()` (also the empty tuple).
  #[must_use]
  pub fn unit() -> Self {
    Self::new(TypeData::Unit)
  }

  /// `Bool`.
  #[must_use]
  pub fn bool_() -> Self {
    Self::new(TypeData::Bool)
  }

  /// `Number`.
  #[must_use]
  pub fn number() -> Self {
    Self::new(TypeData::Number)
  }

  /// `Int`.
  #[must_use]
  pub fn int() -> Self {
    Self::new(TypeData::Int)
  }

  /// `BigInt`.
  #[must_use]
  pub fn big_int() -> Self {
    Self::new(TypeData::BigInt)
  }

  /// `String`.
  #[must_use]
  pub fn string() -> Self {
    Self::new(TypeData::Str)
  }

  /// `Array<T>`.
  #[must_use]
  pub fn array(elem: Self) -> Self {
    Self::new(TypeData::Array(Box::new(elem)))
  }

  /// `Map<K, V>`.
  #[must_use]
  pub fn map(key: Self, value: Self) -> Self {
    Self::new(TypeData::Map(Box::new(key), Box::new(value)))
  }

  /// `JsArray<T>` (ADR-0024): a live JavaScript array reference,
  /// distinct from the value-semantics `Array<T>`. Represented as a
  /// core nominal (like `Option`/`Ref`) so every existing traversal
  /// treats it generically, while clone-kind and mutability paths
  /// that key on `TypeData::Array` never claim it.
  #[must_use]
  pub fn js_array(elem: Self) -> Self {
    Self::nominal(DeclKey::core("JsArray"), vec![elem])
  }

  /// `JsMap<K, V>` (ADR-0024): a live JavaScript `Map` reference,
  /// distinct from the value-semantics `Map<K, V>`; see [`Self::js_array`].
  #[must_use]
  pub fn js_map(key: Self, value: Self) -> Self {
    Self::nominal(DeclKey::core("JsMap"), vec![key, value])
  }

  /// Whether this is the built-in `JsArray<T>` type.
  #[must_use]
  pub fn is_js_array(&self) -> bool {
    matches!(self.data(), TypeData::Nominal { decl, .. } if decl.module == "core" && decl.name == "JsArray")
  }

  /// Whether this is the built-in `JsMap<K, V>` type.
  #[must_use]
  pub fn is_js_map(&self) -> bool {
    matches!(self.data(), TypeData::Nominal { decl, .. } if decl.module == "core" && decl.name == "JsMap")
  }

  /// `JsArray<T>`'s `T`, if this is a `JsArray`.
  #[must_use]
  pub fn js_array_elem(&self) -> Option<Self> {
    match self.data() {
      TypeData::Nominal { decl, args, .. } if decl.module == "core" && decl.name == "JsArray" =>
        args.first().cloned(),
      _ => None,
    }
  }

  /// `JsMap<K, V>`'s `(K, V)`, if this is a `JsMap`.
  #[must_use]
  pub fn js_map_args(&self) -> Option<(Self, Self)> {
    match self.data() {
      TypeData::Nominal { decl, args, .. } if decl.module == "core" && decl.name == "JsMap" =>
        Some((
          args.first().cloned().unwrap_or_else(Self::unknown),
          args.get(1).cloned().unwrap_or_else(Self::unknown),
        )),
      _ => None,
    }
  }

  /// `Set<T>`.
  #[must_use]
  pub fn set(elem: Self) -> Self {
    Self::new(TypeData::Set(Box::new(elem)))
  }

  /// `Promise<T>`.
  #[must_use]
  pub fn promise(inner: Self) -> Self {
    Self::new(TypeData::Promise(Box::new(inner)))
  }

  /// `(A, B)`; an empty tuple is `()`.
  #[must_use]
  pub fn tuple(elems: Vec<Self>) -> Self {
    if elems.is_empty() {
      Self::unit()
    } else {
      Self::new(TypeData::Tuple(elems))
    }
  }

  /// `fn(params) -> ret` with an empty effect row.
  #[must_use]
  pub fn function(params: Vec<Self>, ret: Self) -> Self {
    Self::function_with_effects(params, ret, EffectRow::empty())
  }

  /// `fn(params) -> ret with …` with the given effect row.
  #[must_use]
  pub fn function_with_effects(params: Vec<Self>, ret: Self, effects: EffectRow) -> Self {
    Self::new(TypeData::Function {
      params,
      ret: Box::new(ret),
      effects,
    })
  }

  /// The effect row of a function type, if this is one.
  #[must_use]
  pub fn effect_row(&self) -> Option<EffectRow> {
    match self.data() {
      TypeData::Function { effects, .. } => Some(effects.clone()),
      _ => None,
    }
  }

  /// A closed record type.
  #[must_use]
  pub fn record(fields: Vec<(String, Self)>) -> Self {
    Self::new(TypeData::Record {
      fields,
      tail: RowTail::Closed,
    })
  }

  /// A nominal application of `decl`.
  #[must_use]
  pub fn nominal(decl: DeclKey, args: Vec<Self>) -> Self {
    let name = decl.name.clone();
    Self::new(TypeData::Nominal { decl, name, args })
  }

  /// `Option<T>` (the core enum, ADR-0015).
  #[must_use]
  pub fn option(inner: Self) -> Self {
    Self::nominal(DeclKey::core("Option"), vec![inner])
  }

  /// `Result<T, E>` (the core enum, ADR-0015).
  #[must_use]
  pub fn result(ok: Self, err: Self) -> Self {
    Self::nominal(DeclKey::core("Result"), vec![ok, err])
  }

  /// `Ref<T>` (the core shared mutable cell): `{ value: T }` at
  /// runtime, mutated through its pure `get`/`set`/`update` methods
  /// even from an immutable binding captured by a closure.
  #[must_use]
  pub fn ref_(inner: Self) -> Self {
    Self::nominal(DeclKey::core("Ref"), vec![inner])
  }

  /// Whether this is the built-in `Ref<T>` type.
  #[must_use]
  pub fn is_ref(&self) -> bool {
    matches!(self.data(), TypeData::Nominal { decl, .. } if decl.module == "core" && decl.name == "Ref")
  }

  /// `Ref<T>`'s `T`, if this is a `Ref`.
  #[must_use]
  pub fn ref_inner(&self) -> Option<Self> {
    match self.data() {
      TypeData::Nominal { decl, args, .. } if decl.module == "core" && decl.name == "Ref" =>
        args.first().cloned(),
      _ => None,
    }
  }

  /// `Jsx`: a JSX element or fragment (ADR-0018), the element type of
  /// the configured JSX runtime.
  #[must_use]
  pub fn jsx() -> Self {
    Self::nominal(DeclKey::core("Jsx"), Vec::new())
  }

  /// Whether this is the built-in `Jsx` type.
  #[must_use]
  pub fn is_jsx(&self) -> bool {
    matches!(self.data(), TypeData::Nominal { decl, .. } if decl.module == "core" && decl.name == "Jsx")
  }

  /// A generic parameter application.
  #[must_use]
  pub fn param(owner: impl Into<String>, index: u32, name: impl Into<String>) -> Self {
    Self::new(TypeData::Param {
      owner: owner.into(),
      index,
      name: name.into(),
    })
  }

  /// An inference variable (checking only).
  #[must_use]
  pub fn var(id: u32) -> Self {
    // Variables are few and short-lived, so they skip the intern cache.
    Self(Arc::new(TypeData::Var(id)))
  }

  /// Whether this is the interim `Extern` type.
  #[must_use]
  pub fn is_extern(&self) -> bool {
    matches!(self.data(), TypeData::Extern)
  }

  /// Whether this is `Unknown`.
  #[must_use]
  pub fn is_unknown(&self) -> bool {
    matches!(self.data(), TypeData::Unknown)
  }

  /// Whether this is `Never`.
  #[must_use]
  pub fn is_never(&self) -> bool {
    matches!(self.data(), TypeData::Never)
  }

  /// Whether this is `Int`.
  #[must_use]
  pub fn is_int(&self) -> bool {
    matches!(self.data(), TypeData::Int)
  }

  /// The declaration key of a nominal application.
  #[must_use]
  pub fn nominal_decl(&self) -> Option<&DeclKey> {
    match self.data() {
      TypeData::Nominal { decl, .. } => Some(decl),
      _ => None,
    }
  }

  /// `Option<T>`'s `T`, if this is an `Option`.
  #[must_use]
  pub fn option_inner(&self) -> Option<Self> {
    match self.data() {
      TypeData::Nominal { decl, args, .. } if decl.module == "core" && decl.name == "Option" =>
        args.first().cloned(),
      _ => None,
    }
  }

  /// Whether a value of this type can be "empty" at runtime
  /// (`undefined`): an `Option`, `()`, `Unknown`, `Extern`, a type
  /// parameter, or a union with such a member (ADR-0015). When an
  /// `Option<T>` wraps a possibly-empty `T`, the empty payload needs
  /// a `Symbol.for('togi.none:n')` marker instead of `undefined` so
  /// `Some(None)` stays distinct from `None`.
  #[must_use]
  pub fn may_be_empty(&self) -> bool {
    match self.data() {
      TypeData::Unit
      | TypeData::Unknown
      | TypeData::Extern
      | TypeData::Var(_)
      | TypeData::Param { .. } => true,
      TypeData::Nominal { decl, .. } => decl.module == "core" && decl.name == "Option",
      TypeData::Union(members) => members.iter().any(Self::may_be_empty),
      _ => false,
    }
  }

  /// The largest `n` for which `Symbol.for('togi.none:n')` can appear
  /// in an encoded value of this type, or `None` when the depth is
  /// unbounded (`Unknown`/`Extern`/parameter values can carry a
  /// marker of any depth from generic code). `Some(0)` means the
  /// encoding carries no markers at all.
  #[must_use]
  pub fn none_marker_max(&self) -> Option<usize> {
    match self.data() {
      TypeData::Unknown | TypeData::Extern | TypeData::Var(_) | TypeData::Param { .. } => None,
      TypeData::Nominal { decl, args, .. } if decl.module == "core" && decl.name == "Option" => {
        let inner = args.first()?;
        if inner.may_be_empty() {
          inner.none_marker_max().map(|max| max + 1)
        } else {
          Some(0)
        }
      },
      TypeData::Union(members) => members
        .iter()
        .map(Self::none_marker_max)
        .try_fold(0_usize, |acc, max| max.map(|max| acc.max(max))),
      _ => Some(0),
    }
  }

  /// `Result<T, E>`'s `(T, E)`, if this is a `Result`.
  #[must_use]
  pub fn result_args(&self) -> Option<(Self, Self)> {
    match self.data() {
      TypeData::Nominal { decl, args, .. } if decl.module == "core" && decl.name == "Result" =>
        Some((
          args.first().cloned().unwrap_or_else(Self::unknown),
          args.get(1).cloned().unwrap_or_else(Self::unknown),
        )),
      _ => None,
    }
  }

  /// Renders this type in togi syntax, abbreviated past four record
  /// fields (for diagnostics). Deterministic.
  #[must_use]
  pub fn print_abbreviated(&self) -> String {
    match self.data() {
      TypeData::Record { fields, .. } if fields.len() > 4 => {
        let head: Vec<String> = fields
          .iter()
          .take(3)
          .map(|(name, ty)| format!("{name}: {}", ty.print_abbreviated()))
          .collect();
        format!("{{ {}, … }}", head.join(", "))
      },
      _ => format!("{self}"),
    }
  }
}
