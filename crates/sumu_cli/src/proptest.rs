use std::fmt::Write as _;

use togi_cli::json::json_string;

pub const PROPERTY_CASES: usize = 20;

/// Largest `--seed` accepted unconditionally: `2^53 - 1`
/// (`Number.MAX_SAFE_INTEGER`). Printed seeds reach the user
/// through JavaScript `f64` rendering, so a larger seed is
/// accepted only when that rendering reproduces the supplied
/// seed exactly; otherwise the printed seed would be a different
/// `u64` and (in `Mixed` mode) replay different cases than the
/// ones that failed. Merely `f64`-matching *some* default seed is
/// not enough: it may match one test (replaying there by
/// `Rotate`) while another test falls through to `Mixed` with
/// the exact `u64`, whose printed seed then does not reproduce.
pub const MAX_SEED: u64 = 9_007_199_254_740_991;

/// Whether an external `--seed` may be used for this run: any
/// seed up to [`MAX_SEED`], and any larger seed whose JavaScript
/// `f64` rendering equals its supplied decimal string (see
/// [`seed_matches_js_rendering`]). Printed default seeds satisfy
/// this by construction -- they already are that rendering -- so
/// `Rotate` replay of a copied printed seed keeps working.
pub fn seed_is_replayable(seed: Option<u64>) -> bool {
  let Some(seed) = seed else {
    return true;
  };
  seed <= MAX_SEED || seed_matches_js_rendering(seed)
}

/// Whether the JavaScript rendering of `seed` (as an `f64`) is
/// exactly `seed`'s decimal string: the numeric value of the
/// shortest decimal that parses to the same `f64` (ECMAScript
/// `Number::toString`, ties to the even last digit) equals
/// `seed`. Seeds are below `1e21`, so the rendering is a plain
/// integer decimal, never exponential notation.
#[allow(
  clippy::float_cmp,
  clippy::cast_precision_loss,
  clippy::cast_possible_truncation,
  clippy::cast_sign_loss,
  reason = "the JS rendering of a seed is defined by this lossy conversion of a non-negative integer value"
)]
fn seed_matches_js_rendering(seed: u64) -> bool {
  let value = seed as f64;
  // The exact integer value of that `f64` (at most `2^64`).
  let exact = value as u128;
  let digits = exact.to_string().len();
  for significant in 1 ..= digits {
    let exponent = u32::try_from(digits - significant).unwrap_or(u32::MAX);
    let divisor = 10u128.pow(exponent);
    let mut quotient = exact / divisor;
    let remainder = exact % divisor;
    // Round to nearest, ties to even, as `Number::toString` does.
    if remainder * 2 > divisor || (remainder * 2 == divisor && quotient % 2 == 1) {
      quotient += 1;
    }
    let rendered = quotient * divisor;
    if rendered as f64 == value {
      return rendered == u128::from(seed);
    }
  }
  false
}

/// Cases generated per property test under `--fuzz` (ADR-0032): five
/// times the default count. The cases are the same deterministic
/// candidate cycle, so a `--fuzz` run is reproducible, never
/// wall-clock dependent.
pub const FUZZ_CASES: usize = 100;

/// The deterministic seed reported for one generated case of one
/// property test (ADR-0032: "a failing test prints its seed and
/// reruns identically"): an FNV-1a hash of the test name and the
/// case index, so the same failure prints the same seed on every
/// run while different cases of different tests print different
/// seeds.
#[must_use]
pub fn prop_seed(test_name: &str, case_index: usize) -> u64 {
  let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
  for byte in test_name
    .bytes()
    .chain(b"#".iter().copied())
    .chain(case_index.to_string().bytes())
  {
    hash ^= u64::from(byte);
    hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
  }
  hash
}

/// How an external `--seed` (when given) steers generated cases for
/// one test. With no seed, generation is the historical derivation
/// and output is byte-identical to before `--seed` existed.
#[derive(Clone, Copy)]
enum CaseSeeding {
  /// No `--seed`: case `i` takes candidate `(i + 7 * param) mod len`.
  Default,
  /// The seed is a default-mode printed seed for case `start` of this
  /// test: generation resumes at that case (wrapping), so the failing
  /// case is the first case run and reproduces exactly. Printed seeds
  /// reach the user through JavaScript `f64` rendering, so matching
  /// goes through `f64` equality, recovering the case whose rendered
  /// seed the user copied.
  Rotate(usize),
  /// Any other seed: mixed (splitmix64) with the test name, case and
  /// parameter indices to choose candidates, so different seeds
  /// generate different pairings while the same seed reruns identically.
  Mixed(u64),
}

