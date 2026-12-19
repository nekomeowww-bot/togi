use super::Type;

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
