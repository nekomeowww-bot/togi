//! The interned type representation (ADR-0003, ADR-0017, ADR-0020/0021).
//!
//! A [`Type`] is a cheap handle on an interned [`TypeData`]: equal types
//! are built once per process and share storage, cloning is reference
//! counted, and equality is structural (so types from different salsa
//! queries compare equal when they are the same type). Types are
//! immutable values; inference works on the same representation plus
//! [`TypeData::Var`] / [`TypeData::RowVar`] inference variables, which
//! never survive into a finished query result (the checker prunes them:
//! an unbound variable becomes `Unknown`, an unbound row variable an
//! open record tail).
//!
//! Nominal identity is a [`DeclKey`]: the package-relative path of the
//! declaring module plus the declared name. `Option`/`Result` live in
//! the pseudo-module `core`. Two modules declaring a `Shape` therefore
//! have different types, and the same declaration reached through a
//! re-export keeps one identity.

use std::{cell::RefCell, collections::HashMap, fmt, sync::Arc};

thread_local! {
  static INTERN: RefCell<HashMap<TypeData, Arc<TypeData>>> =
    RefCell::new(HashMap::new());
}

/// The identity of a declared nominal type or alias.
///
/// The declaring module (a package-relative path, or `core`) and the
/// declared name.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct DeclKey {
  /// Package-relative path of the declaring module (`core` for built-ins).
  pub module: String,
  /// The declared name.
  pub name: String,
}

impl DeclKey {
  /// A declaration in `module` (a package-relative path).
  #[must_use]
  pub fn new(module: impl Into<String>, name: impl Into<String>) -> Self {
    Self {
      module: module.into(),
      name: name.into(),
    }
  }

  /// A built-in core declaration (`Option`, `Result`).
  #[must_use]
  pub fn core(name: impl Into<String>) -> Self {
    Self::new("core", name)
  }
}

/// The tail of a record type.
///
/// Closed records have exactly the listed fields; an open record (a
/// parameter annotation such as `{ name: String }`) accepts further
/// fields. [`RowTail::Var`] is an inference row variable and only exists
/// while a body is being checked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RowTail {
  /// Exactly the listed fields (every position but a parameter's).
  Closed,
  /// At least the listed fields (a parameter record annotation).
  Open,
  /// An inference row variable (internal to body checking).
  Var(u32),
}

/// One concrete effect in a row: an effect declaration (or a native
/// `Async`/`Js`, whose [`DeclKey`] is in the pseudo-module `core`)
/// applied to type arguments (`State<String>`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct EffectApp {
  /// The effect declaration this application is of.
  pub decl: DeclKey,
  /// The declared name (for printing; the identity is `decl`).
  pub name: String,
  /// Type arguments, in declaration order.
  pub args: Vec<Type>,
}

impl EffectApp {
  /// Whether this is a native effect (`Async` or `Js`).
  #[must_use]
  pub fn is_native(&self) -> bool {
    self.decl.module == "core" && (self.name == "Async" || self.name == "Js")
  }

  /// Rendered as written in a row (`Log`, `State<String>`).
  #[must_use]
  pub fn display(&self) -> String {
    if self.args.is_empty() {
      self.name.clone()
    } else {
      let args: Vec<String> = self.args.iter().map(ToString::to_string).collect();
      format!("{}<{}>", self.name, args.join(", "))
    }
  }
}

/// A row variable of an effect row.
///
/// [`EffectVar::Var`] is an inference variable and only exists while a
/// body is being checked; [`EffectVar::Param`] is a rigid effect
/// parameter declared by the enclosing generic function (`with e`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum EffectVar {
  /// An inference row variable (internal to body checking).
  Var(u32),
  /// A declared effect parameter (`<T, e>`), rigid while checking the
  /// declaring function and instantiated to a fresh variable at each
  /// use.
  Param {
    /// The declaring item's owner key.
    owner: String,
    /// The parameter's index within the declaration.
    index: u32,
    /// The written name (`e`), for printing.
    name: String,
  },
}

impl EffectVar {
  /// The written name of a declared effect parameter.
  #[must_use]
  pub fn param_name(&self) -> Option<&str> {
    match self {
      Self::Param { name, .. } => Some(name),
      Self::Var(_) => None,
    }
  }
}

/// A function's effect row (ADR-0007).
///
/// A set of concrete effects plus row variables for the open tail.
/// A written row carries at most one effect variable; an inferred
/// row may accumulate several while a body is checked, and keeps
/// them until it is pruned. Rows are unordered and duplicates
/// collapse when the checker builds them; display sorts concrete
/// effects with the natives last.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct EffectRow {
  /// Concrete effects, in the order they were added.
  pub effects: Vec<EffectApp>,
  /// Row variables (the open tail).
  pub vars: Vec<EffectVar>,
}

impl EffectRow {
  /// The empty (pure, closed) row.
  #[must_use]
  pub const fn empty() -> Self {
    Self {
      effects: Vec::new(),
      vars: Vec::new(),
    }
  }

  /// Whether the row is empty (pure and closed).
  #[must_use]
  pub const fn is_empty(&self) -> bool {
    self.effects.is_empty() && self.vars.is_empty()
  }