#[allow(
  clippy::float_cmp,
  clippy::cast_precision_loss,
  reason = "matching a seed the user copied from JS f64 rendering is exactly this lossy comparison"
)]
fn resolve_case_seeding(test_name: &str, case_count: usize, seed: Option<u64>) -> CaseSeeding {
  let Some(seed) = seed else {
    return CaseSeeding::Default;
  };
  if let Some(start) =
    (0 .. case_count).find(|&index| prop_seed(test_name, index) as f64 == seed as f64)
  {
    return CaseSeeding::Rotate(start);
  }
  CaseSeeding::Mixed(seed)
}

/// The seeds printed for `case_count` cases of one test: the
/// historical per-case derivation with no `--seed` (byte-identical
/// output), or the run's effective seed for every case with one, so
/// a failing seeded run prints the seed that reproduces it.
fn case_seeds(test_name: &str, case_count: usize, seed: Option<u64>) -> Vec<u64> {
  seed.map_or_else(
    || {
      (0 .. case_count)
        .map(|index| prop_seed(test_name, index))
        .collect()
    },
    |seed| vec![seed; case_count],
  )
}

fn mixed_candidate_index(
  seed: u64,
  test_name: &str,
  case: usize,
  param: usize,
  len: usize,
) -> usize {
  let mut state =
    seed ^ prop_seed(test_name, case) ^ (param as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15);
  // splitmix64 finalizer: deterministic avalanche of the mixed state.
  state = (state ^ (state >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
  state = (state ^ (state >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
  state ^= state >> 31;
  let modulus = u64::try_from(len.max(1)).unwrap_or(u64::MAX);
  usize::try_from(state % modulus).unwrap_or(0)
}

/// One declared type's generated fields: `(name, type)` in order,
/// where a `None` name is a bare (positional) field.
type PropFields = Vec<(Option<String>, PropArgType)>;

/// The property-test argument shapes `sumu test` generates values for.
#[derive(Debug, Clone, PartialEq, Eq)]
enum PropArgType {
  Int,
  Number,
  Bool,
  String,
  Option(Box<Self>),
  Array(Box<Self>),
  /// A struct deriving `#[derive(Arbitrary)]` (ADR-0009): values are
  /// built field by field from each field type's candidates. A
  /// single unnamed field is a newtype and generates the field value
  /// itself, mirroring its JavaScript representation.
  Struct {
    name: String,
    fields: PropFields,
  },
  /// An enum deriving `#[derive(Arbitrary)]`: variants in declaration
  /// order, each with its payload fields and the enum's discriminant
  /// (`tag`) key. A unit variant generates its bare name string; a
  /// single bare payload generates `{ <tag>: '<variant>', value: … }`;
  /// named payloads generate `{ <tag>: '<variant>', field: … }` —
  /// exactly the JavaScript shapes the compiler emits for constructors.
  Enum {
    name: String,
    tag: String,
    variants: Vec<(String, PropFields)>,
  },
  /// Anything else (custom types without `derive(Arbitrary)`,
  /// `Unknown`, …): a single `undefined` argument, which fails inside
  /// the test rather than silently passing.
  Unsupported,
}

/// One generated argument value: its JavaScript expression and how it
/// reads in a counterexample report.
#[derive(Clone)]
struct PropValue {
  js: String,
  display: String,
}

/// The generation depth cap for nested `derive(Arbitrary)` structs:
/// beyond it (including self-recursive shapes) generation falls back
/// to the single `undefined` unsupported value.
const MAX_PROP_DEPTH: usize = 8;

/// The package context type resolution needs: the database, the
/// package (for module lookup) and the parallel tree/file lists of
/// the tested package. `trees[i]` is the item tree of `file_ids[i]`.
struct PropCtx<'a> {
  db: &'a togi_db::Database,
  package: togi_db::Package,
  trees: &'a [togi_hir::ModuleItemTree],
  file_ids: &'a [togi_db::SourceFile],
}

fn prop_arg_type(ctx: &PropCtx<'_>, tree_index: usize, ty: &togi_hir::Type) -> PropArgType {
  prop_arg_type_inner(ctx, tree_index, ty, &[], 0)
}

#[allow(
  clippy::too_many_lines,
  reason = "one type-resolution walk: builtins, generic substitution and declared struct/enum shapes belong together"
)]
fn prop_arg_type_inner(
  ctx: &PropCtx<'_>,
  tree_index: usize,
  ty: &togi_hir::Type,
  subst: &[(String, PropArgType)],
  depth: usize,
) -> PropArgType {
  let togi_hir::Type::Reference { names, args } = ty else {
    return PropArgType::Unsupported;
  };
  let tree = &ctx.trees[tree_index];
  // Built-in shapes are single-segment names only; a dotted name
  // (`a.Config`) goes straight to origin resolution below.
  if let [name] = names.as_slice() {
    match name.as_str() {
      "Int" => return PropArgType::Int,
      "Number" => return PropArgType::Number,
      "Bool" => return PropArgType::Bool,
      "String" => return PropArgType::String,
      "Option" if args.len() == 1 => {
        return PropArgType::Option(Box::new(prop_arg_type_inner(
          ctx,
          tree_index,
          tree.ty(args[0]),
          subst,
          depth,
        )));
      },
      "Array" if args.len() == 1 => {
        return PropArgType::Array(Box::new(prop_arg_type_inner(
          ctx,
          tree_index,
          tree.ty(args[0]),
          subst,
          depth,
        )));
      },
      _ => {
        if args.is_empty()
          && let Some((_, substituted)) = subst.iter().find(|(param, _)| param == name)
        {
          return substituted.clone();
        }
      },
    }
  }
  if depth >= MAX_PROP_DEPTH {
    return PropArgType::Unsupported;
  }
  // A struct or enum deriving `Arbitrary` (ADR-0009) generates
  // field-wise / variant-wise values; generic arguments substitute
  // for the declaration's type parameters. The declaration is found
  // by resolving the name path in the referring module to its
  // declaration origin (local, imported or namespace-qualified),
  // never by scanning the package for the first same-named type:
  // two modules may each declare a `Config`, and only the origin's
  // fields are the right shape.
  let Some(origin) = togi_types::signatures::resolve_type_path(
    ctx.db,
    ctx.package,
    tree,
    ctx.file_ids[tree_index],
    names,
  ) else {
    return PropArgType::Unsupported;
  };
  let Some(index) = ctx.file_ids.iter().position(|file| *file == origin.file) else {
    return PropArgType::Unsupported;
  };
  let candidate = &ctx.trees[index];
  let generic_subst = |generic_params: &[String]| -> Vec<(String, PropArgType)> {
    generic_params
      .iter()
      .zip(args.iter())
      .map(|(param, arg)| {
        (
          param.clone(),
          prop_arg_type_inner(ctx, tree_index, tree.ty(*arg), subst, depth + 1),
        )
      })
      .collect()
  };
  match origin.kind {
    togi_types::DeclKind::Struct => {
      let Some(item) = candidate.items.iter().find_map(|item| match item {
        togi_hir::Item::Struct(item) if item.id == origin.item && item.derives.arbitrary =>
          Some(item),
        _ => None,
      }) else {
        return PropArgType::Unsupported;
      };
      let inner_subst = generic_subst(&item.generic_params);
      let mut fields = Vec::with_capacity(item.fields.len());
      for field in &item.fields {
        if field.name.is_none() && item.fields.len() != 1 {
          return PropArgType::Unsupported;
        }
        fields.push((
          field.name.clone(),
          prop_arg_type_inner(ctx, index, candidate.ty(field.ty), &inner_subst, depth + 1),
        ));
      }
      PropArgType::Struct {
        name: item.name.clone(),
        fields,
      }
    },
    togi_types::DeclKind::Enum => {
      let Some(item) = candidate.items.iter().find_map(|item| match item {
        togi_hir::Item::Enum(item) if item.id == origin.item && item.derives.arbitrary =>
          Some(item),
        _ => None,
      }) else {
        return PropArgType::Unsupported;
      };
      let inner_subst = generic_subst(&item.generic_params);
      let mut variants = Vec::with_capacity(item.variants.len());
      for variant in &item.variants {
        if variant.fields.len() > 1 && variant.fields.iter().any(|field| field.name.is_none()) {
          return PropArgType::Unsupported;
        }
        let mut fields = Vec::with_capacity(variant.fields.len());
        for field in &variant.fields {
          fields.push((
            field.name.clone(),
            prop_arg_type_inner(ctx, index, candidate.ty(field.ty), &inner_subst, depth + 1),
          ));
        }
        variants.push((variant.name.clone(), fields));
      }
      PropArgType::Enum {
        name: item.name.clone(),
        tag: item.tag.clone(),
        variants,
      }
    },
    _ => PropArgType::Unsupported,
  }
}

/// The JavaScript object-literal key spelling for `name`: bare when
/// it is a valid identifier, a string literal otherwise.
fn js_key_text(name: &str) -> String {
  let mut chars = name.chars();
  let valid = chars
    .next()
    .is_some_and(|ch| ch.is_ascii_alphabetic() || ch == '_' || ch == '$')
    && name
      .chars()
      .all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '$');
  if valid {
    name.to_owned()
  } else {
    json_string(name)
  }
}

