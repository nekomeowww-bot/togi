//! Name resolution (ADR-0023): lexical scopes per block, `let` shadowing,
//! module items visible in any order, and separate value and type
//! namespaces. Unresolved value names fall back to a fixed, sorted list of
//! JavaScript globals ([`JS_GLOBALS`]); unresolved type names fall back to
//! the built-in type names ([`BUILTIN_TYPES`]). Anything else is a
//! diagnostic with a "did you mean" suggestion when a close name is in
//! scope. Resolution operates on HIR plus its source maps and never panics
//! on broken trees: every arena access is checked.

use std::collections::{BTreeMap, BTreeSet};

use togi_db::{
  ASSIGN_TO_IMMUTABLE_CODE,
  DUPLICATE_ITEM_CODE,
  Db,
  Diagnostic,
  EXPORT_STAR_CLASH_CODE,
  IMPORT_CYCLE_CODE,
  MISSING_EXPORT_CODE,
  Package,
  SourceFile,
  TAG_FIELD_CLASH_CODE,
  UNRESOLVED_MODULE_CODE,
  UNRESOLVED_NAME_CODE,
  UNRESOLVED_TYPE_CODE,
};
use togi_syntax::{Fix, TextEdit, TextRange, TextSize};

use crate::{
  Body,
  BodySourceMap,
  Expr,
  ExprId,
  ForIterable,
  IfCondition,
  Item,
  ItemId,
  ModuleItemTree,
  ModuleResolution,
  Pattern,
  PatternId,
  ResolvedBody,
  Statement,
  Type,
  TypeId,
  lowering::{function_body, function_body_with_source_map, module_item_tree_with_source_map},
};

/// The built-in type names (the spec's list), sorted. They live only in
/// the type namespace: `Number` the type does not clash with the `Number`
/// JavaScript global of the same name in the value namespace.
pub const BUILTIN_TYPES: &[&str] = &[
  "Array", "BigInt", "Bool", "Int", "JsArray", "JsMap", "Jsx", "Map", "Never", "Number", "Option",
  "Promise", "Result", "Set", "String", "Unknown",
];

/// The JavaScript globals a bare value name may fall back to (ADR-0019):
/// ECMAScript built-ins plus the common Web/Node globals, sorted (byte
/// order). A fixed list, so resolution is deterministic and testable.
pub const JS_GLOBALS: &[&str] = &[
  "AbortController",
  "AbortSignal",
  "AggregateError",
  "Array",
  "ArrayBuffer",
  "Atomics",
  "BigInt",
  "BigInt64Array",
  "BigUint64Array",
  "Blob",
  "Boolean",
  "Buffer",
  "DataView",
  "Date",
  "Element",
  "Error",
  "EvalError",
  "Event",
  "EventTarget",
  "File",
  "Float32Array",
  "Float64Array",
  "FormData",
  "HTMLElement",
  "Headers",
  "Infinity",
  "Int16Array",
  "Int32Array",
  "Int8Array",
  "IntersectionObserver",
  "JSON",
  "Map",
  "Math",
  "MutationObserver",
  "NaN",
  "Node",
  "Number",
  "Object",
  "Promise",
  "Proxy",
  "RangeError",
  "ReferenceError",
  "Reflect",
  "RegExp",
  "Request",
  "ResizeObserver",
  "Response",
  "Set",
  "SharedArrayBuffer",
  "String",
  "Symbol",
  "SyntaxError",
  "TextDecoder",
  "TextEncoder",
  "TypeError",
  "URIError",
  "URL",
  "URLSearchParams",
  "WeakMap",
  "WeakRef",
  "WeakSet",
  "XMLHttpRequest",
  "__dirname",
  "__filename",
  "alert",
  "atob",
  "btoa",
  "cancelAnimationFrame",
  "clearInterval",
  "clearTimeout",
  "console",
  "crypto",
  "decodeURI",
  "decodeURIComponent",
  "document",
  "encodeURI",
  "encodeURIComponent",
  "eval",
  "exports",
  "fetch",
  "globalThis",
  "isFinite",
  "isNaN",
  "localStorage",
  "location",
  "module",
  "navigator",
  "parseFloat",
  "parseInt",
  "performance",
  "process",
  "queueMicrotask",
  "requestAnimationFrame",
  "require",
  "self",
  "sessionStorage",
  "setInterval",
  "setTimeout",
  "structuredClone",
  "undefined",
  "window",
];

fn is_js_global(name: &str) -> bool {
  JS_GLOBALS.binary_search(&name).is_ok()
}

/// Depth guards: lowering is recursive over the CST too, but resolution
/// must not overflow the stack on deeply nested broken input.
const MAX_DEPTH: usize = 512;

