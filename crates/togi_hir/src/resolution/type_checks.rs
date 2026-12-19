use super::{
  BTreeMap,
  BTreeSet,
  DUPLICATE_ITEM_CODE,
  Diagnostic,
  Item,
  JS_GLOBALS,
  MAX_DEPTH,
  ModuleItemTree,
  TextRange,
  TextSize,
  Type,
  TypeId,
  UNRESOLVED_TYPE_CODE,
  is_js_global,
};

/// One duplicate check under an explicit key (methods key by their
/// JavaScript name, so same-named methods on different types coexist).
pub(super) fn check_keyed(
  firsts: &mut BTreeMap<String, TextRange>,
  key: &str,
  display: &str,
  range: TextRange,
  diagnostics: &mut Vec<Diagnostic>,
  reported: &mut BTreeSet<(String, u32)>,
) {
  if key.is_empty() {
    return;
  }
  match firsts.get(key) {
    Some(first) =>
      if reported.insert((display.to_owned(), u32::from(range.start()))) {
        diagnostics.push(
          Diagnostic::new(
            DUPLICATE_ITEM_CODE,
            format!("duplicate item name `{display}`"),
            range,
          )
          .with_related("first defined here", *first),
        );
      },
    None => {
      firsts.insert(key.to_owned(), range);
    },
  }
}

/// Duplicate item names within each namespace. A name defined once as a
/// type and once as a value (`struct Number` next to a JS-global `Number`
/// use, or a `fn` sharing a struct's name) is not a duplicate; an import
/// binding duplicates in both namespaces but is reported only once.
#[allow(
  clippy::too_many_lines,
  reason = "one duplicate check per item kind, per namespace"
)]
pub(super) fn duplicate_diagnostics(
  tree: &ModuleItemTree,
  map: &crate::ModuleItemTreeSourceMap,
) -> Vec<Diagnostic> {
  let mut diagnostics = Vec::new();
  let mut value_first: BTreeMap<String, TextRange> = BTreeMap::new();
  let mut type_first: BTreeMap<String, TextRange> = BTreeMap::new();
  let mut reported: BTreeSet<(String, u32)> = BTreeSet::new();
  for item in &tree.items {
    let item_map = map.item(item.id());
    let fallback = item_map.range;
    match item {
      Item::Function(item) => {
        // Methods live in their type's namespace (`Shape$area`):
        // two types may declare a method of the same name, and a
        // method never duplicates a plain function of its name.
        let (key, display) = item.receiver.as_ref().map_or_else(
          || (item.name.clone(), item.name.clone()),
          |receiver| {
            (
              item.js_name(),
              format!("{}::{}", receiver.base_name(), item.name),
            )
          },
        );
        check_keyed(
          &mut value_first,
          &key,
          &display,
          item_map.name.unwrap_or(fallback),
          &mut diagnostics,
          &mut reported,
        );
      },
      Item::Import(item) =>
        for (binding, range) in item.bindings.iter().zip(&item_map.imports) {
          check_keyed(
            &mut value_first,
            &binding.local,
            &binding.local,
            *range,
            &mut diagnostics,
            &mut reported,
          );
          check_keyed(
            &mut type_first,
            &binding.local,
            &binding.local,
            *range,
            &mut diagnostics,
            &mut reported,
          );
        },
      Item::Struct(item) => {
        check_keyed(
          &mut type_first,
          &item.name,
          &item.name,
          item_map.name.unwrap_or(fallback),
          &mut diagnostics,
          &mut reported,
        );
      },
      Item::Enum(item) => {
        check_keyed(
          &mut type_first,
          &item.name,
          &item.name,
          item_map.name.unwrap_or(fallback),
          &mut diagnostics,
          &mut reported,
        );
      },
      Item::TypeAlias(item) => {
        check_keyed(
          &mut type_first,
          &item.name,
          &item.name,
          item_map.name.unwrap_or(fallback),
          &mut diagnostics,
          &mut reported,
        );
      },
      Item::Effect(item) => {
        check_keyed(
          &mut type_first,
          &item.name,
          &item.name,
          item_map.name.unwrap_or(fallback),
          &mut diagnostics,
          &mut reported,
        );
      },
      Item::EffectAlias(item) => {
        check_keyed(
          &mut type_first,
          &item.name,
          &item.name,
          item_map.name.unwrap_or(fallback),
          &mut diagnostics,
          &mut reported,
        );
      },
      Item::TopLevel(_)
      | Item::ExportNamed(_)
      | Item::ExportAll(_)
      | Item::ExportDefault(_)
      | Item::Unsupported(_) => {},
    }
  }
  diagnostics
}