fn prop_value(js: impl Into<String>, display: impl Into<String>) -> PropValue {
  PropValue {
    js: js.into(),
    display: display.into(),
  }
}

/// Deterministic candidate values for one argument type: canonical
/// edge cases first, then a spread of ordinary values. `Some(v)` is
/// the JavaScript value `v` and `None` is `undefined` (the exported
/// `Option` boundary representation), so `Option<T>` candidates are
/// those of `T` plus `undefined`.
/// Candidates for a `derive(Arbitrary)` struct: field-wise object
/// values, or the bare field value for a newtype.
fn prop_struct_candidates(
  name: &str,
  fields: &[(Option<String>, PropArgType)],
  case_count: usize,
) -> Vec<PropValue> {
  if let Some((None, inner)) = fields.first() {
    // Newtype: the JavaScript value is the field value itself.
    return prop_candidates(inner, case_count)
      .into_iter()
      .map(|value| prop_value(value.js, format!("{name}({})", value.display)))
      .collect();
  }
  if fields.is_empty() {
    return vec![prop_value("{}", format!("{name} {{}}"))];
  }
  let per_field: Vec<Vec<PropValue>> = fields
    .iter()
    .map(|(_, ty)| prop_candidates(ty, case_count))
    .collect();
  (0 .. case_count)
    .map(|case| {
      let mut js_parts = Vec::with_capacity(fields.len());
      let mut display_parts = Vec::with_capacity(fields.len());
      for (index, (field, _)) in fields.iter().enumerate() {
        let list = &per_field[index];
        let value = &list[(case + index * 7) % list.len()];
        let key = field.as_deref().unwrap_or_default();
        js_parts.push(format!("{}: {}", js_key_text(key), value.js));
        display_parts.push(format!("{key}: {}", value.display));
      }
      prop_value(
        format!("{{{}}}", js_parts.join(", ")),
        format!("{name} {{ {} }}", display_parts.join(", ")),
      )
    })
    .collect()
}