/// Resolves a whole module: duplicate items (per namespace), unresolved
/// type names in signatures and type declarations, and the module links
/// (missing exports, `export *` clashes, import cycles, ADR-0031/0018).
#[salsa::tracked(returns(clone))]
pub fn resolve_module(db: &dyn Db, package: Package, file: SourceFile) -> ModuleResolution {
  let with = module_item_tree_with_source_map(db, file);
  let tree = &with.tree;
  let map = &with.source_map;
  let mut diagnostics = duplicate_diagnostics(tree, map);
  let declared_types = declared_type_names(tree);
  for item in &tree.items {
    let mut scope = declared_types.clone();
    scope.extend(BUILTIN_TYPES.iter().map(|name| (*name).to_owned()));
    match item {
      Item::Function(item) => {
        scope.extend(item.generic_params.iter().cloned());
        for param in &item.params {
          if let Some(ty) = param.ty {
            walk_type(
              &tree.types,
              &map.type_ranges,
              ty,
              &scope,
              &mut diagnostics,
              0,
            );
          }
        }
        if let Some(ty) = item.return_type {
          walk_type(
            &tree.types,
            &map.type_ranges,
            ty,
            &scope,
            &mut diagnostics,
            0,
          );
        }
      },
      Item::Struct(item) => {
        scope.extend(item.generic_params.iter().cloned());
        for field in &item.fields {
          walk_type(
            &tree.types,
            &map.type_ranges,
            field.ty,
            &scope,
            &mut diagnostics,
            0,
          );
        }
      },
      Item::Enum(item) => {
        scope.extend(item.generic_params.iter().cloned());
        for variant in &item.variants {
          for field in &variant.fields {
            walk_type(
              &tree.types,
              &map.type_ranges,
              field.ty,
              &scope,
              &mut diagnostics,
              0,
            );
          }
        }
        diagnostics.extend(tag_clash_diagnostics(item, map.item(item.id)));
      },
      Item::TypeAlias(item) => {
        scope.extend(item.generic_params.iter().cloned());
        walk_type(
          &tree.types,
          &map.type_ranges,
          item.ty,
          &scope,
          &mut diagnostics,
          0,
        );
      },
      Item::TopLevel(_)
      | Item::Import(_)
      | Item::ExportNamed(_)
      | Item::ExportAll(_)
      | Item::ExportDefault(_)
      | Item::Unsupported(_) => {},
    }
  }
  diagnostics.extend(link_diagnostics(db, package, file, tree, map));
  ModuleResolution { diagnostics }
}

/// The exports a relative `.tg` specifier in another module resolves to.
enum LinkTarget {
  /// Not a relative togi path: passes through unchecked (ADR-0031).
  External,
  /// No file with the resolved package-relative path.
  Missing,
  /// The target module's expanded exports.
  Found(crate::ModuleExports),
}

fn link_target(db: &dyn Db, package: Package, from_path: &str, source: &str) -> LinkTarget {
  let Some(target_path) = crate::resolve_togi_specifier(from_path, source) else {
    return LinkTarget::External;
  };
  togi_db::package_file(db, package, target_path).map_or(LinkTarget::Missing, |target| {
    LinkTarget::Found(crate::lowering::module_exports(db, package, target))
  })
}

/// The `togi/unresolved-module` diagnostic for a `.tg` specifier naming
/// no file in the package.
fn unresolved_module(source: &str, range: TextRange) -> Diagnostic {
  Diagnostic::new(
    UNRESOLVED_MODULE_CODE,
    format!("module `{source}` was not found in this package"),
    range,
  )
}

fn missing_export(
  source: &str,
  imported: &str,
  exports: &crate::ModuleExports,
  range: TextRange,
) -> Diagnostic {
  let candidates: BTreeSet<String> = exports.names.iter().cloned().collect();
  let message = did_you_mean(imported, &candidates).map_or_else(
    || format!("module `{source}` does not export `{imported}`"),
    |suggestion| {
      format!("module `{source}` does not export `{imported}`; did you mean `{suggestion}`?")
    },
  );
  Diagnostic::new(MISSING_EXPORT_CODE, message, range)
}

/// The names this module exports explicitly (never through `export *`),
/// reporting a name exported twice (`togi/duplicate-item`): those names
/// win over any star clash (ADR-0018).
fn explicit_export_names(
  tree: &ModuleItemTree,
  map: &crate::ModuleItemTreeSourceMap,
  diagnostics: &mut Vec<Diagnostic>,
) -> BTreeSet<String> {
  let mut explicit: BTreeSet<String> = BTreeSet::new();
  let mut export_name = |name: &str, range: TextRange| {
    if !explicit.insert(name.to_owned()) {
      diagnostics.push(Diagnostic::new(
        DUPLICATE_ITEM_CODE,
        format!("duplicate export of `{name}`"),
        range,
      ));
    }
  };
  for item in &tree.items {
    let item_map = map.item(item.id());
    let name_range = item_map.name.unwrap_or(item_map.range);
    match item {
      Item::Function(item) if item.exported => export_name(&item.name, name_range),
      Item::Struct(item) if item.exported => export_name(&item.name, name_range),
      Item::Enum(item) if item.exported => export_name(&item.name, name_range),
      Item::TypeAlias(item) if item.exported => export_name(&item.name, name_range),
      Item::ExportNamed(item) =>
        for (specifier, range) in item.specifiers.iter().zip(&item_map.specifiers) {
          export_name(specifier.exported(), *range);
        },
      Item::ExportAll(item) =>
        if let Some(name) = &item.name {
          export_name(name, item_map.range);
        },
      Item::ExportDefault(_) => export_name("default", item_map.range),
      _ => {},
    }
  }
  explicit
}

