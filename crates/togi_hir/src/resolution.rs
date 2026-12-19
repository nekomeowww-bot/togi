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
  AMBIGUOUS_OPERATION_CODE,
  ASSIGN_TO_IMMUTABLE_CODE,
  CONSTRUCTOR_SPREAD_CODE,
  DUPLICATE_ITEM_CODE,
  Db,
  Diagnostic,
  EXPORT_STAR_CLASH_CODE,
  IMPORT_CYCLE_CODE,
  MISSING_EXPORT_CODE,
  MISSING_EXTENSION_CODE,
  MUTABLE_CAPTURE_CODE,
  NEVER_CALL_CODE,
  NEW_CONSTRUCTOR_CODE,
  OR_PATTERN_CODE,
  PATTERN_FIELD_CODE,
  POSITIONAL_AFTER_NAMED_CODE,
  Package,
  SourceFile,
  TAG_FIELD_CLASH_CODE,
  UNKNOWN_VARIANT_CODE,
  UNNAMED_CONSTRUCTION_CODE,
  UNNAMED_FIELD_CODE,
  UNRESOLVED_MODULE_CODE,
  UNRESOLVED_NAME_CODE,
  UNRESOLVED_TYPE_CODE,
};
use togi_syntax::{Fix, TextEdit, TextRange, TextSize};

use crate::{
  ArrayPatternElement,
  Body,
  BodySourceMap,
  CallArg,
  ConstructorKind,
  ConstructorTarget,
  EnumItem,
  Expr,
  ExprId,
  ForIterable,
  IfCondition,
  ImportBindingKind,
  Item,
  ItemId,
  ModuleItemTree,
  ModuleResolution,
  NeverKind,
  NumberConstant,
  PathVariantField,
  Pattern,
  PatternId,
  RecordField,
  ResolvedBody,
  ResolvedExpr,
  ResolvedPattern,
  Statement,
  StructItem,
  Type,
  TypeId,
  VariantPatternField,
  VariantPatternInfo,
  lowering::{
    function_body_with_source_map,
    module_exports,
    module_item_tree,
    module_item_tree_with_source_map,
  },
};

/// The brace/parenthesis habit code, shared with the parser's
/// declaration diagnostics (`togi_syntax::diagnostics`): named fields
/// use `{ … }`, a single unnamed field `( … )` (ADR-0021).
const BRACE_FIELDS_CODE: &str = "togi/habit-brace-fields";

/// The built-in type names (the spec's list), sorted. They live only in
/// the type namespace: `Number` the type does not clash with the `Number`
/// JavaScript global of the same name in the value namespace.
pub const BUILTIN_TYPES: &[&str] = &[
  "Array", "BigInt", "Bool", "Int", "JsArray", "JsMap", "Jsx", "Map", "Never", "Number", "Option",
  "Promise", "Result", "Set", "String", "Unknown",
];