/// Candidates for a `derive(Arbitrary)` enum: case `k` takes variant
/// `k mod variants.len()` (so every variant is generated within the
/// first cycle, and a `--seed` rotation/mix of the case index also
/// rotates the variant), with payloads chosen field-wise exactly like
/// struct fields. Recursive payloads bottom out through the depth cap
/// in [`prop_arg_type_inner`] (`Unsupported` → `undefined` deep inside),
/// the same policy as recursive structs.
fn prop_enum_candidates(
  name: &str,
  tag: &str,
  variants: &[(String, PropFields)],
  case_count: usize,
) -> Vec<PropValue> {
  if variants.is_empty() {
    return vec![prop_value("undefined", "undefined")];
  }
  let per_variant: Vec<Vec<Vec<PropValue>>> = variants
    .iter()
    .map(|(_, fields)| {
      fields
        .iter()
        .map(|(_, ty)| prop_candidates(ty, case_count))
        .collect()
    })
    .collect();
  (0 .. case_count.max(1))
    .map(|case| {
      let (variant_name, fields) = &variants[case % variants.len()];
      let qualified = format!("{name}::{variant_name}");
      if fields.is_empty() {
        // Unit variant: the bare name string, whatever the tag key.
        return prop_value(json_string(variant_name), qualified);
      }
      let lists = &per_variant[case % variants.len()];
      let pick = |lists: &[Vec<PropValue>], field_index: usize| {
        let list = &lists[field_index];
        list[(case + field_index * 7) % list.len()].clone()
      };
      if let [only] = fields.as_slice()
        && only.0.is_none()
      {
        let value = pick(lists, 0);
        return prop_value(
          format!(
            "{{{}: {}, value: {}}}",
            js_key_text(tag),
            json_string(variant_name),
            value.js
          ),
          format!("{qualified}({})", value.display),
        );
      }
      let mut js_parts = vec![format!(
        "{}: {}",
        js_key_text(tag),
        json_string(variant_name)
      )];
      let mut display_parts = Vec::with_capacity(fields.len());
      for (field_index, (field, _)) in fields.iter().enumerate() {
        let value = pick(lists, field_index);
        let key = field.as_deref().unwrap_or_default();
        js_parts.push(format!("{}: {}", js_key_text(key), value.js));
        display_parts.push(format!("{key}: {}", value.display));
      }
      prop_value(
        format!("{{{}}}", js_parts.join(", ")),
        format!("{qualified} {{ {} }}", display_parts.join(", ")),
      )
    })
    .collect()
}