/// Cross-module checks for one module (ADR-0031, ADR-0018): every
/// relative `.tg` import/re-export target must be in the package and
/// export what is taken from it, no two `export *` may bring in the same
/// name, and no import cycle may pass through this module.
fn link_diagnostics(
  db: &dyn Db,
  package: Package,
  file: SourceFile,
  tree: &ModuleItemTree,
  map: &crate::ModuleItemTreeSourceMap,
) -> Vec<Diagnostic> {
  let mut diagnostics = Vec::new();
  let from_path = file.path(db);
  let explicit = explicit_export_names(tree, map, &mut diagnostics);
  // (name, resolved target path, source as written) of the first star.
  let mut star_names: BTreeMap<String, (String, String)> = BTreeMap::new();
  for item in &tree.items {
    let item_map = map.item(item.id());
    let source_range = item_map.source.unwrap_or(item_map.range);
    match item {
      Item::Import(item) => {
        let Some(source) = &item.source else {
          continue;
        };
        match link_target(db, package, from_path, source) {
          LinkTarget::External => {},
          LinkTarget::Missing => diagnostics.push(unresolved_module(source, source_range)),
          LinkTarget::Found(exports) => {
            for (binding, range) in item.bindings.iter().zip(&item_map.imports) {
              if binding.imported == "*" {
                continue;
              }
              if !exports.exports(&binding.imported) {
                let message = if binding.imported == "default" {
                  format!("module `{source}` does not export a default value")
                } else {
                  missing_export(source, &binding.imported, &exports, *range)
                    .message()
                    .to_owned()
                };
                diagnostics.push(Diagnostic::new(MISSING_EXPORT_CODE, message, *range));
              }
            }
          },
        }
      },
      Item::ExportNamed(item) => {
        let Some(source) = &item.source else {
          continue;
        };
        match link_target(db, package, from_path, source) {
          LinkTarget::External => {},
          LinkTarget::Missing => diagnostics.push(unresolved_module(source, source_range)),
          LinkTarget::Found(exports) => {
            for (specifier, range) in item.specifiers.iter().zip(&item_map.specifiers) {
              if !exports.exports(&specifier.name) {
                diagnostics.push(missing_export(source, &specifier.name, &exports, *range));
              }
            }
          },
        }
      },
      Item::ExportAll(item) => {
        if item.name.is_some() {
          continue;
        }
        let Some(source) = &item.source else {
          continue;
        };
        match link_target(db, package, from_path, source) {
          LinkTarget::External => {},
          LinkTarget::Missing => diagnostics.push(unresolved_module(source, source_range)),
          LinkTarget::Found(exports) => {
            let target_path = crate::resolve_togi_specifier(from_path, source).unwrap_or_default();
            for name in &exports.names {
              if name == "default" || explicit.contains(name) {
                continue;
              }
              match star_names.get(name) {
                Some((first_path, first_source)) if *first_path != target_path => {
                  diagnostics.push(Diagnostic::new(
                    EXPORT_STAR_CLASH_CODE,
                    format!(
                      "`{name}` is brought in by both `export *` from `{first_source}` and `{source}`; export it explicitly to resolve the clash"
                    ),
                    source_range,
                  ));
                },
                Some(_) => {},
                None => {
                  star_names.insert(name.clone(), (target_path.clone(), source.clone()));
                },
              }
            }
          },
        }
      },
      _ => {},
    }
  }
  if let Some(diagnostic) = cycle_diagnostic(db, package, file, map) {
    diagnostics.push(diagnostic);
  }
  diagnostics
}

/// The `togi/import-cycle` diagnostic for `file`, pointing at this
/// module's own link into the cycle.
fn cycle_diagnostic(
  db: &dyn Db,
  package: Package,
  file: SourceFile,
  map: &crate::ModuleItemTreeSourceMap,
) -> Option<Diagnostic> {
  let cycle = import_cycle(db, package, file)?;
  let next = cycle.get(1).cloned().unwrap_or_default();
  let range = crate::lowering::module_links(db, package, file)
    .iter()
    .find(|(path, _, _)| path == &next)
    .map_or_else(
      || TextRange::empty(TextSize::from(0)),
      |(_, _, id)| map.item(*id).source.unwrap_or_else(|| map.item(*id).range),
    );
  Some(Diagnostic::new(
    IMPORT_CYCLE_CODE,
    format!("import cycle among togi modules: {}", cycle.join(" -> ")),
    range,
  ))
}