/// Checks every reference type reachable from `id` against `scope` (which
/// must already contain the built-in types), reporting unresolved names.
pub(super) fn walk_type(
  types: &[Type],
  ranges: &[TextRange],
  id: TypeId,
  scope: &BTreeSet<String>,
  diagnostics: &mut Vec<Diagnostic>,
  depth: usize,
) {
  if depth > MAX_DEPTH {
    return;
  }
  let index = usize::try_from(id.0).unwrap_or(usize::MAX);
  let Some(ty) = types.get(index) else {
    return;
  };
  let range = ranges
    .get(index)
    .copied()
    .unwrap_or_else(|| TextRange::empty(TextSize::from(0)));
  match ty {
    Type::Reference { names, args } => {
      if let Some(first) = names.first()
        && !first.is_empty()
      {
        // A dotted reference (`THREE.Mesh`) resolves its first segment
        // against the JS globals too: members of extern values are JS.
        let known = scope.contains(first) || (names.len() > 1 && is_js_global(first));
        if !known {
          let mut candidates = scope.clone();
          if names.len() > 1 {
            candidates.extend(JS_GLOBALS.iter().map(|name| (*name).to_owned()));
          }
          diagnostics.push(Diagnostic::new(
            UNRESOLVED_TYPE_CODE,
            unknown_message("type", first, did_you_mean(first, &candidates)),
            range,
          ));
        }
      }
      for arg in args {
        walk_type(types, ranges, *arg, scope, diagnostics, depth + 1);
      }
    },
    Type::Tuple(elements) | Type::Union(elements) =>
      for element in elements {
        walk_type(types, ranges, *element, scope, diagnostics, depth + 1);
      },
    Type::Record(fields) =>
      for field in fields {
        walk_type(types, ranges, field.ty, scope, diagnostics, depth + 1);
      },
    Type::Function {
      params,
      ret,
      effects,
    } => {
      for param in params {
        walk_type(types, ranges, *param, scope, diagnostics, depth + 1);
      }
      if let Some(ret) = ret {
        walk_type(types, ranges, *ret, scope, diagnostics, depth + 1);
      }
      walk_effect_terms(
        TypeWalk {
          types,
          ranges,
          scope,
          diagnostics,
          depth: depth + 1,
        },
        effects,
        range,
      );
    },
    Type::Refined(inner) => {
      walk_type(types, ranges, *inner, scope, diagnostics, depth + 1);
    },
    Type::Literal(_) | Type::Unsupported { .. } => {},
  }
}

/// Checks the effect terms of a row (`with Log + State<String> + e`)
/// against `scope` (which includes the native `Async`/`Js` and the
/// enclosing item's generic parameters): a lowercase term must be a
/// declared effect variable, any other term an effect or alias in
/// scope. The term's type arguments are walked like any nested type.
/// Diagnostics point at the type's range (the function type, row or
/// item being walked carries no per-term range in HIR).
pub(super) struct TypeWalk<'a> {
  pub(super) types: &'a [Type],
  pub(super) ranges: &'a [TextRange],
  pub(super) scope: &'a BTreeSet<String>,
  pub(super) diagnostics: &'a mut Vec<Diagnostic>,
  pub(super) depth: usize,
}

