use super::{Type, specialize_array_pat};

/// One usefulness state: (matrix, query, column types, column
/// minimum lengths), the recursion key of [`super::Checker::useful`].
pub(super) type UsefulState = (Vec<Vec<Pat>>, Vec<Pat>, Vec<Type>, Vec<usize>);

/// A pattern normalized for exhaustiveness analysis (see
/// [`super::Checker::analyze_match`]). Bindings and `_` are wildcards;
/// a constructor pattern carries its argument types (for the
/// nested columns) and field names (for witness printing).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) enum Pat {
  Wildcard,
  /// Matches nothing (a type test against a disjoint concrete type).
  Never,
  /// A specific test that covers nothing enumerable (a type test
  /// or structural pattern against an opaque subject).
  Opaque,
  Lit(LitKey),
  Ctor(CtorPat),
  Array(ArrayData),
  Or(Vec<Self>),
}

/// One array pattern normalized as prefix elements, a middle-slice
/// pattern, and suffix elements (exact-length when `exact` is set,
/// in which case the middle is empty).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) struct ArrayData {
  pub(super) prefix: Vec<Pat>,
  pub(super) middle: Box<Pat>,
  pub(super) suffix: Vec<Pat>,
  pub(super) exact: Option<usize>,
}

/// A constructor pattern (or a witness constructor).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) struct CtorPat {
  pub(super) id: CtorId,
  pub(super) args: Vec<Pat>,
  pub(super) arg_names: Vec<Option<String>>,
  pub(super) arg_types: Vec<Type>,
}

/// A literal constructor key. Numbers compare by value
/// (`SameValueZero`, ADR-0025): integers as integers, other
/// numbers by bit pattern with `-0` canonicalized to `0`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) enum LitKey {
  Str(String),
  Bool(bool),
  Int(i128),
  Float(u64),
  BigInt(String),
  /// A range that did not expand (opaque literal identity).
  Range(String),
}

/// The identity of a constructor in a domain signature. Enum
/// variants carry their declaration, so same-named variants of
/// different enums never unify; arrays split by length.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) enum CtorId {
  Variant(crate::ty::DeclKey, String),
  Struct(crate::ty::DeclKey),
  /// `Some` / `None` / `Ok` / `Err`.
  Core(String),
  Tuple,
  Record,
  Bool(bool),
  Unit,
  Lit(LitKey),
  ArrayExact(usize),
  ArrayInterval {
    /// The smallest length in the unbounded segment.
    lo: usize,
    /// How many leading elements the segment's arguments split off
    /// before the tail-array argument: the segment start minus the
    /// longest suffix any pattern in the column carries, so suffix
    /// elements always land in the tail slice.
    front: usize,
  },
}

/// One constructor of a domain signature.
#[derive(Debug, Clone)]
pub(super) struct CtorInfo {
  pub(super) id: CtorId,
  pub(super) arg_types: Vec<Type>,
  pub(super) arg_names: Vec<Option<String>>,
}

/// A domain signature: its constructors, and whether they could
/// jointly be complete (finite domains). Open domains (`String`,
/// `Unknown`, …) report no constructors and never complete.
#[derive(Debug, Clone)]
pub(super) struct DomainInfo {
  pub(super) ctors: Vec<CtorInfo>,
  pub(super) complete_possible: bool,
}

impl DomainInfo {
  pub(super) const fn opaque() -> Self {
    Self {
      ctors: Vec::new(),
      complete_possible: false,
    }
  }
}

/// Whether `pat` matches every value of its column type.
pub(super) fn is_wildcard_pat(pat: &Pat) -> bool {
  match pat {
    Pat::Wildcard => true,
    Pat::Or(alternatives) => !alternatives.is_empty() && alternatives.iter().all(is_wildcard_pat),
    Pat::Array(ap) =>
      ap.exact.is_none()
        && ap.prefix.is_empty()
        && ap.suffix.is_empty()
        && matches!(ap.middle.as_ref(), Pat::Wildcard),
    _ => false,
  }
}

/// The default matrix: rows headed by a wildcard, column dropped.
pub(super) fn default_matrix(matrix: &[Vec<Pat>]) -> Vec<Vec<Pat>> {
  matrix
    .iter()
    .filter_map(|row| match row.split_first() {
      Some((first, _)) if is_wildcard_pat(first) => Some(row[1 ..].to_vec()),
      _ => None,
    })
    .collect()
}

/// Whether any row of `matrix` matches constructor `ctor`.
pub(super) fn signature_covers(matrix: &[Vec<Pat>], ctor: &CtorInfo) -> bool {
  matrix.iter().any(|row| {
    row.split_first().is_some_and(|(first, rest)| {
      !specialize_pat(first, rest, &ctor.id, ctor.arg_types.len()).is_empty()
    })
  })
}

/// Specializes every row of `matrix` by constructor `ctor_id`
/// (Maranget's `S(·, c)`): rows headed by that constructor unwrap
/// to their arguments, wildcard rows expand to wildcards, and
/// other rows drop out.
pub(super) fn specialize_matrix(
  matrix: &[Vec<Pat>],
  ctor_id: &CtorId,
  argc: usize,
) -> Vec<Vec<Pat>> {
  let mut out = Vec::new();
  for row in matrix {
    if let Some((first, rest)) = row.split_first() {
      out.extend(specialize_pat(first, rest, ctor_id, argc));
    }
  }
  out
}

pub(super) fn specialize_pat(
  pat: &Pat,
  rest: &[Pat],
  ctor_id: &CtorId,
  argc: usize,
) -> Vec<Vec<Pat>> {
  match pat {
    Pat::Ctor(ctor) if ctor.id == *ctor_id => {
      let mut ctor_args = ctor.args.clone();
      ctor_args.resize(argc, Pat::Wildcard);
      ctor_args.truncate(argc);
      let mut row = ctor_args;
      row.extend_from_slice(rest);
      vec![row]
    },
    Pat::Lit(key) if *ctor_id == CtorId::Lit(key.clone()) => vec![rest.to_vec()],
    Pat::Array(ap) => specialize_array_pat(ap, ctor_id).map_or_else(Vec::new, |mut args| {
      args.extend_from_slice(rest);
      vec![args]
    }),
    Pat::Or(alternatives) => alternatives
      .iter()
      .flat_map(|alternative| specialize_pat(alternative, rest, ctor_id, argc))
      .collect(),
    Pat::Wildcard if is_wildcard_pat(pat) => {
      let mut row = vec![Pat::Wildcard; argc];
      row.extend_from_slice(rest);
      vec![row]
    },
    _ => Vec::new(),
  }
}