/// The first import cycle that passes through `file`, as package-relative
/// paths (`a.tg -> b.tg -> a.tg`), found by depth-first search over the
/// module links in source order. A cycle not passing through `file` is
/// reported when that module itself is resolved.
fn import_cycle(db: &dyn Db, package: Package, file: SourceFile) -> Option<Vec<String>> {
  fn visit(
    db: &dyn Db,
    package: Package,
    current: SourceFile,
    stack: &mut Vec<String>,
    done: &mut BTreeSet<String>,
  ) -> Option<Vec<String>> {
    for (path, target, _) in crate::lowering::module_links(db, package, current) {
      if let Some(position) = stack.iter().position(|seen| seen == &path) {
        if position == 0 {
          let mut cycle = stack.clone();
          cycle.push(path);
          return Some(cycle);
        }
        continue;
      }
      if done.contains(&path) {
        continue;
      }
      stack.push(path);
      let found = visit(db, package, target, stack, done);
      stack.pop();
      if found.is_some() {
        return found;
      }
    }
    done.insert(current.path(db).to_owned());
    None
  }
  let start = file.path(db).to_owned();
  visit(db, package, file, &mut vec![start], &mut BTreeSet::new())
}

/// `togi/tag-field-clash` diagnostics for one enum (ADR-0020): a
/// variant field named like the discriminant collides with it in the
/// runtime object; the fix picks a different discriminant with
/// `#[tag('…')]` (inserted, or replacing an existing tag's value).
fn tag_clash_diagnostics(
  item: &crate::EnumItem,
  item_map: &crate::ItemSourceMap,
) -> Vec<Diagnostic> {
  let mut out = Vec::new();
  // A variant field named like the discriminant would collide
  // with it in the runtime object (ADR-0020); the fix picks a
  // different discriminant with `#[tag('…')]`.
  let field_names: Vec<&str> = item
    .variants
    .iter()
    .flat_map(|variant| variant.fields.iter())
    .filter_map(|field| field.name.as_deref())
    .collect();
  let new_tag = ["kind", "tag", "discriminant"]
    .iter()
    .find(|candidate| !field_names.contains(candidate) && **candidate != item.tag)
    .copied()
    .unwrap_or("kind");
  for (variant_index, variant) in item.variants.iter().enumerate() {
    for (field_index, field) in variant.fields.iter().enumerate() {
      if field.name.as_deref() == Some(item.tag.as_str()) {
        let range = item_map
          .field_ranges
          .get(variant_index)
          .and_then(|ranges| ranges.get(field_index))
          .copied()
          .unwrap_or(item_map.range);
        let edit = item_map.tag.map_or_else(
          || TextEdit {
            range: TextRange::empty(item_map.range.start()),
            replacement: format!("#[tag('{new_tag}')]\n"),
          },
          |tag_range| TextEdit {
            range: tag_range,
            replacement: format!("'{new_tag}'"),
          },
        );
        out.push(
          Diagnostic::new(
            TAG_FIELD_CLASH_CODE,
            format!(
              "variant field `{}` clashes with the discriminant tag `{}`",
              field.name.as_deref().unwrap_or_default(),
              item.tag
            ),
            range,
          )
          .with_fix(Fix {
            message: format!("use #[tag('{new_tag}')] as the discriminant"),
            edits: vec![edit],
          }),
        );
      }
    }
  }
  out
}

/// The type names a module declares itself: `struct`/`enum`/alias names
/// and import locals (imports bind both namespaces, ADR-0023).
fn declared_type_names(tree: &ModuleItemTree) -> BTreeSet<String> {
  let mut names = BTreeSet::new();
  for item in &tree.items {
    match item {
      Item::Struct(item) => {
        names.insert(item.name.clone());
      },
      Item::Enum(item) => {
        names.insert(item.name.clone());
      },
      Item::TypeAlias(item) => {
        names.insert(item.name.clone());
      },
      Item::Import(item) =>
        for binding in &item.bindings {
          names.insert(binding.local.clone());
        },
      Item::Function(_)
      | Item::TopLevel(_)
      | Item::ExportNamed(_)
      | Item::ExportAll(_)
      | Item::ExportDefault(_)
      | Item::Unsupported(_) => {},
    }
  }
  names
}