fn prop_candidates(ty: &PropArgType, case_count: usize) -> Vec<PropValue> {
  match ty {
    PropArgType::Int => [
      "0", "1", "-1", "42", "-100", "2", "-2", "100", "-1000", "7", "-7", "123456", "-999", "3",
      "-3", "10", "-10", "999999", "5", "-5",
    ]
    .iter()
    .map(|value| prop_value(*value, *value))
    .collect(),
    PropArgType::Number => [
      "0", "1", "-1", "42", "-100", "0.5", "-0.5", "3.14", "1e10", "-1e10", "2.5", "-2.5", "100",
      "-100", "0.1", "123.456", "-999.9", "7.25", "1e-10", "999999",
    ]
    .iter()
    .map(|value| prop_value(*value, *value))
    .collect(),
    PropArgType::Bool => ["true", "false"]
      .iter()
      .map(|value| prop_value(*value, *value))
      .collect(),
    PropArgType::String => [
      "",
      "a",
      "hello",
      "Ada",
      "x",
      "hello world",
      "0",
      "true",
      "\n",
      "a b c",
      "zzzz",
      "long string for property tests",
      "A",
      "aa",
      "é",
      "  spaces  ",
      "42",
      "-1",
      "\t",
      "property",
    ]
    .iter()
    .map(|value| prop_value(json_string(value), json_string(value)))
    .collect(),
    PropArgType::Option(inner) => {
      let mut out = vec![prop_value("undefined", "None")];
      out.extend(
        prop_candidates(inner, case_count)
          .into_iter()
          .take(9)
          .map(|value| prop_value(value.js, format!("Some({})", value.display))),
      );
      out
    },
    PropArgType::Array(inner) => {
      let candidates = prop_candidates(inner, case_count);
      let at = |index: usize| {
        candidates.get(index % candidates.len().max(1)).map_or_else(
          || prop_value("undefined", "undefined"),
          |value| prop_value(value.js.clone(), value.display.clone()),
        )
      };
      let build = |values: &[PropValue]| {
        let js = values
          .iter()
          .map(|value| value.js.as_str())
          .collect::<Vec<_>>()
          .join(", ");
        let display = values
          .iter()
          .map(|value| value.display.as_str())
          .collect::<Vec<_>>()
          .join(", ");
        prop_value(format!("[{js}]"), format!("[{display}]"))
      };
      vec![
        build(&[]),
        build(&[at(0)]),
        build(&[at(0), at(2)]),
        build(&[at(1), at(2), at(3)]),
        build(&[at(4)]),
      ]
    },
    PropArgType::Struct { name, fields } => prop_struct_candidates(name, fields, case_count),
    PropArgType::Enum {
      name,
      tag,
      variants,
    } => prop_enum_candidates(name, tag, variants, case_count),
    PropArgType::Unsupported => vec![prop_value("undefined", "undefined")],
  }
}

