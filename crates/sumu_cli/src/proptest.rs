use std::fmt::Write as _;

use togi_cli::json::json_string;

pub const PROPERTY_CASES: usize = 20;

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
    fields: Vec<(Option<String>, Self)>,
  },
  /// Anything else (custom types without `derive(Arbitrary)`,
  /// `Unknown`, …): a single `undefined` argument, which fails inside
  /// the test rather than silently passing.
  Unsupported,
}

/// One generated argument value: its JavaScript expression and how it
/// reads in a counterexample report.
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
  // A struct deriving `Arbitrary` (ADR-0009) generates field-wise
  // values; generic arguments substitute for the declaration's type
  // parameters. The struct is found by resolving the name path in
  // the referring module to its declaration origin (local, imported
  // or namespace-qualified), never by scanning the package for the
  // first same-named struct: two modules may each declare a
  // `Config`, and only the origin's fields are the right shape.
  let Some(origin) = togi_types::signatures::resolve_type_path(
    ctx.db,
    ctx.package,
    tree,
    ctx.file_ids[tree_index],
    names,
  )
  .filter(|origin| origin.kind == togi_types::DeclKind::Struct) else {
    return PropArgType::Unsupported;
  };
  let Some(index) = ctx.file_ids.iter().position(|file| *file == origin.file) else {
    return PropArgType::Unsupported;
  };
  let candidate = &ctx.trees[index];
  let Some(item) = candidate.items.iter().find_map(|item| match item {
    togi_hir::Item::Struct(item) if item.id == origin.item && item.derives.arbitrary => Some(item),
    _ => None,
  }) else {
    return PropArgType::Unsupported;
  };
  let mut inner_subst: Vec<(String, PropArgType)> = Vec::new();
  for (param, arg) in item.generic_params.iter().zip(args.iter()) {
    inner_subst.push((
      param.clone(),
      prop_arg_type_inner(ctx, tree_index, tree.ty(*arg), subst, depth + 1),
    ));
  }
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
        candidates.get(index).map_or_else(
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
/// cycles through many distinct pairings.
fn prop_cases(param_types: &[PropArgType], case_count: usize) -> Vec<PropTestCase> {
  let candidates: Vec<Vec<PropValue>> = param_types
    .iter()
    .map(|ty| prop_candidates(ty, case_count))
    .collect();
  (0 .. case_count)
    .map(|case| {
      let mut args = Vec::with_capacity(candidates.len());
      let mut displays = Vec::with_capacity(candidates.len());
      for (index, list) in candidates.iter().enumerate() {
        let value = &list[(case + index * 7) % list.len()];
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
      let cases = prop_cases(&param_types, case_count);
      let seeds = cases
        .iter()
        .enumerate()
        .map(|(index, _)| prop_seed(&item.name, index))
        .collect();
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
      .map(ToString::to_string)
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
      let cases = if param_types.is_empty() {
        vec![PropTestCase {
          args: Vec::new(),
          display: String::new(),
        }]
      } else {
        prop_cases(&param_types, PROPERTY_CASES)
      };
      let test_name = format!("contract_{}", item.name);
      let seeds = cases
        .iter()
        .enumerate()
        .map(|(index, _)| prop_seed(&test_name, index))
        .collect();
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
      .map(ToString::to_string)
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
