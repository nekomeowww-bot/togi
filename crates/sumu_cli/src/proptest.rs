use std::fmt::Write as _;

use togi_cli::json::json_string;

pub const PROPERTY_CASES: usize = 20;

/// The property-test argument shapes `sumu test` generates values for.
#[derive(Debug, Clone, PartialEq, Eq)]
enum PropArgType {
  Int,
  Number,
  Bool,
  String,
  Option(Box<Self>),
  Array(Box<Self>),
  /// Anything else (custom types, `Unknown`, …): a single `undefined`
  /// argument, which fails inside the test rather than silently passing.
  Unsupported,
}

/// One generated argument value: its JavaScript expression and how it
/// reads in a counterexample report.
struct PropValue {
  js: String,
  display: String,
}

fn prop_arg_type(tree: &togi_hir::ModuleItemTree, ty: &togi_hir::Type) -> PropArgType {
  let togi_hir::Type::Reference { names, args } = ty else {
    return PropArgType::Unsupported;
  };
  if names.len() != 1 {
    return PropArgType::Unsupported;
  }
  match names[0].as_str() {
    "Int" => PropArgType::Int,
    "Number" => PropArgType::Number,
    "Bool" => PropArgType::Bool,
    "String" => PropArgType::String,
    "Option" if args.len() == 1 =>
      PropArgType::Option(Box::new(prop_arg_type(tree, tree.ty(args[0])))),
    "Array" if args.len() == 1 =>
      PropArgType::Array(Box::new(prop_arg_type(tree, tree.ty(args[0])))),
    _ => PropArgType::Unsupported,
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
fn prop_candidates(ty: &PropArgType) -> Vec<PropValue> {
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
        prop_candidates(inner)
          .into_iter()
          .take(9)
          .map(|value| prop_value(value.js, format!("Some({})", value.display))),
      );
      out
    },
    PropArgType::Array(inner) => {
      let candidates = prop_candidates(inner);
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
    PropArgType::Unsupported => vec![prop_value("undefined", "undefined")],
  }
}

struct PropTestCase {
  args: Vec<String>,
  display: String,
}

/// `PROPERTY_CASES` deterministic cases: case `i` takes candidate
/// `(i + 7 * param_index) mod len` of each parameter, so the edge
/// candidates lead for the first parameter and every parameter still
/// cycles through many distinct pairings.
fn prop_cases(param_types: &[PropArgType]) -> Vec<PropTestCase> {
  let candidates: Vec<Vec<PropValue>> = param_types.iter().map(prop_candidates).collect();
  (0 .. PROPERTY_CASES)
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
}

pub fn collect_property_tests(
  db: &togi_db::Database,
  file_ids: &[togi_db::SourceFile],
  filter: Option<&str>,
) -> Vec<PropTestMeta> {
  let mut metas = Vec::new();
  for file_id in file_ids {
    let tree = togi_hir::module_item_tree(db, *file_id);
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
            prop_arg_type(&tree, tree.ty(id))
          })
        })
        .collect();
      let returns_bool = item.return_type.is_some_and(|id| {
        matches!(
          tree.ty(id),
          togi_hir::Type::Reference { names, .. } if names.len() == 1 && names[0] == "Bool"
        )
      });
      metas.push(PropTestMeta {
        name: item.name.clone(),
        returns_bool,
        cases: prop_cases(&param_types),
      });
    }
  }
  metas
}

/// Renders the property-test metadata as the runner's `propTests`
/// JavaScript object: name -> `{bool, cases, displays}`.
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
    let _ = write!(
      out,
      "{}:{{\"bool\":{},\"cases\":{cases},\"displays\":[{displays}]}}",
      json_string(&meta.name),
      meta.returns_bool,
    );
  }
  out.push_str("};\n");
  out
}