struct PropTestCase {
  args: Vec<String>,
  display: String,
}

/// `case_count` deterministic cases: case `i` takes candidate
/// `(i + 7 * param_index) mod len` of each parameter, so the edge
/// candidates lead for the first parameter and every parameter still
/// cycles through many distinct pairings. An external seed steers
/// the choice per [`resolve_case_seeding`] (absent: byte-identical
/// to the historical derivation).
fn prop_cases(
  param_types: &[PropArgType],
  case_count: usize,
  test_name: &str,
  seed: Option<u64>,
) -> Vec<PropTestCase> {
  let seeding = resolve_case_seeding(test_name, case_count, seed);
  let candidates: Vec<Vec<PropValue>> = param_types
    .iter()
    .map(|ty| prop_candidates(ty, case_count))
    .collect();
  (0 .. case_count)
    .map(|case| {
      let mut args = Vec::with_capacity(candidates.len());
      let mut displays = Vec::with_capacity(candidates.len());
      for (index, list) in candidates.iter().enumerate() {
        let chosen = match seeding {
          CaseSeeding::Default => (case + index * 7) % list.len(),
          CaseSeeding::Rotate(start) =>
            ((start + case) % case_count.max(1) + index * 7) % list.len(),
          CaseSeeding::Mixed(seed) =>
            mixed_candidate_index(seed, test_name, case, index, list.len()),
        };
        let value = &list[chosen % list.len()];
        args.push(value.js.clone());
        displays.push(value.display.clone());
      }
      PropTestCase {
        args,
        display: displays.join(", "),
      }
    })
    .collect()
}

/// A parameterized `#[test]` function (ADR-0032): its generated cases
/// and whether a `false` return is a failure.
pub struct PropTestMeta {
  name: String,
  returns_bool: bool,
  cases: Vec<PropTestCase>,
  seeds: Vec<u64>,
}

pub fn collect_property_tests(
  db: &togi_db::Database,
  package: togi_db::Package,
  file_ids: &[togi_db::SourceFile],
  filter: Option<&str>,
  case_count: usize,
  seed: Option<u64>,
) -> Vec<PropTestMeta> {
  let trees: Vec<togi_hir::ModuleItemTree> = file_ids
    .iter()
    .map(|file_id| togi_hir::module_item_tree(db, *file_id))
    .collect();
  let ctx = PropCtx {
    db,
    package,
    trees: &trees,
    file_ids,
  };
  let mut metas = Vec::new();
  for (tree_index, tree) in trees.iter().enumerate() {
    for item in &tree.items {
      let togi_hir::Item::Function(item) = item else {
        continue;
      };
      if !item.is_test || item.params.is_empty() {
        continue;
      }
      if filter.is_some_and(|pattern| !item.name.contains(pattern)) {
        continue;
      }
      let param_types: Vec<PropArgType> = item
        .params
        .iter()
        .map(|param| {
          param.ty.map_or(PropArgType::Unsupported, |id| {
            prop_arg_type(&ctx, tree_index, tree.ty(id))
          })
        })
        .collect();
      let returns_bool = item.return_type.is_some_and(|id| {
        matches!(
          tree.ty(id),
          togi_hir::Type::Reference { names, .. } if names.len() == 1 && names[0] == "Bool"
        )
      });
      let cases = prop_cases(&param_types, case_count, &item.name, seed);
      let seeds = case_seeds(&item.name, cases.len(), seed);
      metas.push(PropTestMeta {
        name: item.name.clone(),
        returns_bool,
        cases,
        seeds,
      });
    }
  }
  metas
}