/// The JavaScript globals a bare value name may fall back to (ADR-0019).
///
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
#[allow(
  clippy::too_many_lines,
  reason = "one arm per item kind, each checking its signature types against the module scope"
)]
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
    scope.insert("Async".to_owned());
    scope.insert("Js".to_owned());
    match item {
      Item::Function(item) => {
        scope.extend(item.generic_params.iter().cloned());
        if let Some(receiver) = &item.receiver {
          // A method's receiver type is checked like any signature
          // type, and the receiver type's own generic parameters are
          // in scope for the whole declaration (ADR-0021).
          scope.extend(local_type_generic_params(tree, receiver.base_name()));
          walk_type(
            &tree.types,
            &map.type_ranges,
            receiver.ty,
            &scope,
            &mut diagnostics,
            0,
          );
        }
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
        if let Some(effects) = &item.effects {
          let item_map = map.item(item.id);
          let row_range = item_map.effects.or(item_map.name).unwrap_or(item_map.range);
          walk_effect_terms(
            &tree.types,
            &map.type_ranges,
            effects,
            &scope,
            &mut diagnostics,
            0,
            row_range,
          );
        }
      },
      Item::Effect(item) => {
        scope.extend(item.generic_params.iter().cloned());
        for operation in &item.operations {
          for param in &operation.params {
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
          if let Some(ty) = operation.return_type {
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
      },
      Item::EffectAlias(item) => {
        scope.extend(item.generic_params.iter().cloned());
        let item_map = map.item(item.id);
        let row_range = item_map.name.unwrap_or(item_map.range);
        walk_effect_terms(
          &tree.types,
          &map.type_ranges,
          &item.effects,
          &scope,
          &mut diagnostics,
          0,
          row_range,
        );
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
        diagnostics.extend(unnamed_field_diagnostics(
          &item.name,
          &item.fields,
          map.item(item.id).field_ranges.first(),
        ));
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
        for (index, variant) in item.variants.iter().enumerate() {
          let display = format!("{}::{}", item.name, variant.name);
          diagnostics.extend(unnamed_field_diagnostics(
            &display,
            &variant.fields,
            map.item(item.id).field_ranges.get(index),
          ));
        }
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

/// `togi/unnamed-field` diagnostics for one struct or variant declaration
/// (ADR-0021): a declaration with more than one field must name every
/// field, because construction and matching then name fields too. One
/// diagnostic per unnamed field, pointing at that field.
fn unnamed_field_diagnostics(
  display: &str,
  fields: &[crate::TypeField],
  field_ranges: Option<&Vec<TextRange>>,
) -> Vec<Diagnostic> {
  if fields.len() < 2 {
    return Vec::new();
  }
  fields
    .iter()
    .enumerate()
    .filter(|(_, field)| field.name.is_none())
    .map(|(index, _)| {
      let range = field_ranges
        .and_then(|ranges| ranges.get(index))
        .copied()
        .unwrap_or_else(|| TextRange::empty(TextSize::from(0)));
      Diagnostic::new(
        UNNAMED_FIELD_CODE,
        format!("`{display}` has more than one field, so every field must have a name"),
        range,
      )
    })
    .collect()
}

/// The package-relative path a relative `specifier` written in the module
/// at `from_path` names, folding `.`/`..` lexically (`.` past the package
/// root is kept, so the result simply matches no file).
fn relative_package_path(from_path: &str, specifier: &str) -> String {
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
  segments.join("/")
}

/// The `togi/missing-extension` diagnostic for a relative specifier with
/// no extension (ADR-0031 requires one): `None` when `source` is not
/// relative or already carries an extension (a `.css` side-effect import
/// passes through unchecked). The fix appends the extension of the file
/// that exists in the package (`.tg` first, then `.tgx`), when one does.
fn missing_extension_diagnostic(
  db: &dyn Db,
  package: Package,
  from_path: &str,
  source: &str,
  range: TextRange,
) -> Option<Diagnostic> {
  if !(source.starts_with("./") || source.starts_with("../")) {
    return None;
  }
  if std::path::Path::new(source).extension().is_some() {
    return None;
  }
  let resolved = relative_package_path(from_path, source);
  let existing = ["tg", "tgx"]
    .iter()
    .find(|ext| togi_db::package_file(db, package, format!("{resolved}.{ext}")).is_some())
    .map(|ext| (*ext).to_owned());
  let message = existing.as_ref().map_or_else(
    || format!("module `{source}` needs an extension (`.tg`, `.tgx` or `.js`)"),
    |ext| format!("module `{source}` needs an extension; write `{source}.{ext}`"),
  );
  let mut diagnostic = Diagnostic::new(MISSING_EXTENSION_CODE, message, range);
  if let Some(ext) = existing {
    let at = TextSize::from(u32::from(range.end()).saturating_sub(1));
    diagnostic = diagnostic.with_fix(Fix {
      message: format!("add the `.{ext}` extension"),
      edits: vec![TextEdit {
        range: TextRange::empty(at),
        replacement: format!(".{ext}"),
      }],
    });
  }
  Some(diagnostic)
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
      Item::Function(item) if item.is_exported_value(tree) =>
        export_name(&item.js_name(), name_range),
      Item::Struct(item) if item.exported => export_name(&item.name, name_range),
      Item::Enum(item) if item.exported => export_name(&item.name, name_range),
      Item::TypeAlias(item) if item.exported => export_name(&item.name, name_range),
      Item::Effect(item) if item.exported => {
        export_name(&item.name, name_range);
        for operation in &item.operations {
          export_name(&operation.name, name_range);
        }
      },
      Item::EffectAlias(item) if item.exported => export_name(&item.name, name_range),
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

/// The link checks of one `export *` item: its target must be in the
/// package, and a name it brings in that an earlier star brought in from
/// a different origin declaration clashes (`togi/export-star-clash`).
/// `star_names` maps each name already seen to its origin key and the
/// source that brought it in, in source order across items.
fn export_all_diagnostics(
  db: &dyn Db,
  package: Package,
  from_path: &str,
  item: &crate::ExportAllItem,
  source_range: TextRange,
  explicit: &BTreeSet<String>,
  star_names: &mut BTreeMap<String, (String, String)>,
) -> Vec<Diagnostic> {
  let mut diagnostics = Vec::new();
  let Some(source) = item.source.as_deref() else {
    return diagnostics;
  };
  if item.name.is_some() {
    return diagnostics;
  }
  match link_target(db, package, from_path, source) {
    LinkTarget::External => {},
    LinkTarget::Missing => diagnostics.push(unresolved_module(source, source_range)),
    LinkTarget::Found(exports) => {
      let target_path = crate::resolve_togi_specifier(from_path, source).unwrap_or_default();
      let target_file = togi_db::package_file(db, package, target_path.clone());
      for name in &exports.names {
        if name == "default" || explicit.contains(name) {
          continue;
        }
        let origin = target_file
          .and_then(|target| export_origin(db, package, target, name, &mut BTreeSet::new()));
        let origin_key = origin.map_or_else(
          || format!("{target_path}#{name}"),
          |(origin_file, origin_name)| format!("{}#{origin_name}", origin_file.path(db)),
        );
        match star_names.get(name) {
          Some((first_origin, first_source)) if *first_origin != origin_key => {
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
            star_names.insert(name.clone(), (origin_key, source.to_owned()));
          },
        }
      }
    },
  }
  diagnostics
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
  // (name, origin declaration key, source as written) of the first star.
  // Two stars clash only when the same name comes from different origin
  // declarations (ADR-0018): two barrels re-exporting one origin do not
  // clash merely because their target files differ.
  let mut star_names: BTreeMap<String, (String, String)> = BTreeMap::new();
  for item in &tree.items {
    let item_map = map.item(item.id());
    let source_range = item_map.source.unwrap_or(item_map.range);
    // An extensionless relative specifier errors before any link check
    // (and instead of them): there is no module to link against yet.
    let item_source = match item {
      Item::Import(item) => item.source.as_deref(),
      Item::ExportNamed(item) => item.source.as_deref(),
      Item::ExportAll(item) => item.source.as_deref(),
      _ => None,
    };
    if let Some(source) = item_source
      && let Some(diagnostic) =
        missing_extension_diagnostic(db, package, from_path, source, source_range)
    {
      diagnostics.push(diagnostic);
      continue;
    }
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
        diagnostics.extend(export_all_diagnostics(
          db,
          package,
          from_path,
          item,
          source_range,
          &explicit,
          &mut star_names,
        ));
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

/// The generic parameter names of the local `struct`/`enum` named
/// `base` in `tree` (empty when there is none): a method on that type
/// sees them in scope.
fn local_type_generic_params(tree: &ModuleItemTree, base: &str) -> Vec<String> {
  for item in &tree.items {
    match item {
      Item::Struct(item) if item.name == base => return item.generic_params.clone(),
      Item::Enum(item) if item.name == base => return item.generic_params.clone(),
      _ => {},
    }
  }
  Vec::new()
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
      Item::Effect(item) => {
        names.insert(item.name.clone());
      },
      Item::EffectAlias(item) => {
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

/// One duplicate check under an explicit key (methods key by their
/// JavaScript name, so same-named methods on different types coexist).
#[allow(
  clippy::too_many_arguments,
  reason = "a diagnostic sink with its bookkeeping maps"
)]
fn check_keyed(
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
fn duplicate_diagnostics(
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
      walk_effect_terms(types, ranges, effects, scope, diagnostics, depth + 1, range);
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
#[allow(
  clippy::too_many_arguments,
  reason = "mirrors walk_type's diagnostic sink"
)]
fn walk_effect_terms(
  types: &[Type],
  ranges: &[TextRange],
  terms: &[crate::EffectTermHir],
  scope: &BTreeSet<String>,
  diagnostics: &mut Vec<Diagnostic>,
  depth: usize,
  range: TextRange,
) {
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

fn unknown_message(kind: &str, name: &str, suggestion: Option<String>) -> String {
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
fn did_you_mean(name: &str, candidates: &BTreeSet<String>) -> Option<String> {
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
fn matched_field(name: &str, declared: &[String]) -> Option<String> {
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

/// Whether `name` starts with an uppercase letter (`PascalCase`, ADR-0022):
/// in a pattern such a name always denotes a variant or constant.
fn is_pascal_case(name: &str) -> bool {
  name.chars().next().is_some_and(char::is_uppercase)
}

/// Whether a constructor's declared fields all have names (the
/// brace-delimited form, ADR-0021). The built-in `Some`/`Ok`/`Err`
/// targets carry their runtime key (`value`/`error`) as a field name
/// but are single unnamed fields, written with parentheses.
fn target_is_named(target: &ConstructorTarget) -> bool {
  matches!(
    target.kind,
    ConstructorKind::Struct | ConstructorKind::Variant
  ) && !target.fields.is_empty()
    && target.fields.iter().all(Option::is_some)
}

/// How a constructor is named in diagnostics (`Shape::Rect`, `Item`).
fn ctor_display(target: &ConstructorTarget) -> String {
  if target.enum_name.is_empty() {
    target.name.clone()
  } else {
    format!("{}::{}", target.enum_name, target.name)
  }
}

/// The name a bare-identifier pattern binds, when it binds one (`_` and
/// wildcards bind nothing).
fn pattern_bind_name(body: &Body, pattern: PatternId) -> Option<String> {
  match body.patterns.get(index_of_pattern(pattern)) {
    Some(Pattern::Bind { name, .. } | Pattern::Identifier { name, .. }) if name != "_" =>
      Some(name.clone()),
    _ => None,
  }
}

/// The module in `package` a relative togi `source` written in the
/// module at `from_path` names, if any file has that path.
fn target_module(
  db: &dyn Db,
  package: Package,
  from_path: &str,
  source: &str,
) -> Option<SourceFile> {
  let target_path = crate::resolve_togi_specifier(from_path, source)?;
  togi_db::package_file(db, package, target_path)
}

/// The import binding introducing `local` in `tree`, if any.
fn import_binding<'a>(
  tree: &'a ModuleItemTree,
  local: &str,
) -> Option<(&'a crate::ImportItem, &'a crate::ImportBinding)> {
  for item in &tree.items {
    if let Item::Import(item) = item
      && let Some(binding) = item.bindings.iter().find(|binding| binding.local == local)
    {
      return Some((item, binding));
    }
  }
  None
}

/// The origin declaration of a name `module` exports as `exported`:
/// the (file, local name) where the declaration actually lives, traced
/// through local exports, re-exports (`export { … } from`, named or
/// aliased) and `export *` chains. Reads only position-free item trees
/// and `module_exports`, so a body edit in any exporter backdates it.
/// `None` when the name is not exported (or only reachable through an
/// external/unknown star).
fn export_origin(
  db: &dyn Db,
  package: Package,
  module: SourceFile,
  exported: &str,
  visited: &mut BTreeSet<(String, String)>,
) -> Option<(SourceFile, String)> {
  let path = module.path(db).to_owned();
  if !visited.insert((path.clone(), exported.to_owned())) {
    return Some((module, exported.to_owned()));
  }
  let tree = module_item_tree(db, module);
  // Direct declarations and explicit exports win over stars (ADR-0018).
  for item in &tree.items {
    match item {
      Item::Function(item) if item.exported && !item.is_method() && item.name == exported => {
        return Some((module, exported.to_owned()));
      },
      Item::Struct(item) if item.exported && item.name == exported => {
        return Some((module, exported.to_owned()));
      },
      Item::Enum(item) if item.exported && item.name == exported => {
        return Some((module, exported.to_owned()));
      },
      Item::TypeAlias(item) if item.exported && item.name == exported => {
        return Some((module, exported.to_owned()));
      },
      Item::Effect(item)
        if item.exported
          && (item.name == exported || item.operations.iter().any(|op| op.name == exported)) =>
      {
        return Some((module, exported.to_owned()));
      },
      Item::EffectAlias(item) if item.exported && item.name == exported => {
        return Some((module, exported.to_owned()));
      },
      Item::ExportDefault(_) if exported == "default" => {
        return Some((module, exported.to_owned()));
      },
      Item::ExportAll(item) if item.name.as_deref() == Some(exported) => {
        return Some((module, exported.to_owned()));
      },
      Item::ExportNamed(item) =>
        for specifier in &item.specifiers {
          if specifier.exported() != exported {
            continue;
          }
          return match &item.source {
            None =>
              if let Some((import_item, binding)) = import_binding(&tree, &specifier.name) {
                if binding.kind == ImportBindingKind::Namespace {
                  Some((module, specifier.name.clone()))
                } else {
                  target_module(db, package, &path, import_item.source.as_deref()?)
                    .and_then(|target| {
                      export_origin(db, package, target, &binding.imported, visited)
                    })
                    .or_else(|| Some((module, specifier.name.clone())))
                }
              } else {
                Some((module, specifier.name.clone()))
              },
            Some(source) => target_module(db, package, &path, source)
              .and_then(|target| export_origin(db, package, target, &specifier.name, visited))
              .or_else(|| Some((module, exported.to_owned()))),
          };
        },
      _ => {},
    }
  }
  // Stars: follow the first target that exports the name.
  for item in &tree.items {
    if let Item::ExportAll(item) = item
      && item.name.is_none()
      && let Some(source) = &item.source
      && let Some(target) = target_module(db, package, &path, source)
      && module_exports(db, package, target).exports(exported)
      && let Some(origin) = export_origin(db, package, target, exported, visited)
    {
      return Some(origin);
    }
  }
  None
}

/// The module a namespace export `exported` of `module` stands for
/// (`export * as ns from '…'`, or a re-export of such a namespace), so
/// `ns::Enum::Variant` through a re-exported namespace still resolves.
fn namespace_export_target(
  db: &dyn Db,
  package: Package,
  module: SourceFile,
  exported: &str,
  visited: &mut BTreeSet<(String, String)>,
) -> Option<SourceFile> {
  let path = module.path(db).to_owned();
  if !visited.insert((path.clone(), exported.to_owned())) {
    return None;
  }
  let tree = module_item_tree(db, module);
  for item in &tree.items {
    match item {
      Item::ExportAll(item) if item.name.as_deref() == Some(exported) => {
        return item
          .source
          .as_deref()
          .and_then(|source| target_module(db, package, &path, source));
      },
      Item::ExportNamed(item) =>
        for specifier in &item.specifiers {
          if specifier.exported() != exported {
            continue;
          }
          return match &item.source {
            None => {
              let (import_item, binding) = import_binding(&tree, &specifier.name)?;
              let source = import_item.source.as_deref()?;
              let target = target_module(db, package, &path, source)?;
              if binding.kind == ImportBindingKind::Namespace {
                Some(target)
              } else {
                namespace_export_target(db, package, target, &binding.imported, visited)
              }
            },
            Some(source) => {
              let target = target_module(db, package, &path, source)?;
              namespace_export_target(db, package, target, &specifier.name, visited)
            },
          };
        },
      _ => {},
    }
  }
  for item in &tree.items {
    if let Item::ExportAll(item) = item
      && item.name.is_none()
      && let Some(source) = &item.source
      && let Some(target) = target_module(db, package, &path, source)
      && module_exports(db, package, target).exports(exported)
      && let Some(found) = namespace_export_target(db, package, target, exported, visited)
    {
      return Some(found);
    }
  }
  None
}

/// What an exported name turned out to be, for constructor resolution.
enum ExportedDecl {
  /// A struct constructor target (from its declaration).
  Struct(ConstructorTarget),
  /// An enum declaration, usable under the importing module's local name.
  Enum(EnumDecl),
  /// A module namespace: further member/variant lookups go there.
  Namespace(SourceFile),
}

/// Resolves what `module` exports as `exported` to a declaration:
/// traced through re-exports and stars to the origin item tree.
fn exported_decl(
  db: &dyn Db,
  package: Package,
  module: SourceFile,
  exported: &str,
  local_name: &str,
) -> Option<ExportedDecl> {
  if let Some((origin_file, origin_name)) =
    export_origin(db, package, module, exported, &mut BTreeSet::new())
  {
    let tree = module_item_tree(db, origin_file);
    for item in &tree.items {
      match item {
        Item::Struct(item) if item.name == origin_name => {
          return Some(ExportedDecl::Struct(struct_target(item)));
        },
        Item::Enum(item) if item.name == origin_name => {
          let mut decl = EnumDecl::from_item(item, local_name);
          decl.origin = (origin_file.path(db).to_owned(), origin_name);
          return Some(ExportedDecl::Enum(decl));
        },
        _ => {},
      }
    }
  }
  namespace_export_target(db, package, module, exported, &mut BTreeSet::new())
    .map(ExportedDecl::Namespace)
}

/// The method `method` declared on the type `declared` in
/// `origin_file`, if any: a `fn` item whose receiver names that type
/// in its declaring module.
fn find_method_target(
  db: &dyn Db,
  origin_file: SourceFile,
  declared: &str,
  method: &str,
) -> Option<crate::MethodTarget> {
  let tree = module_item_tree(db, origin_file);
  let type_exported = tree.items.iter().any(|item| match item {
    Item::Struct(item) => item.name == declared && item.exported,
    Item::Enum(item) => item.name == declared && item.exported,
    _ => false,
  });
  for item in &tree.items {
    if let Item::Function(item) = item
      && let Some(receiver) = &item.receiver
      && receiver.base_name() == declared
      && item.name == method
    {
      return Some(crate::MethodTarget {
        js_name: format!("{declared}${method}"),
        type_name: declared.to_owned(),
        method: method.to_owned(),
        module: origin_file.path(db).to_owned(),
        item: u32::try_from(item.id.index()).unwrap_or(u32::MAX),
        exported: item.exported || type_exported,
        has_self: item.has_self(),
      });
    }
  }
  None
}

/// The derived associated function `method` on the type `declared` in
/// `origin_file`, if the type's `#[derive(...)]` requests it
/// (ADR-0009): no `fn` item declares it.
fn find_derived_target(
  db: &dyn Db,
  origin_file: SourceFile,
  declared: &str,
  method: &str,
) -> Option<crate::DerivedTarget> {
  let kind = match method {
    "encode" => crate::DerivedKind::Encode,
    "decode" => crate::DerivedKind::Decode,
    "inspect" => crate::DerivedKind::Inspect,
    _ => return None,
  };
  let tree = module_item_tree(db, origin_file);
  for item in &tree.items {
    let (name, exported, derives) = match item {
      Item::Struct(item) => (&item.name, item.exported, item.derives),
      Item::Enum(item) => (&item.name, item.exported, item.derives),
      _ => continue,
    };
    if name != declared {
      continue;
    }
    let requested = match kind {
      crate::DerivedKind::Encode => derives.encode,
      crate::DerivedKind::Decode => derives.decode,
      crate::DerivedKind::Inspect => derives.inspect,
    };
    if !requested {
      return None;
    }
    return Some(crate::DerivedTarget {
      type_name: declared.to_owned(),
      kind,
      module: origin_file.path(db).to_owned(),
      item: u32::try_from(item.id().index()).unwrap_or(u32::MAX),
      exported,
    });
  }
  None
}

/// An enum declaration's constructor data, independent of the owning
/// tree's type arena (field types never matter to resolution).
#[derive(Debug, Clone)]
struct EnumDecl {
  /// The declaration this enum was traced to — `module path` + declared
  /// name — so the same enum reached under two local names (a direct
  /// import and a barrel alias) is one enum for bare-variant purposes.
  origin: (String, String),
  /// The name this enum is usable under in the importing module.
  name: String,
  /// The discriminant key (ADR-0020).
  tag: String,
  /// Variants in declaration order: name and declared field names.
  variants: Vec<(String, Vec<Option<String>>)>,
}

impl EnumDecl {
  fn from_item(item: &EnumItem, local_name: &str) -> Self {
    Self {
      origin: (String::new(), item.name.clone()),
      name: local_name.to_owned(),
      tag: item.tag.clone(),
      variants: item
        .variants
        .iter()
        .map(|variant| {
          (
            variant.name.clone(),
            variant
              .fields
              .iter()
              .map(|field| field.name.clone())
              .collect(),
          )
        })
        .collect(),
    }
  }

  fn target(&self, variant: &str) -> Option<ConstructorTarget> {
    self
      .variants
      .iter()
      .find(|(name, _)| name == variant)
      .map(|(name, fields)| ConstructorTarget {
        kind: ConstructorKind::Variant,
        enum_name: self.name.clone(),
        name: name.clone(),
        tag: self.tag.clone(),
        fields: fields.clone(),
      })
  }
}

/// The constructor target of a struct declaration.
fn struct_target(item: &StructItem) -> ConstructorTarget {
  ConstructorTarget {
    kind: ConstructorKind::Struct,
    enum_name: String::new(),
    name: item.name.clone(),
    tag: String::new(),
    fields: item.fields.iter().map(|field| field.name.clone()).collect(),
  }
}

/// The built-in `Option`/`Result` variants (ADR-0015).
fn builtin_variant(name: &str) -> Option<ConstructorTarget> {
  let (kind, fields) = match name {
    "Some" => (ConstructorKind::Some, vec![Some("value".to_owned())]),
    "None" => (ConstructorKind::None, Vec::new()),
    "Ok" => (ConstructorKind::Ok, vec![Some("value".to_owned())]),
    "Err" => (ConstructorKind::Err, vec![Some("error".to_owned())]),
    _ => return None,
  };
  Some(ConstructorTarget {
    kind,
    enum_name: String::new(),
    name: name.to_owned(),
    tag: String::new(),
    fields,
  })
}

/// The constructors in scope for one module: its own declarations, the
/// declarations its imports bring in (traced to their origins), and its
/// namespace imports. Built from position-free item trees only.
#[derive(Default)]
struct CtorEnv {
  /// Local struct declarations, by name.
  local_structs: BTreeMap<String, ConstructorTarget>,
  /// Local enum declarations, in source order.
  local_enums: Vec<EnumDecl>,
  /// Imported structs, by local name.
  imported_structs: BTreeMap<String, ConstructorTarget>,
  /// Imported enums, in import order (each under its local name).
  imported_enums: Vec<EnumDecl>,
  /// Namespace imports (direct or through a re-exported namespace), by
  /// local name: the module whose exports they stand for.
  namespaces: BTreeMap<String, SourceFile>,
  /// Locals of imports that failed to link (missing extension, unresolved
  /// module, or missing export): they resolve as unknown values, so no
  /// follow-on diagnostic is reported for them — nor, while any import
  /// failed, for `PascalCase` names that may be variants of an imported
  /// enum whose module never linked (ADR-0031 cascade suppression).
  failed_import_locals: BTreeSet<String>,
}

impl CtorEnv {
  fn struct_in_scope(&self, name: &str) -> Option<ConstructorTarget> {
    self
      .local_structs
      .get(name)
      .or_else(|| self.imported_structs.get(name))
      .cloned()
  }

  /// Every constructor a bare `name` could denote, in scope order:
  /// local enums, imported enums, then built-in `Option`/`Result`.
  fn variant_candidates(&self, name: &str) -> Vec<ConstructorTarget> {
    let mut out = Vec::new();
    let mut seen: BTreeSet<(String, String)> = BTreeSet::new();
    for decl in self.local_enums.iter().chain(&self.imported_enums) {
      // The same origin enum under two local names is one candidate.
      if !seen.insert((decl.origin.0.clone(), decl.origin.1.clone())) {
        continue;
      }
      if let Some(target) = decl.target(name) {
        out.push(target);
      }
    }
    if let Some(target) = builtin_variant(name) {
      out.push(target);
    }
    out
  }

  /// Every bare variant name usable in this module, plus the qualified
  /// numeric constants: the candidates an unknown-variant suggestion is
  /// drawn from.
  fn variant_names(&self) -> BTreeSet<String> {
    let mut names: BTreeSet<String> = [
      "Some",
      "None",
      "Ok",
      "Err",
      "Number::NaN",
      "Number::Infinity",
    ]
    .iter()
    .map(|name| (*name).to_owned())
    .collect();
    for decl in self.local_enums.iter().chain(&self.imported_enums) {
      for (variant, _) in &decl.variants {
        names.insert(variant.clone());
      }
    }
    names
  }

  /// Resolves `Type::Item` against the enums in scope (built-in
  /// `Option`/`Result` first, as before) and then the imported/local
  /// enums usable under `ty`.
  fn qualified_variant(&self, ty: &str, item: &str) -> Option<ConstructorTarget> {
    match ty {
      "Option" => {
        return builtin_variant(item)
          .filter(|target| matches!(target.kind, ConstructorKind::Some | ConstructorKind::None));
      },
      "Result" => {
        return builtin_variant(item)
          .filter(|target| matches!(target.kind, ConstructorKind::Ok | ConstructorKind::Err));
      },
      _ => {},
    }
    for decl in self.local_enums.iter().chain(&self.imported_enums) {
      if decl.name == ty
        && let Some(target) = decl.target(item)
      {
        return Some(target);
      }
    }
    None
  }
}

/// Whether `target` is a variant whose single field has no name: it is
/// stored under `value` (ADR-0021), not under `'0'`.
fn single_unnamed_variant(target: &ConstructorTarget) -> bool {
  target.kind == ConstructorKind::Variant && target.fields.len() == 1 && target.fields[0].is_none()
}

/// The runtime key of a constructor field at `index`: `None` when the
/// field is the value itself (`Some(x)`, a newtype struct), the declared
/// name when written, `value` for the unnamed single field of a variant,
/// the index as a string for a bare field type, and `fallback` when no
/// declared field matched.
fn field_runtime_key(
  target: &ConstructorTarget,
  index: Option<usize>,
  fallback: &str,
) -> Option<String> {
  if target.kind == ConstructorKind::Some {
    return None;
  }
  match index {
    Some(index) => {
      if target.kind == ConstructorKind::Struct
        && target.fields.len() == 1
        && target.fields[0].is_none()
      {
        return None;
      }
      if single_unnamed_variant(target) {
        return Some("value".to_owned());
      }
      Some(
        target
          .fields
          .get(index)
          .cloned()
          .flatten()
          .unwrap_or_else(|| index.to_string()),
      )
    },
    None => Some(if fallback.is_empty() {
      if single_unnamed_variant(target) {
        "value".to_owned()
      } else {
        "0".to_owned()
      }
    } else {
      fallback.to_owned()
    }),
  }
}

/// What `module` declares as `imported` (a struct or enum declaration),
/// whether or not it exports it: the lenient fallback for a failed import
/// (a missing export names a declaration the target has but does not
/// export), so its variants still resolve and only the link diagnostic
/// stands.
fn lenient_declared_decl(
  db: &dyn Db,
  module: SourceFile,
  imported: &str,
  local_name: &str,
) -> Option<ExportedDecl> {
  let tree = module_item_tree(db, module);
  for item in &tree.items {
    match item {
      Item::Struct(item) if item.name == imported => {
        return Some(ExportedDecl::Struct(struct_target(item)));
      },
      Item::Enum(item) if item.name == imported => {
        let mut decl = EnumDecl::from_item(item, local_name);
        decl.origin = (module.path(db).to_owned(), imported.to_owned());
        return Some(ExportedDecl::Enum(decl));
      },
      _ => {},
    }
  }
  None
}

/// Whether a relative specifier carries no file extension (ADR-0031
/// requires one).
fn missing_extension_specifier(source: &str) -> bool {
  (source.starts_with("./") || source.starts_with("../"))
    && std::path::Path::new(source).extension().is_none()
}

/// Builds the constructor environment of one module: its local
/// declarations, plus what each import brings in (traced through
/// re-exports to its origin declaration), and the binding kind each
/// import local carries in the module scope.
fn ctor_env(
  db: &dyn Db,
  package: Package,
  from_path: &str,
  tree: &ModuleItemTree,
) -> (CtorEnv, BTreeMap<String, BindingKind>) {
  let mut env = CtorEnv::default();
  let mut import_kinds: BTreeMap<String, BindingKind> = BTreeMap::new();
  for module_item in &tree.items {
    match module_item {
      Item::Struct(module_item) => {
        env
          .local_structs
          .insert(module_item.name.clone(), struct_target(module_item));
      },
      Item::Enum(module_item) => {
        let mut decl = EnumDecl::from_item(module_item, &module_item.name);
        decl.origin = (from_path.to_owned(), module_item.name.clone());
        env.local_enums.push(decl);
      },
      Item::Import(module_item) => {
        // A failed link (missing extension, unresolved module, missing
        // export) makes the import's locals resolve as unknown, so uses
        // of them — and of the variants of an imported enum — produce no
        // follow-on diagnostics (ADR-0031). Where the target file can
        // still be found (an extensionless specifier naming an existing
        // `.tg`/`.tgx` file, or a declaration the target does not
        // export), its constructors are brought in leniently instead.
        let source = module_item.source.as_deref();
        let missing_extension = source.is_some_and(missing_extension_specifier);
        let target = source.and_then(|source| {
          target_module(db, package, from_path, source).or_else(|| {
            if missing_extension {
              ["tg", "tgx"]
                .iter()
                .find_map(|ext| target_module(db, package, from_path, &format!("{source}.{ext}")))
            } else {
              None
            }
          })
        });
        let togi_relative_unresolved = source.is_some_and(|source| {
          crate::resolve_togi_specifier(from_path, source).is_some() && target.is_none()
        });
        for binding in &module_item.bindings {
          let exported = target.is_some_and(|module| {
            binding.kind == ImportBindingKind::Namespace
              || crate::lowering::module_exports(db, package, module).exports(&binding.imported)
          });
          if missing_extension || togi_relative_unresolved || (target.is_some() && !exported) {
            env.failed_import_locals.insert(binding.local.clone());
          }
          let decl = match (target, binding.kind) {
            (Some(module), ImportBindingKind::Namespace) => Some(ExportedDecl::Namespace(module)),
            (Some(module), ImportBindingKind::Named) =>
              exported_decl(db, package, module, &binding.imported, &binding.local)
                .or_else(|| lenient_declared_decl(db, module, &binding.imported, &binding.local)),
            (Some(module), ImportBindingKind::Default) =>
              exported_decl(db, package, module, "default", &binding.local),
            _ => None,
          };
          let kind = match decl {
            Some(ExportedDecl::Struct(target)) => {
              env.imported_structs.insert(binding.local.clone(), target);
              BindingKind::ImportStruct
            },
            Some(ExportedDecl::Enum(decl)) => {
              env.imported_enums.push(decl);
              BindingKind::ImportEnum
            },
            Some(ExportedDecl::Namespace(module)) => {
              env.namespaces.insert(binding.local.clone(), module);
              BindingKind::ImportNamespace
            },
            None => BindingKind::Value,
          };
          import_kinds.insert(binding.local.clone(), kind);
        }
      },
      _ => {},
    }
  }
  (env, import_kinds)
}

/// What kind of binding a name holds, for constructor classification:
/// a plain value binding shadows any constructor of the same name,
/// while an imported struct/enum name is the constructor itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BindingKind {
  /// A `let`, parameter, `fn` or ordinary import: a plain value.
  Value,
  /// An imported struct name: the struct constructor.
  ImportStruct,
  /// An imported enum name: usable qualified, or for bare variants.
  ImportEnum,
  /// A namespace import: a plain value, and a member namespace.
  ImportNamespace,
}

/// One effect whose operations are usable in a module, under a local
/// name (its own, or an import alias).
#[derive(Clone)]
struct EffectEntry {
  /// The name the effect is usable under here.
  local_name: String,
  /// The declaring module.
  file: SourceFile,
  /// The [`crate::Item::Effect`] item's index in that module.
  item: u32,
  /// The effect's declared name.
  effect: String,
  /// Whether the declaring effect is exported.
  exported: bool,
  /// Operations as `(name, ctl)` pairs, in declaration order.
  operations: Vec<(String, bool)>,
}

impl EffectEntry {
  /// The [`crate::OperationTarget`] for `operation` of this effect.
  fn target(&self, operation: &str, ctl: bool, module_db: &dyn Db) -> crate::OperationTarget {
    crate::OperationTarget {
      effect: self.effect.clone(),
      operation: operation.to_owned(),
      module: self.file.path(module_db).to_owned(),
      item: self.item,
      exported: self.exported,
      ctl,
    }
  }
}

/// The effects in scope for one module: its own declarations and the
/// effects its imports bring in (traced to their origins).
#[derive(Default)]
struct EffectEnv {
  entries: Vec<EffectEntry>,
  /// Import bindings that name an operation directly (`import { log }`):
  /// `(local name, effect entry, operation, ctl)`.
  imported_operations: Vec<(String, EffectEntry, String, bool)>,
}

impl EffectEnv {
  /// Every effect in scope providing operation `op`, deduplicated by
  /// declaring item (the same effect under two local names is one).
  fn candidates(&self, op: &str) -> Vec<EffectEntry> {
    let mut out: Vec<EffectEntry> = Vec::new();
    for entry in &self.entries {
      if entry.operations.iter().any(|(name, _)| name == op)
        && !out
          .iter()
          .any(|seen| seen.file == entry.file && seen.item == entry.item)
      {
        out.push(entry.clone());
      }
    }
    out
  }

  /// The effect usable under `name`, if any.
  fn by_local_name(&self, name: &str) -> Option<&EffectEntry> {
    self.entries.iter().find(|entry| entry.local_name == name)
  }
}

/// The effect entry for the `EffectItem` at `item` in `file`, usable
/// under `local_name`.
fn effect_entry_for(file: SourceFile, item: &crate::EffectItem, local_name: &str) -> EffectEntry {
  EffectEntry {
    local_name: local_name.to_owned(),
    file,
    item: u32::try_from(item.id.index()).unwrap_or(u32::MAX),
    effect: item.name.clone(),
    exported: item.exported,
    operations: item
      .operations
      .iter()
      .map(|op| (op.name.clone(), op.ctl))
      .collect(),
  }
}

/// The effect declaration `module` exports as `exported` (an effect
/// name, or one of its operation names), traced to its origin.
fn effect_origin_decl(
  db: &dyn Db,
  package: Package,
  module: SourceFile,
  exported: &str,
) -> Option<EffectEntry> {
  let (origin_file, origin_name) =
    export_origin(db, package, module, exported, &mut BTreeSet::new())?;
  let tree = module_item_tree(db, origin_file);
  for item in &tree.items {
    if let Item::Effect(item) = item
      && (item.name == origin_name || item.operations.iter().any(|op| op.name == origin_name))
    {
      let entry = effect_entry_for(origin_file, item, exported);
      return Some(entry);
    }
  }
  None
}

/// The effects in scope in `file`: local declarations plus imported
/// effects traced to their origins.
fn effect_env(db: &dyn Db, package: Package, tree: &ModuleItemTree, file: SourceFile) -> EffectEnv {
  let mut env = EffectEnv::default();
  for item in &tree.items {
    if let Item::Effect(item) = item {
      env.entries.push(effect_entry_for(file, item, &item.name));
    }
  }
  let from_path = file.path(db);
  for item in &tree.items {
    let Item::Import(import) = item else {
      continue;
    };
    let Some(source) = import.source.as_deref() else {
      continue;
    };
    let Some(target) = target_module(db, package, from_path, source) else {
      continue;
    };
    for binding in &import.bindings {
      if binding.kind == ImportBindingKind::Namespace {
        continue;
      }
      if let Some(mut entry) = effect_origin_decl(db, package, target, &binding.imported) {
        entry.local_name.clone_from(&binding.local);
        if let Some((_, ctl)) = entry
          .operations
          .iter()
          .find(|(op, _)| op == &binding.imported)
        {
          let ctl = *ctl;
          env.imported_operations.push((
            binding.local.clone(),
            entry.clone(),
            binding.imported.clone(),
            ctl,
          ));
        }
        env.entries.push(entry);
      }
    }
  }
  env
}

/// One visible binding.
#[derive(Debug, Clone, Copy)]
struct Binding {
  mutable: bool,
  kind: BindingKind,
  /// How many closures enclose the binding's declaration (ADR-0006):
  /// `0` at module and function level, incremented per nested closure.
  /// An assignment from a greater depth captures the binding mutably.
  closure_depth: usize,
  /// Where the binding is declared, when this body knows it: the
  /// related location of a `togi/mutable-capture` diagnostic.
  range: Option<TextRange>,
}

/// Resolves one body: its parameters, statements and tail expression,
/// classifying every constructor use (see [`ResolvedBody`]). Depends on
/// the importing module's own item tree, the position-free item trees
/// and export tables of the modules it imports constructors from, and
/// this body's lowering — never on those modules' bodies.
#[allow(
  clippy::too_many_lines,
  reason = "seeding the module scope, type scope and per-body resolver in one place"
)]
#[salsa::tracked(returns(clone))]
pub fn resolve_body(db: &dyn Db, package: Package, file: SourceFile, item: ItemId) -> ResolvedBody {
  let with = function_body_with_source_map(db, file, item);
  let body = &with.body;
  let map = &with.source_map;
  let tree_with = module_item_tree_with_source_map(db, file);
  let tree = &tree_with.tree;
  let from_path = file.path(db).to_owned();

  let (env, import_kinds) = ctor_env(db, package, &from_path, tree);
  let effects = effect_env(db, package, tree, file);

  // Module-level value bindings are visible in every body regardless of
  // order: `fn` names and import locals.
  let mut module_scope: BTreeMap<String, Binding> = BTreeMap::new();
  for module_item in &tree.items {
    match module_item {
      Item::Function(module_item) if !module_item.is_method() => {
        module_scope.insert(module_item.name.clone(), Binding {
          mutable: false,
          kind: BindingKind::Value,
          closure_depth: 0,
          range: None,
        });
      },
      Item::Import(module_item) =>
        for binding in &module_item.bindings {
          let kind = import_kinds
            .get(&binding.local)
            .copied()
            .unwrap_or(BindingKind::Value);
          module_scope.insert(binding.local.clone(), Binding {
            mutable: false,
            kind,
            closure_depth: 0,
            range: None,
          });
        },
      Item::Function(_)
      | Item::Struct(_)
      | Item::Enum(_)
      | Item::TypeAlias(_)
      | Item::Effect(_)
      | Item::EffectAlias(_)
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
  for (name, mutable, range) in top_level_lets(db, package, file, tree, visible_before) {
    module_scope.insert(name, Binding {
      mutable,
      kind: BindingKind::Value,
      closure_depth: 0,
      range,
    });
  }

  let mut type_scope = declared_type_names(tree);
  type_scope.extend(BUILTIN_TYPES.iter().map(|name| (*name).to_owned()));
  type_scope.insert("Async".to_owned());
  type_scope.insert("Js".to_owned());
  type_scope.extend(body.generic_params.iter().cloned());
  // A method body also sees its receiver type's generic parameters.
  if let Some(Item::Function(fn_item)) = item.get(tree)
    && let Some(receiver) = &fn_item.receiver
  {
    type_scope.extend(local_type_generic_params(tree, receiver.base_name()));
  }

  let mut resolver = Resolver {
    db,
    package,
    file,
    tree,
    body,
    map,
    env: &env,
    effects,
    scopes: vec![module_scope],
    type_scope,
    diagnostics: Vec::new(),
    exprs: Vec::new(),
    patterns: Vec::new(),
    expr_candidates: Vec::new(),
    pattern_candidates: Vec::new(),
    ctor_exprs: BTreeSet::new(),
    depth: 0,
    closure_depth: 0,
  };
  resolver.push_scope();
  for (index, param) in body.params.iter().enumerate() {
    let range = map.param_ranges.get(index).copied();
    resolver.bind_with_range(&param.name, param.mutable, range);
  }
  // Contracts (ADR-0029) resolve in the parameter scope; `ensures`
  // clauses additionally see `result` (the return value), which
  // shadows a parameter of the same name in that scope only.
  for clause in &body.requires {
    resolver.expr(clause.expr);
  }
  if !body.ensures.is_empty() {
    resolver.push_scope();
    resolver.bind_with_range("result", false, None);
    for clause in &body.ensures {
      resolver.expr(clause.expr);
    }
    resolver.pop_scope();
  }
  // Refinement predicates (ADR-0029) resolve in the parameter scope
  // with `self` bound to the guarded value: the parameter itself, or
  // the return value (`result`) for a return refinement.
  for guard in &body.refinements {
    resolver.push_scope();
    resolver.bind_with_range("self", false, None);
    resolver.expr(guard.expr);
    resolver.pop_scope();
  }
  resolver.hoist_local_fns(&body.statements);
  for statement in &body.statements {
    resolver.statement(statement);
  }
  if let Some(tail) = body.tail {
    resolver.expr(tail);
  }
  ResolvedBody {
    diagnostics: resolver.diagnostics,
    exprs: resolver.exprs,
    patterns: resolver.patterns,
    expr_candidates: resolver.expr_candidates,
    pattern_candidates: resolver.pattern_candidates,
  }
}

/// The bindings top-level `let` statements introduce, in execution order
/// (later bindings shadow earlier ones). With `before`, only items ahead
/// of that top-level item count. A pattern resolution classified as a
/// bare variant binds nothing.
fn top_level_lets(
  db: &dyn Db,
  package: Package,
  file: SourceFile,
  tree: &ModuleItemTree,
  before: Option<ItemId>,
) -> Vec<(String, bool, Option<TextRange>)> {
  let mut lets: Vec<(String, bool, Option<TextRange>)> = Vec::new();
  for item in &tree.items {
    if let Some(before) = before
      && item.id().index() >= before.index()
    {
      break;
    }
    if !matches!(item, Item::TopLevel(_)) {
      continue;
    }
    let with = function_body_with_source_map(db, file, item.id());
    let body = &with.body;
    let resolved = resolve_body(db, package, file, item.id());
    let classified: BTreeMap<PatternId, ResolvedPattern> = resolved.patterns.into_iter().collect();
    for statement in &body.statements {
      if let Statement::Let { pattern, .. } = statement {
        lets.extend(pattern_binds(
          body,
          *pattern,
          &classified,
          &with.source_map.pattern_ranges,
        ));
      }
    }
  }
  lets
}

struct Resolver<'a> {
  db: &'a dyn Db,
  package: Package,
  /// The module being resolved (for method-path origins).
  file: SourceFile,
  /// This module's item tree (for import tracing).
  tree: &'a ModuleItemTree,
  body: &'a Body,
  map: &'a BodySourceMap,
  env: &'a CtorEnv,
  effects: EffectEnv,
  scopes: Vec<BTreeMap<String, Binding>>,
  type_scope: BTreeSet<String>,
  diagnostics: Vec<Diagnostic>,
  exprs: Vec<(ExprId, ResolvedExpr)>,
  patterns: Vec<(PatternId, ResolvedPattern)>,
  expr_candidates: Vec<(ExprId, Vec<ConstructorTarget>)>,
  pattern_candidates: Vec<(PatternId, Vec<ConstructorTarget>)>,
  ctor_exprs: BTreeSet<ExprId>,
  depth: usize,
  closure_depth: usize,
}

impl Resolver<'_> {
  fn push_scope(&mut self) {
    self.scopes.push(BTreeMap::new());
  }

  fn pop_scope(&mut self) {
    self.scopes.pop();
  }

  fn bind_leaf(&mut self, pattern: PatternId, name: &str, mutable: bool) {
    let range = self.pattern_range(pattern);
    self.bind_with_range(name, mutable, Some(range));
  }

  fn bind_with_range(&mut self, name: &str, mutable: bool, range: Option<TextRange>) {
    if name.is_empty() || name == "_" {
      return;
    }
    if let Some(scope) = self.scopes.last_mut() {
      scope.insert(name.to_owned(), Binding {
        mutable,
        kind: BindingKind::Value,
        closure_depth: self.closure_depth,
        range,
      });
    }
  }

  /// Whether a lexical (non-module) binding shadows `name`.
  fn lookup_lexical(&self, name: &str) -> Option<Binding> {
    self
      .scopes
      .iter()
      .skip(1)
      .rev()
      .find_map(|scope| scope.get(name).copied())
  }

  /// Whether a plain value binding (lexical, top-level `let`, `fn`, or
  /// an ordinary import) shadows `name` as a constructor or namespace.
  fn value_shadowed(&self, name: &str) -> bool {
    if self.lookup_lexical(name).is_some() {
      return true;
    }
    matches!(
      self.scopes.first().and_then(|scope| scope.get(name)),
      Some(Binding {
        kind: BindingKind::Value,
        ..
      })
    )
  }

  /// The module namespace import `name` stands for, unless shadowed.
  fn namespace_target(&self, name: &str) -> Option<SourceFile> {
    if self.value_shadowed(name) {
      return None;
    }
    self.env.namespaces.get(name).copied()
  }

  fn record_expr(&mut self, id: ExprId, resolved: ResolvedExpr) {
    if let ResolvedExpr::Constructor(_) = resolved {
      self.ctor_exprs.insert(id);
    }
    self.exprs.push((id, resolved));
  }

  fn record_pattern(&mut self, id: PatternId, resolved: ResolvedPattern) {
    self.patterns.push((id, resolved));
  }

  /// Records a bare variant's full candidate set when several enums
  /// provide the name (ADR-0023): the classification recorded beside
  /// it is the first candidate, and type inference makes the final
  /// choice from the expected type (reporting `togi/ambiguous-variant`
  /// only when no expected type disambiguates).
  fn record_expr_candidates(&mut self, id: ExprId, candidates: &[ConstructorTarget]) {
    if candidates.len() > 1 {
      self.expr_candidates.push((id, candidates.to_vec()));
    }
  }

  fn record_pattern_candidates(&mut self, id: PatternId, candidates: &[ConstructorTarget]) {
    if candidates.len() > 1 {
      self.pattern_candidates.push((id, candidates.to_vec()));
    }
  }

  /// Whether expression `id` is a bare variant with several candidates.
  fn expr_is_ambiguous(&self, id: ExprId) -> bool {
    self.expr_candidates.iter().any(|(expr, _)| *expr == id)
  }

  /// The constructor `id` was classified as, if any.
  fn ctor_target_of(&self, id: ExprId) -> Option<ConstructorTarget> {
    self
      .exprs
      .iter()
      .rev()
      .find_map(|(expr, resolved)| match resolved {
        ResolvedExpr::Constructor(target) if *expr == id => Some(target.clone()),
        _ => None,
      })
  }

  /// The `Never` built-in `id` was classified as, if any.
  fn never_kind_of(&self, id: ExprId) -> Option<NeverKind> {
    self
      .exprs
      .iter()
      .rev()
      .find_map(|(expr, resolved)| match resolved {
        ResolvedExpr::Never(kind) if *expr == id => Some(*kind),
        _ => None,
      })
  }

  /// Reports a `PascalCase` pattern name that is no variant or constant in
  /// scope (`togi/unknown-variant`, ADR-0008): such a name never becomes a
  /// binding, so a misspelled variant cannot silently catch every value.
  /// When a close variant or constant is in scope the diagnostic suggests
  /// it and the fix writes it in place.
  fn unknown_variant(&mut self, name: &str, range: TextRange) {
    // A failed import's enum variants are unknowable here: the link
    // diagnostic already stands (ADR-0031 cascade suppression).
    if !self.env.failed_import_locals.is_empty() && is_pascal_case(name) {
      return;
    }
    let suggestion = did_you_mean(name, &self.env.variant_names());
    let mut diagnostic = Diagnostic::new(
      UNKNOWN_VARIANT_CODE,
      unknown_message("variant", name, suggestion.clone()),
      range,
    );
    if let Some(suggestion) = suggestion {
      diagnostic = diagnostic.with_fix(Fix {
        message: format!("write `{suggestion}`"),
        edits: vec![TextEdit {
          range,
          replacement: suggestion,
        }],
      });
    }
    self.diagnostics.push(diagnostic);
  }

  /// Classifies a bare effect-operation name (see the call site in
  /// `classify_name`), returning whether it classified one.
  fn classify_operation_name(&mut self, id: ExprId, name: &str) -> bool {
    let op_candidates = self.effects.candidates(name);
    if op_candidates.is_empty() {
      return false;
    }
    let entry = op_candidates[0].clone();
    if let Some((_, ctl)) = entry.operations.iter().find(|(op, _)| op == name) {
      let ctl = *ctl;
      self.record_expr(
        id,
        ResolvedExpr::Operation(entry.target(name, ctl, self.db)),
      );
    }
    if op_candidates.len() > 1 {
      let listing = op_candidates
        .iter()
        .map(|candidate| format!("{}::{name}", candidate.local_name))
        .collect::<Vec<_>>()
        .join(", ");
      let range = self.expr_range(id);
      let qualified = format!("{}::{name}", entry.local_name);
      self.diagnostics.push(
        Diagnostic::new(
          AMBIGUOUS_OPERATION_CODE,
          format!(
            "ambiguous operation `{name}`: it belongs to several effects in scope ({listing}); qualify it"
          ),
          range,
        )
        .with_fix(Fix {
          message: format!("qualify the operation as `{qualified}`"),
          edits: vec![TextEdit {
            range,
            replacement: qualified,
          }],
        }),
      );
    }
    true
  }

  /// Classifies a bare name: a lexical or module value binding wins
  /// (shadowing), then an imported/local struct, then a unique bare
  /// variant, then a JavaScript global; anything else is unresolved.
  fn classify_name(&mut self, id: ExprId, name: &str) {
    if name.is_empty() {
      return;
    }
    if self.lookup_lexical(name).is_some() {
      return;
    }
    // An import naming an operation directly (`import { log } …`):
    // classified like a bare operation of a local effect.
    if let Some((_, entry, operation, ctl)) = self
      .effects
      .imported_operations
      .iter()
      .find(|(local, _, _, _)| local == name)
    {
      let (entry, operation, ctl) = (entry.clone(), operation.clone(), *ctl);
      self.record_expr(
        id,
        ResolvedExpr::Operation(entry.target(&operation, ctl, self.db)),
      );
      return;
    }
    match self.scopes.first().and_then(|scope| scope.get(name)) {
      Some(Binding {
        kind: BindingKind::Value | BindingKind::ImportNamespace,
        ..
      }) => return,
      Some(Binding {
        kind: BindingKind::ImportStruct,
        ..
      }) => {
        if let Some(target) = self.env.imported_structs.get(name).cloned() {
          self.record_expr(id, ResolvedExpr::Constructor(target));
        }
        return;
      },
      Some(Binding {
        kind: BindingKind::ImportEnum,
        ..
      }) => {
        // An enum name alone is not a value (its variants are).
        if !is_js_global(name) {
          let range = self.expr_range(id);
          self.unresolved_name(name, range);
        }
        return;
      },
      None => {},
    }
    if let Some(target) = self.env.local_structs.get(name).cloned() {
      self.record_expr(id, ResolvedExpr::Constructor(target));
      return;
    }
    // A bare variant whose name is a JavaScript global resolves to the
    // global in value position (ADR-0023): `Error('x')` with an
    // `Event::Error` variant in scope is the global `Error`, and the
    // variant must be qualified (`Event::Error`). Patterns are unaffected
    // (they classify through `bind_pattern`/`path_pattern` below).
    if is_js_global(name) {
      return;
    }
    // The built-ins `panic`/`unreachable` (ADR-0013), resolved like a
    // built-in variant unless a binding above shadowed them.
    let never = match name {
      "panic" => Some(NeverKind::Panic),
      "unreachable" => Some(NeverKind::Unreachable),
      _ => None,
    };
    if let Some(kind) = never {
      self.record_expr(id, ResolvedExpr::Never(kind));
      return;
    }
    // The built-in `inspect(value, expected)` assertion (ADR-0032),
    // resolved like `panic` unless a binding above shadowed it.
    if name == "inspect" {
      self.record_expr(id, ResolvedExpr::InspectBuiltin);
      return;
    }
    // An effect operation (ADR-0016): a bare name provided by effects
    // in scope. Two effects providing it make the bare call ambiguous
    // (qualify it as `Effect::op`); the first candidate is recorded
    // either way, and the diagnostic blocks emission.
    if self.classify_operation_name(id, name) {
      return;
    }
    let candidates = self.env.variant_candidates(name);
    if !candidates.is_empty() {
      self.record_expr_candidates(id, &candidates);
      let target = candidates.into_iter().next().expect("candidates exist");
      self.record_expr(id, ResolvedExpr::Constructor(target));
      return;
    }
    if !is_js_global(name) {
      let range = self.expr_range(id);
      self.unresolved_name(name, range);
    }
  }

  /// The constructor a `::` path denotes, if any: a namespace path
  /// (`ns::Struct`, `ns::Enum::Variant`) or a qualified variant.
  fn path_ctor_target(&self, segments: &[String]) -> Option<ConstructorTarget> {
    if segments.len() >= 2
      && let Some(module) = self.namespace_target(&segments[0])
    {
      let by_namespace = match segments {
        [_, item] => match exported_decl(self.db, self.package, module, item, item) {
          Some(ExportedDecl::Struct(target)) => Some(target),
          _ => None,
        },
        [_, ty, variant] => match exported_decl(self.db, self.package, module, ty, ty) {
          Some(ExportedDecl::Enum(decl)) => decl.target(variant),
          _ => None,
        },
        _ => None,
      };
      if by_namespace.is_some() {
        return by_namespace;
      }
    }
    match segments {
      [ty, item] => self.env.qualified_variant(ty, item),
      _ => None,
    }
  }

  /// The method or associated function a `Type::name` (or
  /// `namespace::Type::name`) path denotes, traced to the module that
  /// declares `Type` (ADR-0005): resolution classifies the path
  /// here; visibility and typing are the type checker's.
  fn method_target(&self, segments: &[String]) -> Option<crate::MethodTarget> {
    let (origin_file, declared) = self.path_type_origin(segments)?;
    let method = segments.last()?;
    find_method_target(self.db, origin_file, &declared, method)
  }

  /// The derived associated function a `Type::name` path denotes, when
  /// the type derives that function (ADR-0009).
  fn derived_target(&self, segments: &[String]) -> Option<crate::DerivedTarget> {
    let (origin_file, declared) = self.path_type_origin(segments)?;
    let method = segments.last()?;
    find_derived_target(self.db, origin_file, &declared, method)
  }

  /// The `(declaring module, declared name)` a two- or three-segment
  /// qualified path's type part denotes, for method and derived
  /// classification.
  fn path_type_origin(&self, segments: &[String]) -> Option<(SourceFile, String)> {
    let first = segments.first()?;
    if self.lookup_lexical(first).is_some() {
      return None;
    }
    Some(match segments {
      [ty, _method] => {
        if self.value_shadowed(ty) {
          return None;
        }
        let local = self.env.local_structs.contains_key(ty)
          || self.env.local_enums.iter().any(|decl| decl.name == *ty);
        if local {
          (self.file, ty.clone())
        } else {
          let (import_item, binding) = import_binding(self.tree, ty)?;
          let source = import_item.source.as_deref()?;
          let target = target_module(self.db, self.package, self.file.path(self.db), source)?;
          export_origin(
            self.db,
            self.package,
            target,
            &binding.imported,
            &mut BTreeSet::new(),
          )?
        }
      },
      [namespace, ty, _method] => {
        let module = self.namespace_target(namespace)?;
        export_origin(self.db, self.package, module, ty, &mut BTreeSet::new())?
      },
      _ => return None,
    })
  }

  /// The effect operation a qualified path denotes (`Log::log`, or
  /// `namespace::Log::log` through a namespace import).
  fn operation_target(&self, segments: &[String]) -> Option<crate::OperationTarget> {
    match segments {
      [effect, op] => {
        if self.lookup_lexical(effect).is_some() {
          return None;
        }
        let entry = self.effects.by_local_name(effect)?;
        let (_, ctl) = entry.operations.iter().find(|(name, _)| name == op)?;
        let ctl = *ctl;
        Some(entry.target(op, ctl, self.db))
      },
      [namespace, effect, op] => {
        let module = self.namespace_target(namespace)?;
        let entry = effect_origin_decl(self.db, self.package, module, effect)?;
        let (_, ctl) = entry.operations.iter().find(|(name, _)| name == op)?;
        let ctl = *ctl;
        Some(entry.target(op, ctl, self.db))
      },
      _ => None,
    }
  }

  fn classify_path(&mut self, id: ExprId, segments: &[String]) {
    if segments.len() == 2
      && segments[0] == "Number"
      && (segments[1] == "NaN" || segments[1] == "Infinity")
    {
      self.record_expr(id, ResolvedExpr::Number(segments[1].clone()));
      return;
    }
    if let Some(target) = self.path_ctor_target(segments) {
      self.record_expr(id, ResolvedExpr::Constructor(target));
    } else if let Some(target) = self.operation_target(segments) {
      self.record_expr(id, ResolvedExpr::Operation(target));
    } else if let Some(target) = self.method_target(segments) {
      self.record_expr(id, ResolvedExpr::Method(target));
    } else if let Some(target) = self.derived_target(segments) {
      self.record_expr(id, ResolvedExpr::Derived(target));
    } else if segments.len() == 2
      && segments[1] == "new"
      && (segments[0] == "Map" || segments[0] == "Set")
    {
      // The built-in associated constructors `Map::new()` /
      // `Set::new()` (a user-defined `Map::new` method, found above,
      // still wins).
      self.record_expr(id, ResolvedExpr::BuiltinNew(segments[0].clone()));
    } else if !segments
      .first()
      .is_some_and(|first| self.env.failed_import_locals.contains(first))
    {
      // A qualified variant of an enum whose import failed is the link
      // diagnostic's cascade, not a second mistake.
      let range = self.expr_range(id);
      self.diagnostics.push(Diagnostic::unsupported(
        "not supported yet: paths with ::".to_owned(),
        range,
      ));
    }
  }

  /// A namespace member that is a struct (`shapes.Item` where
  /// `shapes` is a namespace import) is that struct's constructor.
  fn classify_member(&mut self, id: ExprId, object: ExprId, name: &str) {
    if let Some(Expr::Name(ns)) = self.body.exprs.get(index_of_expr(object)).cloned()
      && let Some(module) = self.namespace_target(&ns)
      && let Some(ExportedDecl::Struct(target)) =
        exported_decl(self.db, self.package, module, name, name)
    {
      self.record_expr(id, ResolvedExpr::Constructor(target));
    }
  }

  /// Binds a pattern's names and classifies its constructor uses on
  /// the way. In a *test* context (a match arm, `if let` / `while let`,
  /// a `let … else` pattern) a bare identifier that uniquely names a
  /// variant is that variant (binding nothing); in a plain binding
  /// context (`let Circle = 1`, a `for` variable) every identifier
  /// binds — a local binding shadows a constructor of the same name.
  #[allow(
    clippy::too_many_lines,
    reason = "one arm per pattern form, mirroring the HIR pattern enum"
  )]
  fn bind_pattern(&mut self, pattern: PatternId, test: bool) {
    match self.body.patterns.get(index_of_pattern(pattern)).cloned() {
      Some(Pattern::Bind { name, mutable }) => self.bind_leaf(pattern, &name, mutable),
      Some(Pattern::Identifier { name, mutable }) => {
        if test && !mutable && name != "_" && !name.is_empty() {
          let candidates = self.env.variant_candidates(&name);
          if !candidates.is_empty() {
            self.record_pattern_candidates(pattern, &candidates);
            let target = candidates.into_iter().next().expect("candidates exist");
            self.record_pattern(
              pattern,
              ResolvedPattern::Constructor(VariantPatternInfo {
                target,
                fields: Vec::new(),
              }),
            );
            return;
          }
          // A PascalCase name never binds (ADR-0008/0022): with no variant
          // or constant behind it, it is an unknown variant, not a
          // catch-all. CamelCase names and `_` still bind below.
          if is_pascal_case(&name) {
            let range = self.pattern_range(pattern);
            self.unknown_variant(&name, range);
            return;
          }
        }
        self.bind_leaf(pattern, &name, mutable);
      },
      Some(Pattern::Tuple(elements)) =>
        for element in elements {
          self.bind_pattern(element, test);
        },
      Some(Pattern::Array(elements)) =>
        for element in elements {
          match element {
            ArrayPatternElement::Pattern(pattern) | ArrayPatternElement::Rest(Some(pattern)) =>
              self.bind_pattern(pattern, test),
            ArrayPatternElement::Rest(None) => {},
          }
        },
      Some(Pattern::Or(alternatives)) => {
        let range = self.pattern_range(pattern);
        let mut expected: Option<BTreeSet<String>> = None;
        for alternative in &alternatives {
          self.bind_pattern(*alternative, test);
          let classified: BTreeMap<PatternId, ResolvedPattern> =
            self.patterns.iter().cloned().collect();
          let binds: BTreeSet<String> = pattern_binds(
            self.body,
            *alternative,
            &classified,
            &self.map.pattern_ranges,
          )
          .into_iter()
          .map(|(name, _, _)| name)
          .collect();
          match &expected {
            None => expected = Some(binds),
            Some(first) if *first != binds => {
              let list = |names: &BTreeSet<String>| {
                if names.is_empty() {
                  "nothing".to_owned()
                } else {
                  names
                    .iter()
                    .map(|name| format!("`{name}`"))
                    .collect::<Vec<_>>()
                    .join(", ")
                }
              };
              self.diagnostics.push(Diagnostic::new(
                OR_PATTERN_CODE,
                format!(
                  "or-pattern alternatives must bind the same names (the first binds {}; this one binds {})",
                  list(first),
                  list(&binds)
                ),
                range,
              ));
            },
            Some(_) => {},
          }
        }
      },
      Some(Pattern::Range { start, end, .. }) => {
        self.bind_pattern(start, test);
        self.bind_pattern(end, test);
      },
      Some(Pattern::Record { fields, .. }) =>
        for field in fields {
          self.bind_pattern(field.pattern, test);
        },
      Some(Pattern::PathVariant {
        segments,
        fields,
        has_arguments,
        brace_fields,
        has_rest,
      }) => self.path_pattern(
        pattern,
        &segments,
        &fields,
        has_arguments,
        brace_fields,
        has_rest,
        test,
      ),
      _ => {},
    }
  }

  /// Classifies a path pattern: a constructor pattern (fields bound
  /// through their assignments), a numeric constant, a type test
  /// (single-segment unknown), or unsupported (qualified unknown).
  #[allow(
    clippy::too_many_arguments,
    clippy::fn_params_excessive_bools,
    reason = "the written form of one path pattern (arguments, braces, rest) plus its test mode"
  )]
  fn path_pattern(
    &mut self,
    pattern: PatternId,
    segments: &[String],
    fields: &[PathVariantField],
    has_arguments: bool,
    brace_fields: bool,
    has_rest: bool,
    test: bool,
  ) {
    let range = self.pattern_range(pattern);
    if !has_arguments
      && segments.len() == 2
      && segments[0] == "Number"
      && (segments[1] == "NaN" || segments[1] == "Infinity")
    {
      let constant = if segments[1] == "NaN" {
        NumberConstant::NaN
      } else {
        NumberConstant::Infinity
      };
      self.record_pattern(pattern, ResolvedPattern::NumberConstant(constant));
      return;
    }
    let target = self.path_ctor_target(segments).or_else(|| match segments {
      [name] => self.env.struct_in_scope(name),
      _ => None,
    });
    if let Some(target) = target {
      self.check_pattern_braces(&target, brace_fields, has_rest, fields, range);
      let resolved_fields = self.assigned_fields(&target, fields, true, brace_fields);
      self.record_pattern(
        pattern,
        ResolvedPattern::Constructor(VariantPatternInfo {
          target,
          fields: resolved_fields,
        }),
      );
      for field in fields {
        self.bind_pattern(field.pattern, test);
      }

      return;
    }
    if let [name] = segments {
      let candidates = self.env.variant_candidates(name);
      if !candidates.is_empty() {
        self.record_pattern_candidates(pattern, &candidates);
        // With several candidates the field assignment (and its
        // diagnostics) belong to whichever variant inference chooses
        // by subject type; resolution assigns against the first only
        // so sub-patterns still bind, without reporting field errors
        // that may belong to another candidate.
        let diagnose = candidates.len() == 1;
        let target = candidates.into_iter().next().expect("candidates exist");
        if diagnose {
          self.check_pattern_braces(&target, brace_fields, has_rest, fields, range);
        }

        let resolved_fields = self.assigned_fields(&target, fields, diagnose, brace_fields);
        self.record_pattern(
          pattern,
          ResolvedPattern::Constructor(VariantPatternInfo {
            target,
            fields: resolved_fields,
          }),
        );
        for field in fields {
          self.bind_pattern(field.pattern, test);
        }

        return;
      }
      // A single-segment name that is no struct/variant is a
      // type-test pattern (`String(s)`, ADR-0019).
      if brace_fields && has_arguments {
        let name = segments.first().cloned().unwrap_or_default();
        let mut diagnostic = Diagnostic::new(
          BRACE_FIELDS_CODE,
          format!("`{name}` is a type test, so match it with parentheses: `{name}(…)`"),
          range,
        );
        if let Some(fix) = self.delimiter_fix(range, usize::from(range.start()), true, false) {
          diagnostic = diagnostic.with_fix(fix);
        }
        self.diagnostics.push(diagnostic);
      }
      self.record_pattern(pattern, ResolvedPattern::TypeTest);
      if let Some(first) = fields.first() {
        self.bind_pattern(first.pattern, test);
      }
    } else {
      // A qualified variant of an enum whose import failed is the link
      // diagnostic's cascade, not a second mistake.
      if !segments
        .first()
        .is_some_and(|first| self.env.failed_import_locals.contains(first))
      {
        self.diagnostics.push(Diagnostic::unsupported(
          "not supported yet: variant patterns with ::".to_owned(),
          range,
        ));
      }
      for field in fields {
        self.bind_pattern(field.pattern, test);
      }
    }
  }

  /// Reports an explicit pattern field `key_name: pattern` naming a field
  /// `target` does not declare (`togi/pattern-field`).
  fn unknown_explicit_field(
    &mut self,
    target: &ConstructorTarget,
    display: &str,
    key_name: &str,
    range: TextRange,
  ) {
    let declared: BTreeSet<String> = target.fields.iter().flatten().cloned().collect();
    let suffix = did_you_mean(key_name, &declared).map_or_else(String::new, |suggestion| {
      format!("; did you mean `{suggestion}`?")
    });
    self.diagnostics.push(Diagnostic::new(
      PATTERN_FIELD_CODE,
      format!("`{display}` has no field `{key_name}`{suffix}"),
      range,
    ));
  }

  /// Reports a pattern field of a multi-field constructor that does not
  /// name its field (`togi/pattern-field`). A machine-applicable fix is
  /// offered only when the binder matches exactly one declared field by
  /// prefix or by close edit distance (`h` → `height`, `wdith` → `width`):
  /// mapping binders by position would bake in the very bug this
  /// diagnostic exists for. Otherwise the message lists the fields and
  /// carries no fix.
  fn unnamed_pattern_field(
    &mut self,
    display: &str,
    bind_name: Option<&String>,
    declared: &[String],
    range: TextRange,
  ) {
    let fields = declared
      .iter()
      .map(|field| format!("`{field}`"))
      .collect::<Vec<_>>()
      .join(", ");
    let matched = bind_name.and_then(|name| matched_field(name, declared));
    let mut diagnostic = bind_name.map_or_else(
      || {
        Diagnostic::new(
          PATTERN_FIELD_CODE,
          if declared.len() == 1 {
            format!("patterns for `{display}` must name its field; fields are {fields}")
          } else {
            format!(
              "patterns for `{display}` must name the field when it has more \
               than one field; fields are {fields}"
            )
          },
          range,
        )
      },
      |name| {
        let write = matched.as_ref().map_or_else(
          || format!("; fields are {fields}"),
          |field_name| format!("; name the field: `{field_name}: {name}`"),
        );
        Diagnostic::new(
          PATTERN_FIELD_CODE,
          format!("`{display}` has no field `{name}`{write}"),
          range,
        )
      },
    );
    if let Some(field_name) = matched {
      diagnostic = diagnostic.with_fix(Fix {
        message: format!("name the field: `{field_name}: …`"),
        edits: vec![TextEdit {
          range: TextRange::empty(range.start()),
          replacement: format!("{field_name}: "),
        }],
      });
    }
    self.diagnostics.push(diagnostic);
  }

  /// Assigns a constructor pattern's written fields to the declared
  /// fields of `target` and reports the fields that do not name theirs
  /// (`togi/pattern-field`, ADR-0008): an explicit `name: pattern` goes
  /// to its field (unknown names are reported); in a pattern for a
  /// constructor with more than one field a bare name must be a field
  /// name (punning) and any other pattern must carry its field's name.
  /// Single-field constructors bind positionally, and a declaration that
  /// already errored for unnamed fields is not reported again here.
  fn assigned_fields(
    &mut self,
    target: &ConstructorTarget,
    written: &[PathVariantField],
    diagnose: bool,
    brace_fields: bool,
  ) -> Vec<VariantPatternField> {
    let body = self.body;
    let display = ctor_display(target);
    let all_named = !target.fields.is_empty() && target.fields.iter().all(Option::is_some);
    // Several fields always bind by name; in braces a single named
    // field does too (`Circle { r }` names no field), while in
    // parentheses it still binds positionally under the delimiter
    // habit diagnostic.
    let picky = all_named
      && matches!(
        target.kind,
        ConstructorKind::Struct | ConstructorKind::Variant
      )
      && (target.fields.len() > 1 || brace_fields);
    let mut assigned = vec![false; target.fields.len()];
    let mut fields = Vec::new();
    for field in written {
      let sub_range = self.pattern_range(field.pattern);
      let bind_name = pattern_bind_name(body, field.pattern);
      let is_wildcard = matches!(
        body.patterns.get(index_of_pattern(field.pattern)),
        Some(Pattern::Wildcard)
      );
      let (index, fallback): (Option<usize>, String) = if let Some(key_name) = &field.name {
        let index = target
          .fields
          .iter()
          .position(|field_name| field_name.as_deref() == Some(key_name.as_str()));
        if index.is_none() && all_named && diagnose {
          self.unknown_explicit_field(target, &display, key_name, sub_range);
        }
        (index, key_name.clone())
      } else {
        // A punned name goes to the field of its name when there is one.
        let named_index = bind_name.as_deref().and_then(|name| {
          target
            .fields
            .iter()
            .position(|field_name| field_name.as_deref() == Some(name))
        });
        if picky && named_index.is_none() && !is_wildcard && diagnose {
          let declared: Vec<String> = target.fields.iter().filter_map(Clone::clone).collect();
          self.unnamed_pattern_field(&display, bind_name.as_ref(), &declared, sub_range);
        }
        let index = named_index
          .filter(|index| !assigned[*index])
          .or_else(|| assigned.iter().position(|done| !*done));
        (index, bind_name.unwrap_or_default())
      };
      if let Some(index) = index {
        assigned[index] = true;
      }
      fields.push(VariantPatternField {
        key: field_runtime_key(target, index, &fallback),
        pattern: field.pattern,
      });
    }
    fields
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

  fn pattern_range(&self, id: PatternId) -> TextRange {
    let index = usize::try_from(id.0).unwrap_or(usize::MAX);
    self
      .map
      .pattern_ranges
      .get(index)
      .copied()
      .unwrap_or_else(|| TextRange::empty(TextSize::from(0)))
  }

  fn unresolved_name(&mut self, name: &str, range: TextRange) {
    if name.is_empty() {
      return;
    }
    // A `PascalCase` name with a failed import in the module may be a
    // variant of the enum that import failed to bring in: the link
    // diagnostic already stands (ADR-0031 cascade suppression).
    if !self.env.failed_import_locals.is_empty() && is_pascal_case(name) {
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

  /// Pre-binds a block's local `fn` names (ticket 04): they are
  /// hoisted within the block, callable before their line and
  /// mutually recursive with siblings.
  fn hoist_local_fns(&mut self, statements: &[Statement]) {
    for statement in statements {
      if let Statement::LocalFn { name, .. } = statement {
        self.bind_with_range(name, false, None);
      }
    }
  }

  fn statement(&mut self, statement: &Statement) {
    match statement {
      Statement::LocalFn { definition, .. } => {
        let definition = *definition;
        self.expr(definition);
      },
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
        // refers to an outer `x`. A `let … else` pattern is a test;
        // a plain `let` pattern only binds.
        self.bind_pattern(pattern, else_block.is_some());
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
          ForIterable::Range { start, end, .. } => {
            let start = *start;
            let end = *end;
            self.expr(start);
            self.expr(end);
          },
        }
        self.push_scope();
        self.bind_pattern(pattern, false);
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
            self.bind_pattern(pattern, true);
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
              let diagnostic = Diagnostic::new(
                ASSIGN_TO_IMMUTABLE_CODE,
                format!("cannot assign to `{name}` because it is not declared `mut`"),
                range,
              );
              // The declared-here label and the fix (insert `mut` at the
              // binding's name) need the binding's range; a module-level
              // `fn` or import binding has none and keeps the bare
              // diagnostic.
              let diagnostic = match binding.range {
                Some(declared) => diagnostic
                  .with_related("binding declared here", declared)
                  .with_fix(Fix {
                    message: format!("declare `{name}` mutable"),
                    edits: vec![TextEdit {
                      range: TextRange::empty(declared.start()),
                      replacement: "mut ".to_owned(),
                    }],
                  }),
                None => diagnostic,
              };
              self.diagnostics.push(diagnostic);
            } else if binding.closure_depth < self.closure_depth {
              let diagnostic = Diagnostic::new(
                MUTABLE_CAPTURE_CODE,
                format!(
                  "cannot assign to `{name}` inside a closure because it is a `let mut` binding declared outside the closure; return the new value, or keep the state outside the closure (for example, have the closure return the new value and assign it outside: `let inc = () => count + 1`)"
                ),
                range,
              );
              let diagnostic = match binding.range {
                Some(declared) => diagnostic.with_related("binding declared here", declared),
                None => diagnostic,
              };
              self.diagnostics.push(diagnostic);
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

  #[allow(
    clippy::too_many_lines,
    reason = "one arm per expression kind dispatching to its walker"
  )]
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
        self.classify_name(id, &name);
      },
      Expr::Path(segments) => {
        let segments = segments.clone();
        self.classify_path(id, &segments);
      },
      Expr::Member { object, name } => {
        let object = *object;
        let name = name.clone();
        self.classify_member(id, object, &name);
        self.expr(object);
      },
      Expr::Call {
        callee,
        args,
        brace_fields,
        ..
      } => {
        let args = args.clone();
        let brace_fields = *brace_fields;
        self.call_expr(id, *callee, &args, brace_fields);
      },
      Expr::New { callee, args } => {
        let args = args.clone();
        self.new_expr(id, *callee, &args);
      },
      Expr::Closure {
        params,
        return_type,
        effects,
        body,
      } => {
        let (params, return_type, body, effects) =
          (params.clone(), *return_type, *body, effects.clone());
        self.closure_expr(id, &params, return_type, effects.as_deref(), body);
      },
      Expr::Handle { expr, clauses } => {
        let (expr, clauses) = (*expr, clauses.clone());
        self.handle_expr(expr, &clauses);
      },
      Expr::Block { statements, tail } => {
        let statements = statements.clone();
        let tail = *tail;
        self.block_expr(&statements, tail);
      },
      Expr::Binary { left, right, .. } | Expr::Pipe { left, right } => {
        self.pair_expr(*left, *right);
      },
      Expr::Array(elements) | Expr::Tuple(elements) => {
        let elements = elements.clone();
        self.expr_each(&elements);
      },
      Expr::Record { fields } => {
        let values: Vec<ExprId> = fields.iter().map(RecordField::value).collect();
        self.expr_each(&values);
      },
      Expr::Jsx {
        tag,
        attributes,
        children,
      } => {
        let tag_expr = match tag {
          crate::JsxTag::Component(expr) => Some(*expr),
          crate::JsxTag::Intrinsic(_) | crate::JsxTag::Fragment => None,
        };
        let attributes = attributes.clone();
        let children = children.clone();
        if let Some(tag_expr) = tag_expr {
          self.expr(tag_expr);
        }
        for attribute in &attributes {
          self.expr(attribute.value());
        }
        self.expr_each(&children);
      },
      Expr::Template { exprs, .. } => {
        let exprs = exprs.clone();
        self.expr_each(&exprs);
      },
      Expr::Range { start, end, .. } => {
        self.pair_expr(*start, *end);
      },
      Expr::Index { object, index } => {
        self.pair_expr(*object, *index);
      },
      Expr::Unsafe(body) => {
        let body = *body;
        self.expr(body);
      },
      Expr::Try(argument)
      | Expr::Unary { arg: argument, .. }
      | Expr::Propagate(argument)
      | Expr::Await(argument)
      | Expr::Return(Some(argument))
      | Expr::Spread(argument) => {
        let argument = *argument;
        self.expr(argument);
      },
      Expr::Match { subject, arms } => {
        let (subject, arms) = (*subject, arms.clone());
        self.match_expr(subject, &arms);
      },
      Expr::If {
        condition,
        then_branch,
        else_branch,
      } => {
        let (condition, then_branch, else_branch) = (*condition, *then_branch, *else_branch);
        self.if_expr(condition, then_branch, else_branch);
      },
      Expr::BooleanLiteral(_)
      | Expr::StringLiteral(_)
      | Expr::NumberLiteral(_)
      | Expr::Return(None)
      | Expr::Break
      | Expr::Continue
      | Expr::Unsupported { .. } => {},
    }
    self.depth -= 1;
  }

  fn pair_expr(&mut self, left: ExprId, right: ExprId) {
    self.expr(left);
    self.expr(right);
  }

  fn new_expr(&mut self, id: ExprId, callee: ExprId, args: &[ExprId]) {
    self.expr(callee);
    // `new` is for extern JavaScript classes (ADR-0018), never for a togi
    // struct or variant constructor, which is a plain call. A bare name
    // that is a JS global was not classified as a constructor above, so
    // `new Error(…)` stays the global's `new` (ADR-0023).
    if let Some(target) = self.ctor_target_of(callee) {
      let display = ctor_display(&target);
      let range = self.expr_range(id);
      let callee_range = self.expr_range(callee);
      self.diagnostics.push(
        Diagnostic::new(
          NEW_CONSTRUCTOR_CODE,
          format!(
            "`new` cannot construct a togi value: `{display}` is a togi constructor; call it without `new`: `{display}`"
          ),
          range,
        )
        .with_fix(Fix {
          message: "drop `new`".to_owned(),
          edits: vec![TextEdit {
            range: TextRange::new(range.start(), callee_range.start()),
            replacement: String::new(),
          }],
        }),
      );
    }
    self.expr_each(args);
  }

  fn match_expr(&mut self, subject: ExprId, arms: &[crate::MatchArm]) {
    self.expr(subject);
    for arm in arms {
      self.push_scope();
      self.bind_pattern(arm.pattern, true);
      if let Some(guard) = arm.guard {
        self.expr(guard);
      }
      self.expr(arm.body);
      self.pop_scope();
    }
  }

  /// `panic(message)` takes exactly one argument; `unreachable()` at most
  /// one (ADR-0013). Named and spread arguments are never accepted here.
  fn check_never_call(&mut self, callee: ExprId, args: &[CallArg], kind: NeverKind) {
    let positional = args
      .iter()
      .filter(|arg| matches!(arg, CallArg::Positional(_)))
      .count();
    let has_named_or_spread = args
      .iter()
      .any(|arg| !matches!(arg, CallArg::Positional(_)));
    let valid = !has_named_or_spread
      && match kind {
        NeverKind::Panic => positional == 1,
        NeverKind::Unreachable => positional <= 1,
      };
    if !valid {
      let message = match kind {
        NeverKind::Panic => "`panic` takes exactly one message argument: `panic('…')`",
        NeverKind::Unreachable =>
          "`unreachable` takes at most one message argument: `unreachable()`",
      };
      self.diagnostics.push(Diagnostic::new(
        NEVER_CALL_CODE,
        message.to_owned(),
        self.expr_range(callee),
      ));
    }
  }

  /// A fix swapping the delimiters of the construct at `range`: the
  /// opening delimiter is the first `(` or `{` at or after
  /// `search_from`, the closing one the last byte of the range.
  /// `to_braces` picks the replacement pair.
  fn delimiter_fix(
    &self,
    range: TextRange,
    search_from: usize,
    brace_fields: bool,
    to_braces: bool,
  ) -> Option<Fix> {
    let source = self.file.text(self.db);
    let open_byte = if brace_fields { b'{' } else { b'(' };
    let open_at = source.as_bytes()[search_from ..]
      .iter()
      .position(|byte| *byte == open_byte)
      .map(|offset| search_from + offset)?;
    let (open_replacement, close_replacement) = if to_braces { ("{", "}") } else { ("(", ")") };
    let close_at = usize::from(range.end()).checked_sub(1)?;
    let expected_close = if brace_fields { b'}' } else { b')' };
    if source.as_bytes().get(close_at) != Some(&expected_close) {
      return None;
    }
    let edit = |at: usize, replacement: &str| -> Option<TextEdit> {
      Some(TextEdit {
        range: TextRange::new(
          TextSize::try_from(at).ok()?,
          TextSize::try_from(at + 1).ok()?,
        ),
        replacement: replacement.to_owned(),
      })
    };
    Some(Fix {
      message: if to_braces {
        "replace `( … )` with `{ … }`".to_owned()
      } else {
        "replace `{ … }` with `( … )`".to_owned()
      },
      edits: vec![
        edit(open_at, open_replacement)?,
        edit(close_at, close_replacement)?,
      ],
    })
  }

  /// A fix deleting a unit constructor's empty `{}`/`()` at `range`.
  fn empty_delimiters_fix(&self, range: TextRange, search_from: usize) -> Option<Fix> {
    let source = self.file.text(self.db);
    let bytes = source.as_bytes();
    let open_at = (search_from .. bytes.len()).find(|at| matches!(bytes[*at], b'{' | b'('))?;
    let close_at = usize::from(range.end()).checked_sub(1)?;
    if !matches!(bytes.get(close_at), Some(b'}' | b')')) {
      return None;
    }
    Some(Fix {
      message: "drop the empty delimiters".to_owned(),
      edits: vec![TextEdit {
        range: TextRange::new(
          TextSize::try_from(open_at).ok()?,
          TextSize::try_from(close_at + 1).ok()?,
        ),
        replacement: String::new(),
      }],
    })
  }

  /// Reports a constructor call written with the wrong delimiters for
  /// its fields (`togi/habit-brace-fields`, ADR-0021): a named-field
  /// constructor in parentheses, or a single unnamed field / unit
  /// variant in braces. A parenthesized call with a named argument was
  /// already diagnosed by the parser, so it is not reported again.
  fn check_call_braces(
    &mut self,
    id: ExprId,
    callee: ExprId,
    target: Option<&ConstructorTarget>,
    args: &[CallArg],
    brace_fields: bool,
  ) {
    if self.expr_is_ambiguous(callee) {
      return;
    }
    let range = self.expr_range(id);
    let search_from = usize::from(self.expr_range(callee).end());
    let Some(target) = target else {
      if brace_fields && self.callee_resolved(callee) {
        let callee_range = self.expr_range(callee);
        let source = self.file.text(self.db);
        let name = source
          .get(usize::from(callee_range.start()) .. usize::from(callee_range.end()))
          .unwrap_or_default()
          .trim()
          .to_owned();
        let mut diagnostic = Diagnostic::new(
          BRACE_FIELDS_CODE,
          format!(
            "`{name}` is not a constructor with named fields; call it with parentheses: `{name}(…)`"
          ),
          range,
        );
        if let Some(fix) = self.delimiter_fix(range, search_from, true, false) {
          diagnostic = diagnostic.with_fix(fix);
        }
        self.diagnostics.push(diagnostic);
      }
      return;
    };
    let display = ctor_display(target);
    let named = target_is_named(target);
    if named && !brace_fields {
      if args.iter().all(|arg| !matches!(arg, CallArg::Named { .. })) {
        let mut diagnostic = Diagnostic::new(
          BRACE_FIELDS_CODE,
          format!("`{display}` has named fields, so construct it with braces: `{display} {{ … }}`"),
          range,
        );
        if let Some(fix) = self.delimiter_fix(range, search_from, false, true) {
          diagnostic = diagnostic.with_fix(fix);
        }
        self.diagnostics.push(diagnostic);
      }
    } else if !named && brace_fields {
      let mut diagnostic = if target.fields.is_empty() {
        Diagnostic::new(
          BRACE_FIELDS_CODE,
          format!("`{display}` has no fields, so write it without arguments: `{display}`"),
          range,
        )
      } else {
        Diagnostic::new(
          BRACE_FIELDS_CODE,
          format!("`{display}` takes its single field with parentheses: `{display}(…)`"),
          range,
        )
      };
      let fix = if target.fields.is_empty() {
        self.empty_delimiters_fix(range, search_from)
      } else {
        self.delimiter_fix(range, search_from, true, false)
      };
      if let Some(fix) = fix {
        diagnostic = diagnostic.with_fix(fix);
      }
      self.diagnostics.push(diagnostic);
    }
  }

  /// Reports a constructor pattern written with the wrong delimiters
  /// for its fields (see [`Self::check_call_braces`]). A parenthesized
  /// pattern with a named field, a rest, or several fields was already
  /// diagnosed by the parser.
  #[allow(clippy::too_many_arguments)]
  fn check_pattern_braces(
    &mut self,
    target: &ConstructorTarget,
    brace_fields: bool,
    has_rest: bool,
    fields: &[PathVariantField],
    range: TextRange,
  ) {
    let display = ctor_display(target);
    let named = target_is_named(target);
    let search_from = usize::from(range.start());
    if named && !brace_fields {
      let parser_named =
        has_rest || fields.len() > 1 || fields.iter().any(|field| field.name.is_some());
      if !parser_named {
        let mut diagnostic = Diagnostic::new(
          BRACE_FIELDS_CODE,
          format!("`{display}` has named fields, so match it with braces: `{display} {{ … }}`"),
          range,
        );
        if let Some(fix) = self.delimiter_fix(range, search_from, false, true) {
          diagnostic = diagnostic.with_fix(fix);
        }
        self.diagnostics.push(diagnostic);
      }
    } else if !named && brace_fields {
      let mut diagnostic = if target.fields.is_empty() {
        Diagnostic::new(
          BRACE_FIELDS_CODE,
          format!("`{display}` has no fields, so write it without arguments: `{display}`"),
          range,
        )
      } else {
        Diagnostic::new(
          BRACE_FIELDS_CODE,
          format!("`{display}` takes its single field with parentheses: `{display}(…)`"),
          range,
        )
      };
      let fix = if target.fields.is_empty() {
        self.empty_delimiters_fix(range, search_from)
      } else {
        self.delimiter_fix(range, search_from, true, false)
      };
      if let Some(fix) = fix {
        diagnostic = diagnostic.with_fix(fix);
      }
      self.diagnostics.push(diagnostic);
    }
  }

  /// Reports a spread in a constructor call that is not a struct update
  /// (`togi/constructor-spread`, ADR-0021).
  fn check_constructor_spread(&mut self, target: &ConstructorTarget, value: ExprId) {
    let display = ctor_display(target);
    let message = if target.kind != ConstructorKind::Struct {
      format!(
        "`{display}` is an enum variant, so a spread cannot update it; spread updates a struct only: `Point {{ ...p, x: 5 }}`"
      )
    } else if target.fields.len() <= 1 {
      format!(
        "`{display}` has at most one field, so a spread cannot update it; spread updates a multi-field struct only: `Point {{ ...p, x: 5 }}`"
      )
    } else {
      "a struct-update spread must be the first argument and appear at most once: `Point { ...p, x: 5 }`"
        .to_owned()
    };
    self.diagnostics.push(Diagnostic::new(
      CONSTRUCTOR_SPREAD_CODE,
      message,
      self.expr_range(value),
    ));
  }

  /// Constructor punning (ADR-0021): the field a bare name argument puns,
  /// when it names one of `target`'s fields on a named-field constructor.
  fn punned_field_name(&self, target: &ConstructorTarget, value: ExprId) -> Option<String> {
    if target.fields.is_empty() || !target.fields.iter().all(Option::is_some) {
      return None;
    }
    match self.body.exprs.get(index_of_expr(value)) {
      Some(Expr::Name(name))
        if target
          .fields
          .iter()
          .any(|field| field.as_deref() == Some(name.as_str())) =>
        Some(name.clone()),
      _ => None,
    }
  }

  /// Reports a positional argument to a constructor that may not be
  /// positional there (ADR-0021): after a named argument, or at all on a
  /// multi-field constructor. A punned argument (`pun_field` set) is named.
  #[allow(clippy::too_many_arguments)]
  fn check_positional_argument(
    &mut self,
    target: &ConstructorTarget,
    value: ExprId,
    field_name: Option<&String>,
    seen_named: bool,
    multi_named: bool,
    pun_field: Option<&String>,
    unnamed: &mut Vec<(TextRange, Option<String>)>,
  ) {
    if pun_field.is_some() {
      return;
    }
    let display = ctor_display(target);
    let range = self.expr_range(value);
    let named_fix = |diagnostic: Diagnostic, field_name: Option<&String>| match field_name {
      Some(field_name) => diagnostic.with_fix(Fix {
        message: format!("name the argument: `{field_name}: …`"),
        edits: vec![TextEdit {
          range: TextRange::empty(range.start()),
          replacement: format!("{field_name}: "),
        }],
      }),
      None => diagnostic,
    };
    if seen_named && (multi_named || target.fields.len() <= 1) {
      let diagnostic = Diagnostic::new(
        POSITIONAL_AFTER_NAMED_CODE,
        format!(
          "positional argument after named arguments in `{display}` construction; name the argument"
        ),
        range,
      );
      let diagnostic = if multi_named {
        named_fix(diagnostic, field_name)
      } else {
        diagnostic
      };
      self.diagnostics.push(diagnostic);
    } else if multi_named {
      // Collected, not reported here: one diagnostic per call (emitted by
      // `call_expr` after the loop) names every unnamed argument and
      // carries one fix naming them all (ADR-0021).
      unnamed.push((range, field_name.cloned()));
    }
  }

  /// Whether a call's callee resolved to a value: a binding, a JS global,
  /// or a constructor. An unresolved callee (an unknown name, a failed
  /// import local, a path with `::` that is not a constructor) reports its
  /// own diagnostic; a named-arguments follow-on would be a cascade.
  fn callee_resolved(&self, callee: ExprId) -> bool {
    match self.body.exprs.get(index_of_expr(callee)) {
      Some(Expr::Name(name)) => {
        if self.env.failed_import_locals.contains(name) {
          return false;
        }
        if let Some(binding) = self.lookup(name) {
          return binding.kind != BindingKind::ImportEnum;
        }
        self.env.local_structs.contains_key(name)
          || self.env.imported_structs.contains_key(name)
          || is_js_global(name)
          || !self.env.variant_candidates(name).is_empty()
          || !self.effects.candidates(name).is_empty()
      },
      Some(Expr::Path(segments)) =>
        !segments
          .first()
          .is_some_and(|first| self.env.failed_import_locals.contains(first))
          && (self.path_ctor_target(segments).is_some()
            || self.operation_target(segments).is_some()
            || matches!(
              segments.as_slice(),
              [first, second] if second == "new" && (first == "Map" || first == "Set")
            )
            || segments
              .first()
              .is_some_and(|first| self.namespace_target(first).is_some())),
      // Any other callee shape is an expression that resolved as a value
      // (a member access, a closure, a call result).
      _ => true,
    }
  }

  #[allow(
    clippy::too_many_lines,
    reason = "one pass over a call's arguments: named, spread, positional and capture checks"
  )]
  fn call_expr(&mut self, id: ExprId, callee: ExprId, args: &[CallArg], brace_fields: bool) {
    self.expr(callee);
    // Named arguments belong to constructor calls (ADR-0021); anywhere
    // else they stay `togi/unsupported`, as lowering reported before.
    let is_ctor = self.ctor_exprs.contains(&callee);
    let target = self.ctor_target_of(callee);
    self.check_call_braces(id, callee, target.as_ref(), args, brace_fields);
    let never_kind = self.never_kind_of(callee);
    let callee_resolved = self.callee_resolved(callee);
    if let Some(kind) = never_kind {
      self.check_never_call(callee, args, kind);
    }
    // A constructor with more than one named field takes only named
    // arguments (ADR-0021); a declaration that already errored for
    // unnamed fields is not reported again at its call sites.
    let multi_named = target
      .as_ref()
      .is_some_and(|target| target.fields.len() > 1 && target.fields.iter().all(Option::is_some));
    let mut claimed_fields: BTreeSet<String> = args
      .iter()
      .filter_map(|arg| match arg {
        CallArg::Named { key, .. } => Some(key.clone()),
        _ => None,
      })
      .collect();
    let spread_count = args
      .iter()
      .filter(|arg| matches!(arg, CallArg::Spread(_)))
      .count();
    let mut seen_named = false;
    let mut positional_index = 0_usize;
    // Unnamed positional arguments of a multi-field constructor call,
    // reported once after the loop (see `check_positional_argument`).
    let mut unnamed_args: Vec<(TextRange, Option<String>)> = Vec::new();
    for (arg_index, arg) in args.iter().enumerate() {
      match arg {
        CallArg::Named { value, .. } => {
          let value = *value;
          self.expr(value);

          seen_named = true;
          if !is_ctor && never_kind.is_none() && callee_resolved {
            let range = self.expr_range(value);
            self.diagnostics.push(Diagnostic::unsupported(
              "not supported yet: named arguments".to_owned(),
              range,
            ));
          }
        },
        CallArg::Spread(value) => {
          let value = *value;
          self.expr(value);
          // A struct update (`Point(...p, x: 5)`, ADR-0021): at most one
          // spread, first, and only in a multi-field struct constructor.
          // The base need not be provably the same struct (there are no
          // types yet); it still emits `{ ...p, x: 5 }`.
          let valid_spread = target.as_ref().is_some_and(|target| {
            target.kind == ConstructorKind::Struct
              && target.fields.len() > 1
              && arg_index == 0
              && spread_count == 1
          });
          if let Some(target) = &target
            && !valid_spread
          {
            self.check_constructor_spread(target, value);
          }
          if !valid_spread {
            positional_index += 1;
          }
        },
        CallArg::Positional(value) => {
          let value = *value;
          self.expr(value);

          if let Some(target) = &target {
            // The field this positional argument fills, when naming it
            // is possible and it is not already named in the call.
            let field_name = target
              .fields
              .get(positional_index)
              .cloned()
              .flatten()
              .filter(|name| !claimed_fields.contains(name));
            // Constructor punning (ADR-0021): a bare identifier argument
            // whose name equals a field name is that field, as in patterns
            // and records (`Config(host, port, debug)`). Any other
            // positional argument to a multi-field constructor stays an
            // error below.
            let pun_field = self.punned_field_name(target, value);
            if let Some(field) = &pun_field {
              claimed_fields.insert(field.clone());
              seen_named = true;
            }
            // A bare variant with several candidates is checked
            // against whichever candidate inference chooses (ADR-0023):
            // positional-argument diagnostics against the first
            // candidate may belong to another.
            if self.expr_is_ambiguous(callee) {
              positional_index += 1;
              continue;
            }
            // In braces a single named field is never filled by
            // position (ADR-0008): `Wrap { x }` puns only when `x` is
            // the field's name (above); anything else names no field.
            if brace_fields
              && pun_field.is_none()
              && target_is_named(target)
              && target.fields.len() == 1
              && let Some(field_name) = target.fields.first().cloned().flatten()
            {
              let display = ctor_display(target);
              self.diagnostics.push(Diagnostic::new(
                UNNAMED_CONSTRUCTION_CODE,
                format!(
                  "`{display}` has one named field `{field_name}`, so write it by name: `{display} {{ {field_name}: … }}`"
                ),
                self.expr_range(value),
              ));
              positional_index += 1;
              continue;
            }
            self.check_positional_argument(
              target,
              value,
              field_name.as_ref(),
              seen_named,
              multi_named,
              pun_field.as_ref(),
              &mut unnamed_args,
            );
          }
          positional_index += 1;
        },
      }
    }
    self.report_unnamed_args(target.as_ref(), &unnamed_args);
  }

  /// Reports a call's unnamed positional arguments as one diagnostic
  /// (`togi/unnamed-construction`) with one fix naming every argument
  /// that has a determinable field.
  fn report_unnamed_args(
    &mut self,
    target: Option<&ConstructorTarget>,
    unnamed_args: &[(TextRange, Option<String>)],
  ) {
    let (Some(target), Some((first, _)), Some((last, _))) =
      (target, unnamed_args.first(), unnamed_args.last())
    else {
      return;
    };
    let display = ctor_display(target);
    let range = TextRange::new(first.start(), last.end());
    let listing = unnamed_args
      .iter()
      .filter_map(|(_, field_name)| field_name.as_ref())
      .map(|field_name| format!("`{field_name}: …`"))
      .collect::<Vec<_>>()
      .join(", ");
    let write = if listing.is_empty() {
      String::new()
    } else {
      format!("; write {listing}")
    };
    let diagnostic = Diagnostic::new(
      UNNAMED_CONSTRUCTION_CODE,
      format!("`{display}` has more than one field, so every argument must be named{write}"),
      range,
    );
    let edits: Vec<TextEdit> = unnamed_args
      .iter()
      .filter_map(|(arg_range, field_name)| {
        field_name.as_ref().map(|field_name| TextEdit {
          range: TextRange::empty(arg_range.start()),
          replacement: format!("{field_name}: "),
        })
      })
      .collect();
    let diagnostic = if edits.is_empty() {
      diagnostic
    } else {
      diagnostic.with_fix(Fix {
        message: format!("name the arguments: {listing}"),
        edits,
      })
    };
    self.diagnostics.push(diagnostic);
  }

  fn block_expr(&mut self, statements: &[Statement], tail: Option<ExprId>) {
    self.push_scope();
    self.hoist_local_fns(statements);
    for statement in statements {
      self.statement(statement);
    }
    if let Some(tail) = tail {
      self.expr(tail);
    }
    self.pop_scope();
  }

  fn handle_expr(&mut self, expr: ExprId, clauses: &[crate::HandlerClause]) {
    self.expr(expr);
    for clause in clauses {
      let (params, body) = match clause {
        crate::HandlerClause::Operation { params, body, .. }
        | crate::HandlerClause::Return { params, body } => (params, *body),
      };
      self.push_scope();
      for param in params {
        if let Some(ty) = param.ty {
          self.resolve_type(ty);
        }
        self.bind_with_range(&param.name, param.mutable, None);
      }
      self.expr(body);
      self.pop_scope();
    }
  }

  fn closure_expr(
    &mut self,
    id: ExprId,
    params: &[crate::Param],
    return_type: Option<TypeId>,
    effects: Option<&[crate::EffectTermHir]>,
    body: ExprId,
  ) {
    for param in params {
      if let Some(ty) = param.ty {
        self.resolve_type(ty);
      }
    }
    if let Some(ty) = return_type {
      self.resolve_type(ty);
    }
    if let Some(effects) = effects {
      let range = self.expr_range(id);
      walk_effect_terms(
        &self.body.types,
        &self.map.type_ranges,
        effects,
        &self.type_scope,
        &mut self.diagnostics,
        0,
        range,
      );
    }
    self.closure_depth += 1;
    self.push_scope();
    let param_ranges = self.map.closure_param_ranges.get(index_of_expr(id));
    for (index, param) in params.iter().enumerate() {
      let range = param_ranges.and_then(|ranges| ranges.get(index)).copied();
      self.bind_with_range(&param.name, param.mutable, range);
    }
    self.expr(body);
    self.pop_scope();
    self.closure_depth -= 1;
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
        self.bind_pattern(pattern, true);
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
/// shadow earlier ones), given the classifications resolution recorded
/// for this body: a classified bare variant binds nothing, a type-test
/// pattern binds through its first field only. Literals, wildcards and
/// rests bind nothing.
fn pattern_binds(
  body: &Body,
  pattern: PatternId,
  classified: &BTreeMap<PatternId, ResolvedPattern>,
  ranges: &[TextRange],
) -> Vec<(String, bool, Option<TextRange>)> {
  fn go(
    body: &Body,
    pattern: PatternId,
    classified: &BTreeMap<PatternId, ResolvedPattern>,
    ranges: &[TextRange],
    out: &mut Vec<(String, bool, Option<TextRange>)>,
    depth: usize,
  ) {
    if depth > MAX_DEPTH {
      return;
    }
    match body.patterns.get(index_of_pattern(pattern)) {
      Some(Pattern::Bind { name, mutable } | Pattern::Identifier { name, mutable })
        if name != "_" && !name.is_empty() && !classified.contains_key(&pattern) =>
      {
        let range = ranges.get(index_of_pattern(pattern)).copied();
        out.push((name.clone(), *mutable, range));
      },
      Some(Pattern::Tuple(elements)) => {
        let elements = elements.clone();
        for element in elements {
          go(body, element, classified, ranges, out, depth + 1);
        }
      },
      Some(Pattern::Array(elements)) => {
        let elements = elements.clone();
        for element in elements {
          match element {
            ArrayPatternElement::Pattern(pattern) | ArrayPatternElement::Rest(Some(pattern)) =>
              go(body, pattern, classified, ranges, out, depth + 1),
            ArrayPatternElement::Rest(None) => {},
          }
        }
      },
      // Every alternative binds the same names (checked in `bind_pattern`),
      // so the first alternative's bindings are the pattern's bindings.
      Some(Pattern::Or(alternatives)) =>
        if let Some(first) = alternatives.first().copied() {
          go(body, first, classified, ranges, out, depth + 1);
        },
      Some(Pattern::Range { start, end, .. }) => {
        let (start, end) = (*start, *end);
        go(body, start, classified, ranges, out, depth + 1);
        go(body, end, classified, ranges, out, depth + 1);
      },
      Some(Pattern::Record { fields, .. }) => {
        let fields = fields.clone();
        for field in fields {
          go(body, field.pattern, classified, ranges, out, depth + 1);
        }
      },
      Some(Pattern::PathVariant { fields, .. }) => {
        let fields = fields.clone();
        match classified.get(&pattern) {
          Some(ResolvedPattern::TypeTest) =>
            if let Some(first) = fields.first() {
              go(body, first.pattern, classified, ranges, out, depth + 1);
            },
          Some(ResolvedPattern::NumberConstant(_)) => {},
          _ =>
            for field in fields {
              go(body, field.pattern, classified, ranges, out, depth + 1);
            },
        }
      },
      _ => {},
    }
  }
  let mut out = Vec::new();
  go(body, pattern, classified, ranges, &mut out, 0);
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