  /// The row joined with `+` as written in source, concrete effects
  /// sorted with the natives last, then the row variables in order.
  /// Empty for the pure row.
  #[must_use]
  pub fn display(&self) -> String {
    let mut parts: Vec<String> = self
      .sorted_effects()
      .iter()
      .map(EffectApp::display)
      .collect();
    for var in &self.vars {
      if let Some(name) = var.param_name() {
        parts.push(name.to_owned());
      }
      // An unbound inference variable prints as nothing: finished
      // results prune it away (see the checker's row pruning).
    }
    parts.join(" + ")
  }

  /// The concrete effects in canonical display order: non-natives
  /// first (by name), then `Async`, then `Js`.
  #[must_use]
  pub fn sorted_effects(&self) -> Vec<EffectApp> {
    let mut sorted = self.effects.clone();
    sorted.sort_by_key(|app| {
      (
        u8::from(app.is_native()),
        app.name.clone(),
        app.decl.module.clone(),
        app.display(),
      )
    });
    sorted.dedup();
    sorted
  }

  /// Whether a concrete effect with this declaration is in the row.
  #[must_use]
  pub fn contains_decl(&self, decl: &DeclKey) -> bool {
    self.effects.iter().any(|app| &app.decl == decl)
  }
}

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

impl fmt::Display for Type {
  fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    match self.data() {
      TypeData::Never => f.write_str("Never"),
      TypeData::Unknown | TypeData::Var(_) => f.write_str("Unknown"),
      TypeData::Extern => f.write_str("Extern"),
      TypeData::Unit => f.write_str("()"),
      TypeData::Bool => f.write_str("Bool"),
      TypeData::Number => f.write_str("Number"),
      TypeData::Int => f.write_str("Int"),
      TypeData::BigInt => f.write_str("BigInt"),
      TypeData::Str => f.write_str("String"),
      TypeData::Array(elem) => write!(f, "Array<{elem}>"),
      TypeData::Map(key, value) => write!(f, "Map<{key}, {value}>"),
      TypeData::Set(elem) => write!(f, "Set<{elem}>"),
      TypeData::Promise(inner) => write!(f, "Promise<{inner}>"),
      TypeData::Tuple(elems) => {
        f.write_str("(")?;
        for (index, elem) in elems.iter().enumerate() {
          if index > 0 {
            f.write_str(", ")?;
          }
          write!(f, "{elem}")?;
        }
        if elems.len() == 1 {
          f.write_str(",")?;
        }
        f.write_str(")")
      },
      TypeData::Function {
        params,
        ret,
        effects,
      } => {
        f.write_str("fn(")?;
        for (index, param) in params.iter().enumerate() {
          if index > 0 {
            f.write_str(", ")?;
          }
          write!(f, "{param}")?;
        }
        write!(f, ") -> {ret}")?;
        if !effects.is_empty() {
          write!(f, " with {}", effects.display())?;
        }
        Ok(())
      },
      TypeData::Record { fields, .. } => {
        f.write_str("{ ")?;
        for (index, (name, ty)) in fields.iter().enumerate() {
          if index > 0 {
            f.write_str(", ")?;
          }
          write!(f, "{name}: {ty}")?;
        }
        f.write_str(" }")
      },
      TypeData::Nominal { name, args, .. } => {
        f.write_str(name)?;
        if !args.is_empty() {
          f.write_str("<")?;
          for (index, arg) in args.iter().enumerate() {
            if index > 0 {
              f.write_str(", ")?;
            }
            write!(f, "{arg}")?;
          }
          f.write_str(">")?;
        }
        Ok(())
      },
      TypeData::Param { name, .. } => f.write_str(name),
      TypeData::Literal(text) => f.write_str(text),
      TypeData::Union(members) => {
        for (index, member) in members.iter().enumerate() {
          if index > 0 {
            f.write_str(" | ")?;
          }
          write!(f, "{member}")?;
        }
        Ok(())
      },
    }
  }
}

#[cfg(test)]
mod tests {
  use super::{DeclKey, Type};

  #[test]
  fn prints_types_in_togi_syntax() {
    assert_eq!(Type::int().to_string(), "Int");
    assert_eq!(Type::array(Type::string()).to_string(), "Array<String>");
    assert_eq!(Type::option(Type::int()).to_string(), "Option<Int>");
    assert_eq!(
      Type::record(vec![
        ("name".to_owned(), Type::string()),
        ("age".to_owned(), Type::int()),
      ])
      .to_string(),
      "{ name: String, age: Int }"
    );
    assert_eq!(
      Type::nominal(DeclKey::new("models.tg", "Task"), Vec::new()).to_string(),
      "Task"
    );
    assert_eq!(Type::unit().to_string(), "()");
    assert_eq!(Type::tuple(vec![Type::int()]).to_string(), "(Int,)");
    assert_eq!(
      Type::function(vec![Type::int()], Type::bool_()).to_string(),
      "fn(Int) -> Bool"
    );
  }

  #[test]
  fn equal_types_are_the_same_shape() {
    let a = Type::array(Type::int());
    let b = Type::new(a.data().clone());
    assert_eq!(a, b);
    assert!(std::ptr::eq(a.data(), b.data()), "interned to one shape");
  }
}