/// Duplicate item names within each namespace. A name defined once as a
/// type and once as a value (`struct Number` next to a JS-global `Number`
/// use, or a `fn` sharing a struct's name) is not a duplicate; an import
/// binding duplicates in both namespaces but is reported only once.
fn duplicate_diagnostics(
  tree: &ModuleItemTree,
  map: &crate::ModuleItemTreeSourceMap,
) -> Vec<Diagnostic> {
  let mut diagnostics = Vec::new();
  let mut value_first: BTreeMap<String, TextRange> = BTreeMap::new();
  let mut type_first: BTreeMap<String, TextRange> = BTreeMap::new();
  let mut reported: BTreeSet<(String, u32)> = BTreeSet::new();
  let mut check = |firsts: &mut BTreeMap<String, TextRange>,
                   name: &str,
                   range: TextRange,
                   diagnostics: &mut Vec<Diagnostic>| {
    if name.is_empty() {
      return;
    }
    match firsts.get(name) {
      Some(first) =>
        if reported.insert((name.to_owned(), u32::from(range.start()))) {
          diagnostics.push(
            Diagnostic::new(
              DUPLICATE_ITEM_CODE,
              format!("duplicate item name `{name}`"),
              range,
            )
            .with_related("first defined here", *first),
          );
        },
      None => {
        firsts.insert(name.to_owned(), range);
      },
    }
  };
  for item in &tree.items {
    let item_map = map.item(item.id());
    let fallback = item_map.range;
    match item {
      Item::Function(item) => {
        check(
          &mut value_first,
          &item.name,
          item_map.name.unwrap_or(fallback),
          &mut diagnostics,
        );
      },
      Item::Import(item) =>
        for (binding, range) in item.bindings.iter().zip(&item_map.imports) {
          check(&mut value_first, &binding.local, *range, &mut diagnostics);
          check(&mut type_first, &binding.local, *range, &mut diagnostics);
        },
      Item::Struct(item) => {
        check(
          &mut type_first,
          &item.name,
          item_map.name.unwrap_or(fallback),
          &mut diagnostics,
        );
      },
      Item::Enum(item) => {
        check(
          &mut type_first,
          &item.name,
          item_map.name.unwrap_or(fallback),
          &mut diagnostics,
        );
      },
      Item::TypeAlias(item) => {
        check(
          &mut type_first,
          &item.name,
          item_map.name.unwrap_or(fallback),
          &mut diagnostics,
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
fn walk_type(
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
    Type::Function { params, ret } => {
      for param in params {
        walk_type(types, ranges, *param, scope, diagnostics, depth + 1);
      }
      if let Some(ret) = ret {
        walk_type(types, ranges, *ret, scope, diagnostics, depth + 1);
      }
    },
    Type::Refined(inner) => {
      walk_type(types, ranges, *inner, scope, diagnostics, depth + 1);
    },
    Type::Literal(_) | Type::Unsupported { .. } => {},
  }
}

fn unknown_message(kind: &str, name: &str, suggestion: Option<String>) -> String {
  suggestion.map_or_else(
    || format!("unknown {kind} `{name}`"),
    |suggestion| format!("unknown {kind} `{name}`; did you mean `{suggestion}`?"),
  )
}

/// The closest candidate to `name` by edit distance, if close enough for a
/// shorter typo to be plausible. Ties break towards the lexicographically
/// smallest candidate, so suggestions are deterministic.
fn did_you_mean(name: &str, candidates: &BTreeSet<String>) -> Option<String> {
  if name.is_empty() {
    return None;
  }
  let length = name.chars().count();
  let threshold = if length < 3 { 1 } else { (length / 3).max(2) };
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

fn edit_distance(left: &str, right: &str) -> usize {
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

/// One visible binding. Only mutability matters to resolution for now.
#[derive(Debug, Clone, Copy)]
struct Binding {
  mutable: bool,
}

/// Resolves one body: its parameters, statements and tail expression.
#[salsa::tracked(returns(clone))]
pub fn resolve_body(db: &dyn Db, file: SourceFile, item: ItemId) -> ResolvedBody {
  let with = function_body_with_source_map(db, file, item);
  let body = &with.body;
  let map = &with.source_map;
  let tree_with = module_item_tree_with_source_map(db, file);
  let tree = &tree_with.tree;

  // Module-level value bindings are visible in every body regardless of
  // order: `fn` names and import locals.
  let mut module_scope: BTreeMap<String, Binding> = BTreeMap::new();
  for module_item in &tree.items {
    match module_item {
      Item::Function(module_item) => {
        module_scope.insert(module_item.name.clone(), Binding { mutable: false });
      },
      Item::Import(module_item) =>
        for binding in &module_item.bindings {
          module_scope.insert(binding.local.clone(), Binding { mutable: false });
        },
      Item::Struct(_)
      | Item::Enum(_)
      | Item::TypeAlias(_)
      | Item::TopLevel(_)
      | Item::ExportNamed(_)
      | Item::ExportAll(_)
      | Item::ExportDefault(_)
      | Item::Unsupported(_) => {},
    }
  }
  // Top-level `let`s execute in order: a top-level statement body sees the
  // ones before it; a `fn` body (called later, if at all) sees them all.
  let visible_before = match item.get(tree) {
    Some(Item::TopLevel(_)) => Some(item),
    _ => None,
  };
  for (name, mutable) in top_level_lets(db, file, tree, visible_before) {
    module_scope.insert(name, Binding { mutable });
  }

  let mut type_scope = declared_type_names(tree);
  type_scope.extend(BUILTIN_TYPES.iter().map(|name| (*name).to_owned()));
  type_scope.extend(body.generic_params.iter().cloned());

  let mut resolver = Resolver {
    body,
    map,
    scopes: vec![module_scope],
    type_scope,
    diagnostics: Vec::new(),
    depth: 0,
  };
  resolver.push_scope();
  for param in &body.params {
    resolver.bind(&param.name, param.mutable);
  }
  for statement in &body.statements {
    resolver.statement(statement);
  }
  if let Some(tail) = body.tail {
    resolver.expr(tail);
  }
  ResolvedBody {
    diagnostics: resolver.diagnostics,
  }
}

/// The bindings top-level `let` statements introduce, in execution order
/// (later bindings shadow earlier ones). With `before`, only items ahead
/// of that top-level item count.
fn top_level_lets(
  db: &dyn Db,
  file: SourceFile,
  tree: &ModuleItemTree,
  before: Option<ItemId>,
) -> Vec<(String, bool)> {
  let mut lets: Vec<(String, bool)> = Vec::new();
  for item in &tree.items {
    if let Some(before) = before
      && item.id().index() >= before.index()
    {
      break;
    }
    if !matches!(item, Item::TopLevel(_)) {
      continue;
    }
    let body = function_body(db, file, item.id());
    for statement in &body.statements {
      if let Statement::Let { pattern, .. } = statement {
        lets.extend(pattern_binds(&body, *pattern));
      }
    }
  }
  lets
}

struct Resolver<'a> {
  body: &'a Body,
  map: &'a BodySourceMap,
  scopes: Vec<BTreeMap<String, Binding>>,
  type_scope: BTreeSet<String>,
  diagnostics: Vec<Diagnostic>,
  depth: usize,
}

impl Resolver<'_> {
  fn push_scope(&mut self) {
    self.scopes.push(BTreeMap::new());
  }

  fn pop_scope(&mut self) {
    self.scopes.pop();
  }

  fn bind(&mut self, name: &str, mutable: bool) {
    if name.is_empty() || name == "_" {
      return;
    }
    if let Some(scope) = self.scopes.last_mut() {
      scope.insert(name.to_owned(), Binding { mutable });
    }
  }

  fn bind_pattern(&mut self, pattern: PatternId) {
    for (name, mutable) in pattern_binds(self.body, pattern) {
      self.bind(&name, mutable);
    }
  }

  fn lookup(&self, name: &str) -> Option<Binding> {
    self
      .scopes
      .iter()
      .rev()
      .find_map(|scope| scope.get(name).copied())
  }

  fn value_candidates(&self) -> BTreeSet<String> {
    let mut candidates: BTreeSet<String> =
      JS_GLOBALS.iter().map(|name| (*name).to_owned()).collect();
    for scope in &self.scopes {
      candidates.extend(scope.keys().cloned());
    }
    candidates
  }

  fn expr_range(&self, id: ExprId) -> TextRange {
    let index = usize::try_from(id.0).unwrap_or(usize::MAX);
    self
      .map
      .expr_ranges
      .get(index)
      .copied()
      .unwrap_or_else(|| TextRange::empty(TextSize::from(0)))
  }

  fn unresolved_name(&mut self, name: &str, range: TextRange) {
    if name.is_empty() {
      return;
    }
    let suggestion = did_you_mean(name, &self.value_candidates());
    self.diagnostics.push(Diagnostic::new(
      UNRESOLVED_NAME_CODE,
      unknown_message("name", name, suggestion),
      range,
    ));
  }

  fn resolve_type(&mut self, ty: TypeId) {
    walk_type(
      &self.body.types,
      &self.map.type_ranges,
      ty,
      &self.type_scope,
      &mut self.diagnostics,
      0,
    );
  }

  fn statement(&mut self, statement: &Statement) {
    match statement {
      Statement::Let {
        pattern,
        init,
        ty,
        else_block,
      } => {
        if let Some(ty) = ty {
          self.resolve_type(*ty);
        }
        let pattern = *pattern;
        let init = *init;
        let else_block = *else_block;
        self.expr(init);
        // The `else` block runs when the pattern does not match, so it
        // cannot see the pattern's bindings.
        if let Some(else_block) = else_block {
          self.expr(else_block);
        }
        // `let` binds only after its initializer: `let x = parse(x)`
        // refers to an outer `x`.
        self.bind_pattern(pattern);
      },
      Statement::Return(value) =>
        if let Some(value) = value {
          let value = *value;
          self.expr(value);
        },
      Statement::For {
        pattern,
        iterable,
        body,
      } => {
        let pattern = *pattern;
        let body = *body;
        match iterable {
          ForIterable::Expr(iterable) => {
            let iterable = *iterable;
            self.expr(iterable);
          },
          ForIterable::Range { start, end } => {
            let start = *start;
            let end = *end;
            self.expr(start);
            self.expr(end);
          },
        }
        self.push_scope();
        self.bind_pattern(pattern);
        self.expr(body);
        self.pop_scope();
      },
      Statement::While { condition, body } => {
        let condition = *condition;
        let body = *body;
        match condition {
          IfCondition::Expr(condition) => {
            self.expr(condition);
            self.expr(body);
          },
          IfCondition::Let { pattern, value } => {
            self.expr(value);
            self.push_scope();
            self.bind_pattern(pattern);
            self.expr(body);
            self.pop_scope();
          },
        }
      },
      Statement::Assign { target, value, .. } => {
        let target = *target;
        let value = *value;
        self.expr(value);
        self.assign_target(target);
      },
      Statement::Expr(expr) => {
        let expr = *expr;
        self.expr(expr);
      },
      Statement::Break | Statement::Continue | Statement::Unsupported { .. } => {},
    }
  }

  fn assign_target(&mut self, target: ExprId) {
    match self.body.exprs.get(index_of_expr(target)) {
      Some(Expr::Name(name)) => {
        let name = name.clone();
        let range = self.expr_range(target);
        match self.lookup(&name) {
          Some(binding) =>
            if !binding.mutable {
              self.diagnostics.push(Diagnostic::new(
                ASSIGN_TO_IMMUTABLE_CODE,
                format!("cannot assign to `{name}` because it is not declared `mut`"),
                range,
              ));
            },
          None if is_js_global(&name) => {
            self.diagnostics.push(Diagnostic::new(
              ASSIGN_TO_IMMUTABLE_CODE,
              format!("cannot assign to `{name}` because it is a JavaScript global"),
              range,
            ));
          },
          None => self.unresolved_name(&name, range),
        }
      },
      // Member/index targets assign through a value, not a binding: only
      // the sub-expressions resolve.
      Some(_) => self.expr(target),
      None => {},
    }
  }

  fn expr(&mut self, id: ExprId) {
    if self.depth > MAX_DEPTH {
      return;
    }
    let Some(expr) = self.body.exprs.get(index_of_expr(id)) else {
      return;
    };
    self.depth += 1;
    match expr {
      Expr::Name(name) => {
        let name = name.clone();
        if !name.is_empty() && self.lookup(&name).is_none() && !is_js_global(&name) {
          let range = self.expr_range(id);
          self.unresolved_name(&name, range);
        }
      },
      Expr::Member { object, .. } => {
        let object = *object;
        self.expr(object);
      },
      Expr::Call { callee, args } | Expr::New { callee, args } => {
        let args = args.clone();
        self.call_expr(*callee, &args);
      },
      Expr::Closure {
        params,
        return_type,
        body,
      } => {
        let params = params.clone();
        let return_type = *return_type;
        let body = *body;
        self.closure_expr(&params, return_type, body);
      },
      Expr::Block { statements, tail } => {
        let statements = statements.clone();
        let tail = *tail;
        self.block_expr(&statements, tail);
      },
      Expr::Binary { left, right, .. } | Expr::Pipe { left, right } => {
        self.pair_expr(*left, *right);
      },
      Expr::Unary { arg, .. } => {
        let arg = *arg;
        self.expr(arg);
      },
      Expr::Array(elements) | Expr::Tuple(elements) => {
        let elements = elements.clone();
        self.expr_each(&elements);
      },
      Expr::Record { fields } => {
        let values: Vec<ExprId> = fields.iter().map(|field| field.value).collect();
        self.expr_each(&values);
      },
      Expr::Template { exprs, .. } => {
        let exprs = exprs.clone();
        self.expr_each(&exprs);
      },
      Expr::Range { start, end } => {
        self.pair_expr(*start, *end);
      },
      Expr::Index { object, index } => {
        self.pair_expr(*object, *index);
      },
      Expr::Unsafe(body) => {
        let body = *body;
        self.expr(body);
      },
      Expr::Try(argument) | Expr::Propagate(argument) | Expr::Await(argument) => {
        let argument = *argument;
        self.expr(argument);
      },
      Expr::Match { subject, arms } => {
        let subject = *subject;
        let arms = arms.clone();
        self.match_expr(subject, &arms);
      },
      Expr::Construct { args, .. } => {
        let args = args.clone();
        self.construct_args(&args);
      },
      Expr::If {
        condition,
        then_branch,
        else_branch,
      } => {
        let condition = *condition;
        let then_branch = *then_branch;
        let else_branch = *else_branch;
        self.if_expr(condition, then_branch, else_branch);
      },
      Expr::ConstructorValue(_)
      | Expr::VariantValue(_)
      | Expr::BooleanLiteral(_)
      | Expr::StringLiteral(_)
      | Expr::NumberLiteral(_)
      | Expr::Unsupported { .. } => {},
    }
    self.depth -= 1;
  }

  fn pair_expr(&mut self, left: ExprId, right: ExprId) {
    self.expr(left);
    self.expr(right);
  }

  fn construct_args(&mut self, args: &[crate::ConstructorArg]) {
    for arg in args {
      match arg {
        crate::ConstructorArg::Positional(value) | crate::ConstructorArg::Named { value, .. } =>
          self.expr(*value),
      }
    }
  }

  fn match_expr(&mut self, subject: ExprId, arms: &[crate::MatchArm]) {
    self.expr(subject);
    for arm in arms {
      self.push_scope();
      self.bind_pattern(arm.pattern);
      if let Some(guard) = arm.guard {
        self.expr(guard);
      }
      self.expr(arm.body);
      self.pop_scope();
    }
  }

  fn call_expr(&mut self, callee: ExprId, args: &[ExprId]) {
    self.expr(callee);
    self.expr_each(args);
  }

  fn block_expr(&mut self, statements: &[Statement], tail: Option<ExprId>) {
    self.push_scope();
    for statement in statements {
      self.statement(statement);
    }
    if let Some(tail) = tail {
      self.expr(tail);
    }
    self.pop_scope();
  }

  fn closure_expr(&mut self, params: &[crate::Param], return_type: Option<TypeId>, body: ExprId) {
    for param in params {
      if let Some(ty) = param.ty {
        self.resolve_type(ty);
      }
    }
    if let Some(ty) = return_type {
      self.resolve_type(ty);
    }
    self.push_scope();
    for param in params {
      self.bind(&param.name, param.mutable);
    }
    self.expr(body);
    self.pop_scope();
  }

  fn expr_each(&mut self, exprs: &[ExprId]) {
    for expr in exprs {
      let expr = *expr;
      self.expr(expr);
    }
  }

  fn if_expr(&mut self, condition: IfCondition, then_branch: ExprId, else_branch: Option<ExprId>) {
    match condition {
      IfCondition::Expr(condition) => {
        self.expr(condition);
        self.expr(then_branch);
      },
      IfCondition::Let { pattern, value } => {
        self.expr(value);
        self.push_scope();
        self.bind_pattern(pattern);
        self.expr(then_branch);
        self.pop_scope();
      },
    }
    if let Some(else_branch) = else_branch {
      self.expr(else_branch);
    }
  }
}

/// Every binding a pattern introduces, in source order (later bindings
/// shadow earlier ones). Literals, wildcards and rests bind nothing.
fn pattern_binds(body: &Body, pattern: PatternId) -> Vec<(String, bool)> {
  fn go(body: &Body, pattern: PatternId, out: &mut Vec<(String, bool)>, depth: usize) {
    if depth > MAX_DEPTH {
      return;
    }
    match body.patterns.get(index_of_pattern(pattern)) {
      Some(Pattern::Bind { name, mutable }) =>
        if name != "_" && !name.is_empty() {
          out.push((name.clone(), *mutable));
        },
      Some(Pattern::Tuple(elements)) => {
        let elements = elements.clone();
        for element in elements {
          go(body, element, out, depth + 1);
        }
      },
      Some(Pattern::Record { fields, .. }) => {
        let fields = fields.clone();
        for field in fields {
          go(body, field.pattern, out, depth + 1);
        }
      },
      Some(Pattern::Variant(info)) => {
        let fields = info.fields.clone();
        for field in fields {
          go(body, field.pattern, out, depth + 1);
        }
      },
      Some(Pattern::TypeTest { pattern, .. }) => {
        go(body, *pattern, out, depth + 1);
      },
      Some(
        Pattern::Wildcard
        | Pattern::Rest
        | Pattern::Literal(_)
        | Pattern::NumberConstant(_)
        | Pattern::Unsupported { .. },
      )
      | None => {},
    }
  }
  let mut out = Vec::new();
  go(body, pattern, &mut out, 0);
  out
}

fn index_of_expr(id: ExprId) -> usize {
  usize::try_from(id.0).unwrap_or(usize::MAX)
}

fn index_of_pattern(id: crate::PatternId) -> usize {
  usize::try_from(id.0).unwrap_or(usize::MAX)
}

#[cfg(test)]
mod tests {
  use std::collections::BTreeSet;

  use super::{BUILTIN_TYPES, JS_GLOBALS, did_you_mean, edit_distance};

  #[test]
  fn global_and_builtin_lists_are_sorted_without_duplicates() {
    for list in [JS_GLOBALS, BUILTIN_TYPES] {
      assert!(list.windows(2).all(|pair| pair[0] < pair[1]), "{list:?}");
    }
    assert!(JS_GLOBALS.contains(&"console"));
    assert!(JS_GLOBALS.contains(&"Math"));
    assert!(BUILTIN_TYPES.contains(&"Number"));
    assert!(!JS_GLOBALS.contains(&"Int"));
    assert!(!JS_GLOBALS.contains(&"Bool"));
  }

  #[test]
  fn suggestions_find_close_names() {
    let candidates: BTreeSet<String> = ["message", "count", "Number"]
      .iter()
      .map(|name| (*name).to_owned())
      .collect();
    assert_eq!(
      did_you_mean("mesage", &candidates).as_deref(),
      Some("message")
    );
    assert_eq!(did_you_mean("zzzzzz", &candidates), None);
    assert_eq!(edit_distance("kitten", "sitting"), 3);
    assert_eq!(edit_distance("", "abc"), 3);
  }
}