/// Renders the property-test metadata as the runner's `propTests`
/// JavaScript object: name -> `{bool, cases, displays, seeds}`.
pub fn render_prop_tests(metas: &[PropTestMeta]) -> String {
  let mut out = String::from("const propTests = {");
  for (index, meta) in metas.iter().enumerate() {
    if index > 0 {
      out.push(',');
    }
    let mut cases = String::from("[");
    for (case_index, case) in meta.cases.iter().enumerate() {
      if case_index > 0 {
        cases.push(',');
      }
      let _ = write!(cases, "[{}]", case.args.join(", "));
    }
    cases.push(']');
    let displays = meta
      .cases
      .iter()
      .map(|case| json_string(&case.display))
      .collect::<Vec<_>>()
      .join(",");
    let seeds = meta
      .seeds
      .iter()
      .map(|seed| json_string(&seed.to_string()))
      .collect::<Vec<_>>()
      .join(",");
    let _ = write!(
      out,
      "{}:{{\"bool\":{},\"cases\":{cases},\"displays\":[{displays}],\"seeds\":[{seeds}]}}",
      json_string(&meta.name),
      meta.returns_bool,
    );
  }
  out.push_str("};\n");
  out
}

/// Whether `ty` generates real values, recursively: an
/// [`PropArgType::Unsupported`] anywhere inside `Option`/`Array` or a
/// `derive(Arbitrary)` struct field also makes it unsupported, since
/// generation would otherwise embed `undefined` there.
fn prop_type_is_supported(ty: &PropArgType) -> bool {
  match ty {
    PropArgType::Unsupported => false,
    PropArgType::Option(inner) | PropArgType::Array(inner) => prop_type_is_supported(inner),
    PropArgType::Struct { fields, .. } => fields
      .iter()
      .all(|(_, field_ty)| prop_type_is_supported(field_ty)),
    PropArgType::Enum { variants, .. } => variants.iter().all(|(_, fields)| {
      fields
        .iter()
        .all(|(_, field_ty)| prop_type_is_supported(field_ty))
    }),
    PropArgType::Int | PropArgType::Number | PropArgType::Bool | PropArgType::String => true,
  }
}

/// A contract-derived test (ADR-0029): the generated cases for one
/// contracted function, to be called through its module's export.
pub struct ContractTestMeta {
  /// The runner-facing test name (`contract_<fn>`).
  name: String,
  /// The exported JavaScript function name.
  fn_name: String,
  /// The index of the defining module in the runner's module list.
  module_index: usize,
  cases: Vec<PropTestCase>,
  seeds: Vec<u64>,
  /// Why no cases were generated (an unsupported parameter type):
  /// the runner prints a visible skip note instead of calling the
  /// function with `undefined`.
  skip_reason: Option<String>,
}

/// Collects contract-derived tests: every non-test, plain (non-method,
/// non-generic) exported function with `#[requires(...)]` or
/// `#[ensures(...)]` clauses whose effect row is empty (pure: no
/// custom effects and no native `Js`/`Async` either, since only pure
/// functions are safe to call from the plain Node runner). Cases
/// reuse the property candidates, so `derive(Arbitrary)` parameters
/// generate field-wise values too. A contracted function with an
/// unsupported parameter type yields a skip entry instead of cases,
/// never a call with `undefined`.
pub fn collect_contract_tests(
  db: &togi_db::Database,
  package: togi_db::Package,
  file_ids: &[togi_db::SourceFile],
  filter: Option<&str>,
  seed: Option<u64>,
) -> Vec<ContractTestMeta> {
  let trees: Vec<togi_hir::ModuleItemTree> = file_ids
    .iter()
    .map(|file_id| togi_hir::module_item_tree(db, *file_id))
    .collect();
  let ctx = PropCtx {
    db,
    package,
    trees: &trees,
    file_ids,
  };
  let mut metas = Vec::new();
  for (tree_index, tree) in trees.iter().enumerate() {
    for item in &tree.items {
      let togi_hir::Item::Function(item) = item else {
        continue;
      };
      if item.is_test
        || item.is_method()
        || !item.generic_params.is_empty()
        || !item.is_exported_value(tree)
      {
        continue;
      }
      if filter.is_some_and(|pattern| !item.name.contains(pattern)) {
        continue;
      }
      let body = togi_hir::function_body_with_source_map(db, file_ids[tree_index], item.id).body;
      if body.requires.is_empty() && body.ensures.is_empty() {
        continue;
      }
      let row = togi_types::fn_effect_row(db, package, file_ids[tree_index], item.id);
      if !row.is_empty() {
        continue;
      }
      let param_types: Vec<PropArgType> = item
        .params
        .iter()
        .map(|param| {
          param.ty.map_or(PropArgType::Unsupported, |id| {
            prop_arg_type(&ctx, tree_index, tree.ty(id))
          })
        })
        .collect();
      if param_types.iter().any(|ty| !prop_type_is_supported(ty)) {
        metas.push(ContractTestMeta {
          name: format!("contract_{}", item.name),
          fn_name: item.js_name(),
          module_index: tree_index,
          cases: Vec::new(),
          seeds: Vec::new(),
          skip_reason: Some(format!("unsupported parameter type for `{}`", item.name)),
        });
        continue;
      }
      let test_name = format!("contract_{}", item.name);
      let cases = if param_types.is_empty() {
        vec![PropTestCase {
          args: Vec::new(),
          display: String::new(),
        }]
      } else {
        prop_cases(&param_types, PROPERTY_CASES, &test_name, seed)
      };
      let seeds = case_seeds(&test_name, cases.len(), seed);
      metas.push(ContractTestMeta {
        name: test_name,
        fn_name: item.js_name(),
        module_index: tree_index,
        cases,
        seeds,
        skip_reason: None,
      });
    }
  }
  metas
}