pub(super) fn walk_effect_terms(
  walk: TypeWalk<'_>,
  terms: &[crate::EffectTermHir],
  range: TextRange,
) {
  let TypeWalk {
    types,
    ranges,
    scope,
    diagnostics,
    depth,
  } = walk;
  if depth > MAX_DEPTH {
    return;
  }
  for term in terms {
    let name = term.name.trim();
    if name.is_empty() {
      continue;
    }
    if name
      .chars()
      .next()
      .is_some_and(|first| first.is_lowercase() || first == '_')
    {
      if !scope.contains(name) {
        diagnostics.push(Diagnostic::new(
          UNRESOLVED_TYPE_CODE,
          unknown_message("effect variable", name, None),
          range,
        ));
      }
    } else if !scope.contains(name) {
      diagnostics.push(Diagnostic::new(
        UNRESOLVED_TYPE_CODE,
        unknown_message("effect", name, did_you_mean(name, scope)),
        range,
      ));
    }
    for arg in &term.args {
      walk_type(types, ranges, *arg, scope, diagnostics, depth + 1);
    }
  }
}

pub(super) fn unknown_message(kind: &str, name: &str, suggestion: Option<String>) -> String {
  // A name's text never carries trivia into a message (ADR-0008): the
  // trimmed spelling is the only one ever spelled out.
  let name = name.trim();
  suggestion.map_or_else(
    || format!("unknown {kind} `{name}`"),
    |suggestion| format!("unknown {kind} `{name}`; did you mean `{suggestion}`?"),
  )
}

/// The closest candidate to `name` by edit distance, if close enough for a
/// typo to be plausible. The threshold is tight relative to the name
/// length — a one-letter name never gets a suggestion, a short one only a
/// one-edit neighbour — so unrelated short names (`var` → `Map`,
/// `m` → `p`) are not suggested. Ties break towards the lexicographically
/// smallest candidate, so suggestions are deterministic. Callers pass
/// only same-namespace, same-kind candidates that themselves resolve.
pub(super) fn did_you_mean(name: &str, candidates: &BTreeSet<String>) -> Option<String> {
  let name = name.trim();
  let length = name.chars().count();
  if length <= 1 {
    return None;
  }
  let threshold = if length <= 4 { 1 } else { 2 };
  let mut best: Option<(usize, &str)> = None;
  for candidate in candidates {
    let distance = edit_distance(name, candidate);
    if distance > threshold {
      continue;
    }
    match best {
      Some((best_distance, _)) if distance >= best_distance => {},
      _ => best = Some((distance, candidate.as_str())),
    }
  }
  best.map(|(_, candidate)| candidate.to_owned())
}

/// The one declared field `name` evidently means — by prefix either way
/// (`h` → `height`) or by close edit distance (`wdith` → `width`) — or
/// `None` when it matches none or several.
pub(super) fn matched_field(name: &str, declared: &[String]) -> Option<String> {
  let mut matches: BTreeSet<String> = declared
    .iter()
    .filter(|field| field.starts_with(name) || name.starts_with(field.as_str()))
    .cloned()
    .collect();
  let candidates: BTreeSet<String> = declared.iter().cloned().collect();
  if let Some(suggestion) = did_you_mean(name, &candidates) {
    matches.insert(suggestion);
  }
  (matches.len() == 1).then(|| matches.into_iter().next().expect("one match"))
}

pub(super) fn edit_distance(left: &str, right: &str) -> usize {
  let left: Vec<char> = left.chars().collect();
  let right: Vec<char> = right.chars().collect();
  if left.is_empty() {
    return right.len();
  }
  if right.is_empty() {
    return left.len();
  }
  let mut previous: Vec<usize> = (0 ..= right.len()).collect();
  let mut current: Vec<usize> = vec![0; right.len() + 1];
  for (i, left_char) in left.iter().enumerate() {
    current[0] = i + 1;
    for (j, right_char) in right.iter().enumerate() {
      let cost = usize::from(left_char != right_char);
      current[j + 1] = (previous[j + 1] + 1)
        .min(current[j] + 1)
        .min(previous[j] + cost);
    }
    std::mem::swap(&mut previous, &mut current);
  }
  previous[right.len()]
}

/// Whether `name` starts with an uppercase letter (`PascalCase`, ADR-0022):
/// in a pattern such a name always denotes a variant or constant.
pub(super) fn is_pascal_case(name: &str) -> bool {
  name.chars().next().is_some_and(char::is_uppercase)
}