/// Renders the contract-derived metadata as the runner's
/// `contractTests` JavaScript array:
/// `[{name, fn, module, cases, displays, seeds, skip}]`, where `skip` is
/// `null` for runnable entries and the skip reason otherwise.
pub fn render_contract_tests(metas: &[ContractTestMeta]) -> String {
  let mut out = String::from("const contractTests = [");
  for (index, meta) in metas.iter().enumerate() {
    if index > 0 {
      out.push(',');
    }
    let mut cases = String::from("[");
    for (case_index, case) in meta.cases.iter().enumerate() {
      if case_index > 0 {
        cases.push(',');
      }
      let _ = write!(cases, "[{}]", case.args.join(", "));
    }
    cases.push(']');
    let displays = meta
      .cases
      .iter()
      .map(|case| json_string(&case.display))
      .collect::<Vec<_>>()
      .join(",");
    let skip = meta
      .skip_reason
      .as_deref()
      .map_or_else(|| "null".to_owned(), json_string);
    let seeds = meta
      .seeds
      .iter()
      .map(|seed| json_string(&seed.to_string()))
      .collect::<Vec<_>>()
      .join(",");
    let _ = write!(
      out,
      "{{\"name\":{},\"fn\":{},\"module\":{},\"cases\":{cases},\"displays\":[{displays}],\"seeds\":[{seeds}],\"skip\":{skip}}}",
      json_string(&meta.name),
      json_string(&meta.fn_name),
      meta.module_index,
    );
  }
  out.push_str("];\n");
  out
}

#[cfg(test)]
mod tests {
  use super::{MAX_SEED, seed_is_replayable};

  #[test]
  fn oversized_seed_must_equal_its_js_rendering() {
    // The reported repro: this seed `f64`-matches a default seed
    // (`contract_bad` case 0) but renders as `...1000`, so a
    // `Mixed` test would print a seed that does not reproduce it.
    assert!(!seed_is_replayable(Some(11_820_275_917_836_601_001)));
    // Its rendering round-trips exactly and reruns identically.
    assert!(seed_is_replayable(Some(11_820_275_917_836_601_000)));
    assert!(!seed_is_replayable(Some(u64::MAX)));
  }

  #[test]
  fn printed_default_seed_round_trips() {
    // `prop_seed("alwaysGreater", 0)` is `487931369498605177`;
    // JavaScript prints it as `487931369498605200`, which is not
    // the exact `f64` integer (`...184`) but is its rendering.
    assert!(!seed_is_replayable(Some(487_931_369_498_605_177)));
    assert!(seed_is_replayable(Some(487_931_369_498_605_200)));
  }

  #[test]
  fn small_seeds_are_always_replayable() {
    assert!(seed_is_replayable(None));
    assert!(seed_is_replayable(Some(42)));
    assert!(seed_is_replayable(Some(MAX_SEED)));
  }
}
