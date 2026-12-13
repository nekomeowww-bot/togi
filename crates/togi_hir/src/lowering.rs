//! CST → HIR lowering, as salsa queries.
//!
//! `module_item_tree_with_source_map` reads signatures only (no bodies),
//! `function_body_with_source_map` lowers one item's body, the plain
//! `module_item_tree` / `function_body` queries project the position-free
//! halves (so a text-only edit backdates their consumers), and
//! `module_diagnostics` concatenates syntax, lowering and resolution
//! diagnostics in source order. Unsupported constructs do not stop
//! lowering: they become `Unsupported` HIR nodes plus a `togi/unsupported`
//! diagnostic in the relevant source map, and emission refuses to run while
//! any diagnostic exists.

use std::collections::BTreeSet;

use togi_db::{AMBIGUOUS_VARIANT_CODE, Db, Diagnostic, Package, SourceFile};
use togi_syntax::{
  AnyTogiArgument,
  AnyTogiArmBody,
  AnyTogiAttributeArgument,
  AnyTogiElseBody,
  AnyTogiExpression,
  AnyTogiFunctionBody,
  AnyTogiIfCondition,
  AnyTogiImportSpecifiers,
  AnyTogiItem,
  AnyTogiPathSegment,
  AnyTogiPattern,
  AnyTogiRecordKey,
  AnyTogiRecordMember,
  AnyTogiRecordPatternField,
  AnyTogiStatement,
  AnyTogiType,
  AnyTogiVariantPatternField,
  AstNode,
  FileKind,
  Fix,
  TextEdit,
  TextRange,
  TextSize,
  TogiAttributes,
  TogiBlockExpression,
  TogiCallArguments,
  TogiClosureExpression,
  TogiFieldList,
  TogiLetStatement,
  TogiModule,
  TogiName,
  TogiParameters,
  TogiTypeParameters,
};

use crate::{
  BinaryOp,
  Body,
  BodySourceMap,
  BodyWithSourceMap,
  ConstructorArg,
  ConstructorKind,
  ConstructorTarget,
  EnumItem,
  EnumVariant,
  ExportAllItem,
  ExportDefaultItem,
  ExportNamedItem,
  ExportSpecifierItem,
  Expr,
  ExprId,
  FnItem,
  ForIterable,
  IfCondition,
  ImportBinding,
  ImportBindingKind,
  ImportItem,
  Item,
  ItemId,
  ItemSourceMap,
  LiteralPattern,
  MatchArm,
  ModuleExports,
  ModuleItemTree,
  ModuleItemTreeSourceMap,
  ModuleItemTreeWithSourceMap,
  NumberConstant,
  Param,
  Pattern,
  PatternId,
  RecordField,
  RecordPatternField,
  Statement,
  StructItem,
  TopLevelItem,
  Type,
  TypeAliasItem,
  TypeField,
  TypeId,
  UnaryOp,
  UnsupportedItem,
  VariantPatternField,
  VariantPatternInfo,
};

/// Lowers a module's item tree with its source map: names and kinds of
/// items, imports and exports are recorded, bodies are not (see
/// `function_body_with_source_map`).
#[salsa::tracked(returns(clone))]
pub fn module_item_tree_with_source_map(
  db: &dyn Db,
  file: SourceFile,
) -> ModuleItemTreeWithSourceMap {
  let parsed = togi_db::parse(db, file);
  let cst_items = parsed
    .module()
    .map_or_else(Vec::new, |module| collect_items(&module));
  let mut types = TypeBuilder::default();
  let mut items = Vec::new();
  let mut diagnostics = Vec::new();
  let mut item_maps = Vec::new();
  for (index, item) in cst_items.into_iter().enumerate() {
    let id = ItemId(u32::try_from(index).unwrap_or(u32::MAX));
    let range = item.range();
    let mut map = ItemSourceMap {
      range,
      ..ItemSourceMap::default()
    };
    let lowered = match &item {
      AnyTogiItem::TogiFnDeclaration(decl) =>
        lower_fn_header(decl, id, &mut types, &mut diagnostics, &mut map),
      AnyTogiItem::TogiStructDeclaration(decl) =>
        lower_struct_header(decl, id, &mut types, &mut diagnostics, &mut map),
      AnyTogiItem::TogiEnumDeclaration(decl) =>
        lower_enum_header(decl, id, &mut types, &mut diagnostics, &mut map),
      AnyTogiItem::TogiTypeAliasDeclaration(decl) =>
        lower_alias_header(decl, id, &mut types, &mut diagnostics, &mut map),
      AnyTogiItem::TogiImportDeclaration(decl) =>
        lower_import(decl, id, &mut diagnostics, &mut map),
      AnyTogiItem::TogiExportNamedDeclaration(decl) =>
        lower_export_named(decl, id, &mut diagnostics, &mut map),
      AnyTogiItem::TogiExportAllDeclaration(decl) =>
        lower_export_all(decl, id, &mut diagnostics, &mut map),
      AnyTogiItem::TogiExportDefaultDeclaration(decl) =>
        lower_export_default(decl, id, &mut diagnostics, &mut map),
      AnyTogiItem::TogiLetStatement(_)
      | AnyTogiItem::TogiForStatement(_)
      | AnyTogiItem::TogiWhileStatement(_)
      | AnyTogiItem::TogiReturnStatement(_)
      | AnyTogiItem::TogiBreakStatement(_)
      | AnyTogiItem::TogiContinueStatement(_)
      | AnyTogiItem::TogiAssignmentStatement(_)
      | AnyTogiItem::TogiExpressionStatement(_) => Item::TopLevel(TopLevelItem { id }),
      AnyTogiItem::TogiBogusItem(_) => Item::Unsupported(UnsupportedItem {
        id,
        kind: "bogus items".to_owned(),
      }),
      other => {
        let kind = item_label(other);
        diagnostics.push(Diagnostic::unsupported(
          format!("not supported yet: {kind}"),
          range,
        ));
        Item::Unsupported(UnsupportedItem {
          id,
          kind: kind.to_owned(),
        })
      },
    };
    items.push(lowered);
    item_maps.push(map);
  }
  diagnostics.extend(types.diagnostics);
  ModuleItemTreeWithSourceMap {
    tree: ModuleItemTree {
      items,
      types: types.types,
    },
    source_map: ModuleItemTreeSourceMap {
      diagnostics,
      items: item_maps,
      type_ranges: types.ranges,
    },
  }
}

/// The position-free projecton of [`module_item_tree_with_source_map`]:
/// this query re-executes when the source map moves, but its result is
/// unchanged by a text-only edit, so salsa backdates its consumers.
#[salsa::tracked(returns(clone))]
pub fn module_item_tree(db: &dyn Db, file: SourceFile) -> ModuleItemTree {
  module_item_tree_with_source_map(db, file).tree
}

/// Which namespace(s) an exported name carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ExportKind {
  Value,
  Type,
}

impl ExportKind {
  fn add_to(self, exports: &mut ModuleExports, name: &str) {
    if !exports.names.iter().any(|existing| existing == name) {
      exports.names.push(name.to_owned());
    }
    let list = match self {
      Self::Value => &mut exports.value_names,
      Self::Type => &mut exports.type_names,
    };
    if !list.iter().any(|existing| existing == name) {
      list.push(name.to_owned());
    }
  }

  fn of(exports: &ModuleExports, name: &str) -> Option<Self> {
    // A name cannot be both here: `value_names` and `type_names` are
    // disjoint by construction (type declarations export no JS value).
    if exports.value_names.iter().any(|n| n == name) {
      Some(Self::Value)
    } else if exports.type_names.iter().any(|n| n == name) {
      Some(Self::Type)
    } else {
      None
    }
  }
}

/// Every module reachable from `file` through re-export edges, in
/// breadth-first (source) order, `file` first.
fn reexport_reachable(db: &dyn Db, package: Package, file: SourceFile) -> Vec<SourceFile> {
  let mut modules: Vec<SourceFile> = vec![file];
  let mut seen: BTreeSet<String> = BTreeSet::from([file.path(db).to_owned()]);
  let mut index = 0;
  while index < modules.len() {
    let current = modules[index];
    index += 1;
    let tree = module_item_tree(db, current);
    let from_path = current.path(db);
    for item in &tree.items {
      let source = match item {
        Item::ExportNamed(item) => item.source.as_deref(),
        Item::ExportAll(item) => item.source.as_deref(),
        _ => None,
      };
      let Some(source) = source else {
        continue;
      };
      let Some(target_path) = crate::resolve_togi_specifier(from_path, source) else {
        continue;
      };
      if seen.insert(target_path.clone())
        && let Some(target) = togi_db::package_file(db, package, target_path)
      {
        modules.push(target);
      }
    }
  }
  modules
}

/// The names a module exports, expanded through its re-exports.
///
/// Expansion is an iterative fixpoint over the modules reachable through
/// re-export edges (never a recursive `module_exports` call, so an import
/// cycle cannot become a salsa query cycle; cycles are diagnosed by
/// module resolution instead). It reads only position-free item trees, so
/// editing a function body in an exporter — or in this module — leaves
/// the result equal and salsa backdates every importer.
#[salsa::tracked(returns(clone))]
pub fn module_exports(db: &dyn Db, package: Package, file: SourceFile) -> ModuleExports {
  let modules = reexport_reachable(db, package, file);
  let trees: Vec<ModuleItemTree> = modules.iter().map(|m| module_item_tree(db, *m)).collect();
  // Per-module expansion tables, built by fixpoint: a re-export may name
  // a module later in `modules`, and `export *` chains may be long.
  let mut tables: Vec<ModuleExports> = modules.iter().map(|_| ModuleExports::default()).collect();
  let mut changed = true;
  while changed {
    changed = false;
    for (position, tree) in trees.iter().enumerate() {
      let from_path = modules[position].path(db);
      let mut next = tables[position].clone();
      let add = |exports: &mut ModuleExports, kind: ExportKind, name: &str, changed: &mut bool| {
        let before = exports.names.len() + exports.value_names.len() + exports.type_names.len();
        kind.add_to(exports, name);
        let after = exports.names.len() + exports.value_names.len() + exports.type_names.len();
        *changed |= before != after;
      };
      for item in &tree.items {
        match item {
          Item::Function(item) if item.exported =>
            add(&mut next, ExportKind::Value, &item.name, &mut changed),
          Item::Struct(item) if item.exported =>
            add(&mut next, ExportKind::Type, &item.name, &mut changed),
          Item::Enum(item) if item.exported =>
            add(&mut next, ExportKind::Type, &item.name, &mut changed),
          Item::TypeAlias(item) if item.exported => {
            add(&mut next, ExportKind::Type, &item.name, &mut changed);
          },
          Item::ExportDefault(_) => add(&mut next, ExportKind::Value, "default", &mut changed),
          Item::ExportNamed(item) => match &item.source {
            None =>
              for specifier in &item.specifiers {
                let kind = local_export_kind(tree, &specifier.name);
                add(&mut next, kind, specifier.exported(), &mut changed);
              },
            Some(source) => {
              let target_exports =
                reexport_target_exports(db, package, &modules, &tables, from_path, source);
              for specifier in &item.specifiers {
                let kind = target_exports
                  .as_ref()
                  .and_then(|exports| ExportKind::of(exports, &specifier.name))
                  .unwrap_or(ExportKind::Value);
                add(&mut next, kind, specifier.exported(), &mut changed);
              }
              if target_exports.is_none_or(|exports| exports.has_unknown_star) {
                next.has_unknown_star = true;
              }
            },
          },
          Item::ExportAll(item) => {
            if let Some(name) = &item.name {
              add(&mut next, ExportKind::Value, name, &mut changed);
              continue;
            }
            let Some(source) = &item.source else {
              next.has_unknown_star = true;
              continue;
            };
            match reexport_target_exports(db, package, &modules, &tables, from_path, source) {
              Some(exports) => {
                for name in &exports.names {
                  // `export *` never re-exports the default (JS rule).
                  if name == "default" {
                    continue;
                  }
                  if let Some(kind) = ExportKind::of(&exports, name) {
                    add(&mut next, kind, name, &mut changed);
                  }
                }
                if exports.has_unknown_star {
                  next.has_unknown_star = true;
                }
              },
              None => {
                // A bare/`node:` target, or a `.tg` file missing from
                // the package: its names cannot be listed here.
                next.has_unknown_star = true;
              },
            }
          },
          _ => {},
        }
      }
      if next != tables[position] {
        changed = true;
        tables[position] = next;
      }
    }
    // One pass may only have learned its targets' tables; loop until a
    // full pass adds nothing (bounded by the finite name set).
  }
  tables.into_iter().next().unwrap_or_default()
}

/// The expansion table of the module a re-export in the module at
/// `from_path` names: the fixpoint table when the target is a package
/// module already being expanded, `None` for a non-togi specifier or a
/// `.tg` file the package does not contain.
fn reexport_target_exports(
  db: &dyn Db,
  package: Package,
  modules: &[SourceFile],
  tables: &[ModuleExports],
  from_path: &str,
  source: &str,
) -> Option<ModuleExports> {
  let target_path = crate::resolve_togi_specifier(from_path, source)?;
  let position = modules
    .iter()
    .position(|module| module.path(db) == target_path.as_str())?;
  let _ = package;
  Some(tables[position].clone())
}

/// The kind of a locally exported name: declarations decide (a `fn` or a
/// top-level `let` is a value, a type declaration a type); anything else
/// (an imported name re-exported locally, or an unknown name, which
/// resolution reports elsewhere) is treated as a value.
fn local_export_kind(tree: &ModuleItemTree, name: &str) -> ExportKind {
  for item in &tree.items {
    let is_type_decl = match item {
      Item::Struct(item) => item.name == name,
      Item::Enum(item) => item.name == name,
      Item::TypeAlias(item) => item.name == name,
      Item::Function(item) if item.name == name => return ExportKind::Value,
      _ => false,
    };
    if is_type_decl {
      return ExportKind::Type;
    }
  }
  ExportKind::Value
}

/// The links a module declares to other modules, for cycle detection:
/// every relative `.tg` target named by an import or a re-export, with
/// the item that names it (for the diagnostic range).
pub fn module_links(
  db: &dyn Db,
  package: Package,
  file: SourceFile,
) -> Vec<(String, SourceFile, ItemId)> {
  let tree = module_item_tree(db, file);
  let from_path = file.path(db);
  let mut links = Vec::new();
  for item in &tree.items {
    let source = match item {
      Item::Import(item) => item.source.as_deref(),
      Item::ExportNamed(item) => item.source.as_deref(),
      Item::ExportAll(item) => item.source.as_deref(),
      _ => None,
    };
    let Some(source) = source else {
      continue;
    };
    let Some(target_path) = crate::resolve_togi_specifier(from_path, source) else {
      continue;
    };
    if let Some(target) = togi_db::package_file(db, package, target_path.clone()) {
      links.push((target_path, target, item.id()));
    }
  }
  links
}

/// Lowers one item's body with its source map: a function body for `fn`
/// items, a single statement for top-level items, and an empty body for
/// unsupported items.
#[salsa::tracked(returns(clone))]
pub fn function_body_with_source_map(
  db: &dyn Db,
  file: SourceFile,
  item: ItemId,
) -> BodyWithSourceMap {
  let tree = module_item_tree(db, file);
  let Some(item) = item.get(&tree) else {
    return BodyWithSourceMap {
      body: Body::empty(Vec::new()),
      source_map: BodySourceMap::default(),
    };
  };
  let parsed = togi_db::parse(db, file);
  let cst_items = parsed
    .module()
    .map_or_else(Vec::new, |module| collect_items(&module));
  let Some(cst_item) = cst_items.get(item.id().index()) else {
    return BodyWithSourceMap {
      body: Body::empty(Vec::new()),
      source_map: BodySourceMap::default(),
    };
  };
  let mut builder = BodyBuilder {
    decls: ModuleDecls::from_tree(&tree),
    ..BodyBuilder::default()
  };
  match (item, cst_item) {
    (Item::Function(_), AnyTogiItem::TogiFnDeclaration(decl)) => {
      builder.fn_depth = 1;
      let signature = builder.lower_fn_signature(decl);
      let (statements, tail) = lower_fn_body(&mut builder, decl);
      builder.finish(signature, statements, tail)
    },
    (Item::TopLevel(_), AnyTogiItem::TogiLetStatement(stmt)) => {
      let statement = builder.lower_let(stmt);
      builder.finish(Signature::default(), vec![statement], None)
    },
    (Item::TopLevel(_), AnyTogiItem::TogiAssignmentStatement(stmt)) => {
      let statement =
        builder.lower_statement(&AnyTogiStatement::TogiAssignmentStatement(stmt.clone()));
      builder.finish(Signature::default(), vec![statement], None)
    },
    (Item::TopLevel(_), AnyTogiItem::TogiExpressionStatement(stmt)) => {
      let statement =
        builder.lower_statement(&AnyTogiStatement::TogiExpressionStatement(stmt.clone()));
      builder.finish(Signature::default(), vec![statement], None)
    },
    (Item::TopLevel(_), AnyTogiItem::TogiForStatement(stmt)) => {
      let statement = builder.lower_statement(&AnyTogiStatement::TogiForStatement(stmt.clone()));
      builder.finish(Signature::default(), vec![statement], None)
    },
    (Item::TopLevel(_), AnyTogiItem::TogiWhileStatement(stmt)) => {
      let statement = builder.lower_statement(&AnyTogiStatement::TogiWhileStatement(stmt.clone()));
      builder.finish(Signature::default(), vec![statement], None)
    },
    (Item::TopLevel(_), AnyTogiItem::TogiReturnStatement(stmt)) => {
      let statement = builder.lower_statement(&AnyTogiStatement::TogiReturnStatement(stmt.clone()));
      builder.finish(Signature::default(), vec![statement], None)
    },
    (Item::TopLevel(_), AnyTogiItem::TogiBreakStatement(stmt)) => {
      let statement = builder.lower_statement(&AnyTogiStatement::TogiBreakStatement(stmt.clone()));
      builder.finish(Signature::default(), vec![statement], None)
    },
    (Item::TopLevel(_), AnyTogiItem::TogiContinueStatement(stmt)) => {
      let statement =
        builder.lower_statement(&AnyTogiStatement::TogiContinueStatement(stmt.clone()));
      builder.finish(Signature::default(), vec![statement], None)
    },
    (Item::ExportDefault(_), AnyTogiItem::TogiExportDefaultDeclaration(decl)) => {
      let tail = decl.expression().ok().map(|expr| builder.lower_expr(&expr));
      builder.finish(Signature::default(), Vec::new(), tail)
    },
    _ => BodyWithSourceMap {
      body: Body::empty(Vec::new()),
      source_map: BodySourceMap::default(),
    },
  }
}

/// The position-free projection of [`function_body_with_source_map`].
#[salsa::tracked(returns(clone))]
pub fn function_body(db: &dyn Db, file: SourceFile, item: ItemId) -> Body {
  function_body_with_source_map(db, file, item).body
}

/// Every diagnostic for a file, from every stage, in source order: syntax
/// errors, lowering, module-level resolution and per-body resolution. The
/// sort is stable, so diagnostics at the same range keep stage order.
#[salsa::tracked(returns(clone))]
pub fn module_diagnostics(db: &dyn Db, package: Package, file: SourceFile) -> Vec<Diagnostic> {
  let mut diagnostics = Vec::new();
  if file.kind(db) == FileKind::Tgx {
    diagnostics.push(Diagnostic::unsupported(
      "not supported yet: .tgx (JSX) files",
      TextRange::empty(TextSize::from(0)),
    ));
  }
  let parsed = togi_db::parse(db, file);
  diagnostics.extend(parsed.diagnostics().iter().cloned());
  let tree_with = module_item_tree_with_source_map(db, file);
  diagnostics.extend(tree_with.source_map.diagnostics.iter().cloned());
  diagnostics.extend(crate::resolution::resolve_module(db, package, file).diagnostics);
  for item in &tree_with.tree.items {
    diagnostics.extend(
      function_body_with_source_map(db, file, item.id())
        .source_map
        .diagnostics,
    );
    diagnostics.extend(crate::resolution::resolve_body(db, file, item.id()).diagnostics);
  }
  diagnostics.sort_by_key(|diagnostic| {
    diagnostic
      .range()
      .map_or(0, |range| u32::from(range.start()))
  });
  diagnostics
}

fn collect_items(module: &TogiModule) -> Vec<AnyTogiItem> {
  let list = module.items();
  let mut items = Vec::new();
  for item in &list {
    items.push(item);
  }
  items
}

/// A `fn` signature lowered into an arena: plain data plus the parallel
/// name ranges for the source map.
#[derive(Default)]
struct Signature {
  params: Vec<Param>,
  param_ranges: Vec<TextRange>,
  generic_params: Vec<String>,
  generic_ranges: Vec<TextRange>,
  return_type: Option<TypeId>,
}

fn lower_fn_header(
  decl: &togi_syntax::TogiFnDeclaration,
  id: ItemId,
  types: &mut TypeBuilder,
  diagnostics: &mut Vec<Diagnostic>,
  map: &mut ItemSourceMap,
) -> Item {
  map.name = decl.name().ok().map(|name| name.range());
  if let Some(receiver) = decl.receiver() {
    diagnostics.push(Diagnostic::unsupported(
      "not supported yet: method declarations (fn Type::name)",
      receiver.range(),
    ));
    return Item::Unsupported(UnsupportedItem {
      id,
      kind: "method declarations".to_owned(),
    });
  }
  if let Some(attributes) = decl.attributes() {
    diagnostics.push(Diagnostic::unsupported(
      "not supported yet: attributes",
      attributes.range(),
    ));
  }
  if let Some(effects) = decl.effects() {
    diagnostics.push(Diagnostic::unsupported(
      "not supported yet: effect rows (with …)",
      effects.range(),
    ));
  }
  if let Some(contracts) = decl.contracts() {
    diagnostics.push(Diagnostic::unsupported(
      "not supported yet: contracts (requires/ensures)",
      contracts.range(),
    ));
  }
  let Some(name_node) = decl.name().ok() else {
    return Item::Unsupported(UnsupportedItem {
      id,
      kind: "bogus items".to_owned(),
    });
  };
  let signature = lower_signature_parts(
    decl.parameters().ok(),
    decl.return_type(),
    decl.type_parameters(),
    types,
  );
  map.params = signature.param_ranges;
  map.generic_params = signature.generic_ranges;
  Item::Function(FnItem {
    id,
    name: name_text(&name_node),
    params: signature.params,
    exported: decl.export_token().is_some(),
    return_type: signature.return_type,
    generic_params: signature.generic_params,
  })
}

fn lower_struct_header(
  decl: &togi_syntax::TogiStructDeclaration,
  id: ItemId,
  types: &mut TypeBuilder,
  diagnostics: &mut Vec<Diagnostic>,
  map: &mut ItemSourceMap,
) -> Item {
  map.name = decl.name().ok().map(|name| name.range());
  if let Some(attributes) = decl.attributes() {
    diagnostics.push(Diagnostic::unsupported(
      "not supported yet: attributes",
      attributes.range(),
    ));
  }
  let Ok(name_node) = decl.name() else {
    return Item::Unsupported(UnsupportedItem {
      id,
      kind: "bogus items".to_owned(),
    });
  };
  let (generic_params, generic_ranges) = lower_generic_params(decl.type_parameters());
  map.generic_params = generic_ranges;
  let (fields, field_ranges) = lower_opt_fields(decl.fields(), types);
  map.field_ranges = vec![field_ranges];
  Item::Struct(StructItem {
    id,
    name: name_text(&name_node),
    exported: decl.export_token().is_some(),
    generic_params,
    fields,
  })
}

fn lower_enum_header(
  decl: &togi_syntax::TogiEnumDeclaration,
  id: ItemId,
  types: &mut TypeBuilder,
  diagnostics: &mut Vec<Diagnostic>,
  map: &mut ItemSourceMap,
) -> Item {
  map.name = decl.name().ok().map(|name| name.range());
  // `#[tag('kind')]` (ADR-0020) is supported on enums; every other
  // attribute keeps the unsupported diagnostic.
  let mut tag = "type".to_owned();
  if let Some(attributes) = decl.attributes() {
    let (found, others) = extract_tag(&attributes);
    if others {
      diagnostics.push(Diagnostic::unsupported(
        "not supported yet: attributes",
        attributes.range(),
      ));
    }
    if let Some((value, range)) = found {
      tag = value;
      map.tag = Some(range);
    }
  }
  let Ok(name_node) = decl.name() else {
    return Item::Unsupported(UnsupportedItem {
      id,
      kind: "bogus items".to_owned(),
    });
  };
  let (generic_params, generic_ranges) = lower_generic_params(decl.type_parameters());
  map.generic_params = generic_ranges;
  let mut variants = Vec::new();
  let mut field_ranges = Vec::new();
  let list = decl.variants();
  for variant in &list {
    let Ok(variant) = variant else {
      continue;
    };
    if let Some(attributes) = variant.attributes() {
      diagnostics.push(Diagnostic::unsupported(
        "not supported yet: attributes",
        attributes.range(),
      ));
    }
    let name = variant
      .name()
      .ok()
      .map_or_else(String::new, |name| name_text(&name));
    let (fields, ranges) = variant.fields().map_or_else(
      || (Vec::new(), Vec::new()),
      |fields| lower_fields(&fields.fields(), types),
    );
    field_ranges.push(ranges);
    variants.push(EnumVariant { name, fields });
  }
  map.field_ranges = field_ranges;
  Item::Enum(EnumItem {
    id,
    name: name_text(&name_node),
    exported: decl.export_token().is_some(),
    generic_params,
    tag,
    variants,
  })
}

fn lower_alias_header(
  decl: &togi_syntax::TogiTypeAliasDeclaration,
  id: ItemId,
  types: &mut TypeBuilder,
  diagnostics: &mut Vec<Diagnostic>,
  map: &mut ItemSourceMap,
) -> Item {
  map.name = decl.name().ok().map(|name| name.range());
  if let Some(attributes) = decl.attributes() {
    diagnostics.push(Diagnostic::unsupported(
      "not supported yet: attributes",
      attributes.range(),
    ));
  }
  let Ok(name_node) = decl.name() else {
    return Item::Unsupported(UnsupportedItem {
      id,
      kind: "bogus items".to_owned(),
    });
  };
  let Ok(ty_node) = decl.ty() else {
    return Item::Unsupported(UnsupportedItem {
      id,
      kind: "bogus items".to_owned(),
    });
  };
  let (generic_params, generic_ranges) = lower_generic_params(decl.type_parameters());
  map.generic_params = generic_ranges;
  let ty = types.lower_type(&ty_node);
  Item::TypeAlias(TypeAliasItem {
    id,
    name: name_text(&name_node),
    exported: decl.export_token().is_some(),
    generic_params,
    ty,
  })
}

/// The decoded source of a module source clause, recording the string
/// token's range in `map` for linking diagnostics.
fn module_source(
  clause: Option<togi_syntax::TogiModuleSourceClause>,
  map: &mut ItemSourceMap,
) -> Option<String> {
  let literal = clause?.source().ok()?;
  let token = literal.value_token().ok()?;
  map.source = Some(literal.range());
  Some(decode_string_literal(token.text_trimmed()))
}

fn lower_import(
  decl: &togi_syntax::TogiImportDeclaration,
  id: ItemId,
  _diagnostics: &mut Vec<Diagnostic>,
  map: &mut ItemSourceMap,
) -> Item {
  let mut bindings = Vec::new();
  let mut ranges = Vec::new();
  if let Some(default) = decl.default_specifier()
    && let Ok(name) = default.name()
  {
    ranges.push(name.range());
    bindings.push(ImportBinding {
      imported: "default".to_owned(),
      local: name_text(&name),
      kind: ImportBindingKind::Default,
    });
  }
  match decl.specifiers() {
    Some(AnyTogiImportSpecifiers::TogiNamespaceSpecifier(namespace)) => {
      if let Ok(name) = namespace.name() {
        ranges.push(name.range());
        bindings.push(ImportBinding {
          imported: "*".to_owned(),
          local: name_text(&name),
          kind: ImportBindingKind::Namespace,
        });
      }
    },
    Some(AnyTogiImportSpecifiers::TogiNamedImports(named)) => {
      let list = named.specifiers();
      for specifier in &list {
        let Ok(specifier) = specifier else {
          continue;
        };
        let Ok(imported) = specifier.name() else {
          continue;
        };
        let local = specifier.alias().unwrap_or_else(|| imported.clone());
        ranges.push(local.range());
        bindings.push(ImportBinding {
          imported: name_text(&imported),
          local: name_text(&local),
          kind: ImportBindingKind::Named,
        });
      }
    },
    None => {},
  }
  map.imports = ranges;
  let source = module_source(decl.source_clause(), map);
  Item::Import(ImportItem {
    id,
    bindings,
    source,
  })
}

fn lower_export_named(
  decl: &togi_syntax::TogiExportNamedDeclaration,
  id: ItemId,
  diagnostics: &mut Vec<Diagnostic>,
  map: &mut ItemSourceMap,
) -> Item {
  if let Some(attributes) = decl.attributes() {
    diagnostics.push(Diagnostic::unsupported(
      "not supported yet: attributes",
      attributes.range(),
    ));
  }
  let mut specifiers = Vec::new();
  let mut ranges = Vec::new();
  let list = decl.specifiers();
  for specifier in &list {
    let Ok(specifier) = specifier else {
      continue;
    };
    let Ok(name) = specifier.name() else {
      continue;
    };
    ranges.push(name.range());
    specifiers.push(ExportSpecifierItem {
      name: name_text(&name),
      alias: specifier.alias().map(|alias| name_text(&alias)),
    });
  }
  map.specifiers = ranges;
  let source = module_source(decl.source_clause(), map);
  Item::ExportNamed(ExportNamedItem {
    id,
    specifiers,
    source,
  })
}

fn lower_export_all(
  decl: &togi_syntax::TogiExportAllDeclaration,
  id: ItemId,
  diagnostics: &mut Vec<Diagnostic>,
  map: &mut ItemSourceMap,
) -> Item {
  if let Some(attributes) = decl.attributes() {
    diagnostics.push(Diagnostic::unsupported(
      "not supported yet: attributes",
      attributes.range(),
    ));
  }
  let name = decl.name().map(|name| name_text(&name));
  let source = module_source(decl.source_clause(), map);
  Item::ExportAll(ExportAllItem { id, name, source })
}

fn lower_export_default(
  decl: &togi_syntax::TogiExportDefaultDeclaration,
  id: ItemId,
  diagnostics: &mut Vec<Diagnostic>,
  _map: &mut ItemSourceMap,
) -> Item {
  if let Some(attributes) = decl.attributes() {
    diagnostics.push(Diagnostic::unsupported(
      "not supported yet: attributes",
      attributes.range(),
    ));
  }
  Item::ExportDefault(ExportDefaultItem { id })
}

/// Lowers the parameter/return/generic parts of a signature into `types`.
/// Shared by the item tree (which reports type diagnostics) and bodies
/// (which re-lower quietly; see `BodyBuilder::lower_fn_signature`).
fn lower_signature_parts(
  parameters: Option<TogiParameters>,
  return_type: Option<togi_syntax::TogiReturnType>,
  type_parameters: Option<TogiTypeParameters>,
  types: &mut TypeBuilder,
) -> Signature {
  let (params, param_ranges) = parameters.map_or_else(
    || (Vec::new(), Vec::new()),
    |parameters| lower_params(&parameters, types),
  );
  let return_type = return_type
    .and_then(|ret| ret.ty().ok())
    .map(|ty| types.lower_type(&ty));
  let (generic_params, generic_ranges) = lower_generic_params(type_parameters);
  Signature {
    params,
    param_ranges,
    generic_params,
    generic_ranges,
    return_type,
  }
}

fn lower_params(
  parameters: &TogiParameters,
  types: &mut TypeBuilder,
) -> (Vec<Param>, Vec<TextRange>) {
  let list = parameters.items();
  let mut params = Vec::new();
  let mut ranges = Vec::new();
  for parameter in &list {
    if let Ok(parameter) = parameter {
      let name = parameter.name().ok();
      let ty = parameter
        .type_annotation()
        .and_then(|annotation| annotation.ty().ok())
        .map(|ty| types.lower_type(&ty));
      ranges.push(
        name
          .clone()
          .map_or_else(|| parameter.range(), |name| name.range()),
      );
      params.push(Param {
        name: name.map_or_else(|| "_".to_owned(), |name| name_text(&name)),
        mutable: false,
        ty,
      });
    } else {
      ranges.push(parameters.range());
      params.push(Param {
        name: "_".to_owned(),
        mutable: false,
        ty: None,
      });
    }
  }
  (params, ranges)
}

fn lower_generic_params(
  type_parameters: Option<TogiTypeParameters>,
) -> (Vec<String>, Vec<TextRange>) {
  let Some(type_parameters) = type_parameters else {
    return (Vec::new(), Vec::new());
  };
  let list = type_parameters.parameters();
  let mut names = Vec::new();
  let mut ranges = Vec::new();
  for parameter in &list {
    let Ok(parameter) = parameter else {
      continue;
    };
    let Ok(name) = parameter.name() else {
      continue;
    };
    ranges.push(name.range());
    names.push(name_text(&name));
  }
  (names, ranges)
}

fn lower_opt_fields(
  fields: Option<togi_syntax::TogiStructFields>,
  types: &mut TypeBuilder,
) -> (Vec<TypeField>, Vec<TextRange>) {
  fields.map_or_else(
    || (Vec::new(), Vec::new()),
    |fields| lower_fields(&fields.fields(), types),
  )
}

fn lower_fields(list: &TogiFieldList, types: &mut TypeBuilder) -> (Vec<TypeField>, Vec<TextRange>) {
  let mut fields = Vec::new();
  let mut ranges = Vec::new();
  for field in list {
    let Ok(field) = field else {
      continue;
    };
    let ty = match field.ty() {
      Ok(ty) => types.lower_type(&ty),
      Err(_) => types.push_unsupported("bogus types".to_owned(), field.range()),
    };
    ranges.push(
      field
        .name()
        .map_or_else(|| field.range(), |name| name.range()),
    );
    fields.push(TypeField {
      name: field.name().map(|name| name_text(&name)),
      ty,
    });
  }
  (fields, ranges)
}

fn name_text(name: &TogiName) -> String {
  name
    .value_token()
    .ok()
    .map_or_else(String::new, |token| token.text_trimmed().to_owned())
}

/// Extracts a `#[tag('…')]` attribute (ADR-0020) from an enum's
/// attributes: the tag value with its string token's range, and whether
/// any other attribute was present (those stay unsupported).
fn extract_tag(attributes: &TogiAttributes) -> (Option<(String, TextRange)>, bool) {
  let mut found = None;
  let mut others = false;
  let list = attributes.items();
  for attribute in &list {
    let attribute = attribute;
    let name = attribute
      .name()
      .ok()
      .map_or_else(String::new, |name| name_text(&name));
    if name != "tag" {
      others = true;
      continue;
    }
    if let Some(arguments) = attribute.arguments() {
      let items = arguments.items();
      for argument in &items {
        if let Ok(AnyTogiAttributeArgument::AnyTogiExpression(
          AnyTogiExpression::TogiStringLiteralExpression(literal),
        )) = argument
          && let Ok(token) = literal.value_token()
        {
          found = Some((decode_string_literal(token.text_trimmed()), literal.range()));
          break;
        }
      }
    }
    if found.is_none() {
      others = true;
    }
  }
  (found, others)
}

/// Accumulates one type arena plus its parallel ranges and diagnostics.
#[derive(Default)]
struct TypeBuilder {
  types: Vec<Type>,
  ranges: Vec<TextRange>,
  diagnostics: Vec<Diagnostic>,
}

impl TypeBuilder {
  fn push(&mut self, ty: Type, range: TextRange) -> TypeId {
    let id = TypeId(u32::try_from(self.types.len()).unwrap_or(u32::MAX));
    self.types.push(ty);
    self.ranges.push(range);
    id
  }

  fn push_unsupported(&mut self, message: String, range: TextRange) -> TypeId {
    self.push(Type::Unsupported { message }, range)
  }

  fn lower_type(&mut self, ty: &AnyTogiType) -> TypeId {
    let range = ty.range();
    match ty {
      AnyTogiType::TogiReferenceType(reference) => {
        let mut names = Vec::new();
        let mut first_range = None;
        let list = reference.names();
        for segment in &list {
          let Ok(name) = segment else {
            continue;
          };
          if first_range.is_none() {
            first_range = Some(name.range());
          }
          names.push(name_text(&name));
        }
        let mut args = Vec::new();
        if let Some(arguments) = reference.type_arguments() {
          let list = arguments.items();
          for argument in (&list).into_iter().flatten() {
            args.push(self.lower_type(&argument));
          }
        }
        self.push(
          Type::Reference { names, args },
          first_range.unwrap_or(range),
        )
      },
      AnyTogiType::TogiTupleType(tuple) => {
        let mut elements = Vec::new();
        let list = tuple.elements();
        for element in (&list).into_iter().flatten() {
          elements.push(self.lower_type(&element));
        }
        self.push(Type::Tuple(elements), range)
      },
      AnyTogiType::TogiRecordType(record) => {
        let (fields, _) = lower_fields(&record.fields(), self);
        self.push(Type::Record(fields), range)
      },
      AnyTogiType::TogiLiteralType(literal) => {
        let text = literal
          .value()
          .ok()
          .map_or_else(String::new, |token| token.text_trimmed().to_owned());
        self.push(Type::Literal(text), range)
      },
      AnyTogiType::TogiParenthesizedType(parenthesized) => match parenthesized.ty() {
        Ok(inner) => self.lower_type(&inner),
        Err(_) => self.push_unsupported("bogus types".to_owned(), range),
      },
      AnyTogiType::TogiFunctionType(function) => {
        if let Some(effects) = function.effects() {
          self.diagnostics.push(Diagnostic::unsupported(
            "not supported yet: effect rows in function types",
            effects.range(),
          ));
        }
        let mut params = Vec::new();
        if let Ok(parameters) = function.parameters() {
          let list = parameters.items();
          for parameter in (&list).into_iter().flatten() {
            params.push(self.lower_type(&parameter));
          }
        }
        let ret = function
          .return_type()
          .and_then(|ret| ret.ty().ok())
          .map(|ty| self.lower_type(&ty));
        self.push(Type::Function { params, ret }, range)
      },
      AnyTogiType::TogiUnionType(union) => {
        let mut types = Vec::new();
        let list = union.types();
        for element in (&list).into_iter().flatten() {
          types.push(self.lower_type(&element));
        }
        self.push(Type::Union(types), range)
      },
      AnyTogiType::TogiRefinementType(refinement) => {
        self.diagnostics.push(Diagnostic::unsupported(
          "not supported yet: refinement types",
          range,
        ));
        let inner = match refinement.ty() {
          Ok(ty) => self.lower_type(&ty),
          Err(_) => self.push_unsupported("bogus types".to_owned(), range),
        };
        self.push(Type::Refined(inner), range)
      },
      AnyTogiType::TogiBogusType(_) => self.push_unsupported("bogus types".to_owned(), range),
    }
  }
}

fn lower_fn_body(
  builder: &mut BodyBuilder,
  decl: &togi_syntax::TogiFnDeclaration,
) -> (Vec<Statement>, Option<ExprId>) {
  let Some(body) = decl.body().ok() else {
    return (Vec::new(), None);
  };
  match body {
    AnyTogiFunctionBody::TogiExpressionBody(expr_body) => {
      let tail = expr_body
        .expression()
        .ok()
        .map(|expr| builder.lower_expr(&expr));
      (Vec::new(), tail)
    },
    AnyTogiFunctionBody::TogiBlockExpression(block) => builder.lower_block(&block),
  }
}

/// The module's own `struct`/`enum` declarations plus the built-in
/// `Option`/`Result` targets, for resolving constructors and variant
/// patterns at lowering time (stopgap until types exist: lowering is
/// scope-blind, so a local binding named like a constructor is shadowed
/// by the constructor reading).
#[derive(Default)]
struct ModuleDecls {
  structs: Vec<StructItem>,
  enums: Vec<EnumItem>,
}

impl ModuleDecls {
  fn from_tree(tree: &ModuleItemTree) -> Self {
    let mut decls = Self::default();
    for item in &tree.items {
      match item {
        Item::Struct(item) => decls.structs.push(item.clone()),
        Item::Enum(item) => decls.enums.push(item.clone()),
        _ => {},
      }
    }
    decls
  }

  fn struct_target(&self, name: &str) -> Option<ConstructorTarget> {
    self
      .structs
      .iter()
      .find(|item| item.name == name)
      .map(|item| ConstructorTarget {
        kind: ConstructorKind::Struct,
        enum_name: String::new(),
        name: item.name.clone(),
        tag: String::new(),
        fields: item.fields.iter().map(|field| field.name.clone()).collect(),
      })
  }

  /// Every constructor a bare `name` could denote: each local enum
  /// variant of that name (declaration order), then the built-in
  /// `Option`/`Result` variants. More than one is ambiguous.
  fn variant_candidates(&self, name: &str) -> Vec<ConstructorTarget> {
    let mut candidates = Vec::new();
    for item in &self.enums {
      for variant in &item.variants {
        if variant.name == name {
          candidates.push(ConstructorTarget {
            kind: ConstructorKind::Variant,
            enum_name: item.name.clone(),
            name: variant.name.clone(),
            tag: item.tag.clone(),
            fields: variant
              .fields
              .iter()
              .map(|field| field.name.clone())
              .collect(),
          });
        }
      }
    }
    candidates.extend(builtin_variant(name));
    candidates
  }

  /// Resolves `Type::Item` to a constructor, if it names a local enum
  /// variant or a built-in `Option`/`Result` variant.
  fn qualified_target(&self, ty: &str, item: &str) -> Option<ConstructorTarget> {
    match ty {
      "Option" => builtin_variant(item)
        .filter(|target| matches!(target.kind, ConstructorKind::Some | ConstructorKind::None)),
      "Result" => builtin_variant(item)
        .filter(|target| matches!(target.kind, ConstructorKind::Ok | ConstructorKind::Err)),
      _ => self
        .enums
        .iter()
        .find(|enum_item| enum_item.name == ty)
        .and_then(|enum_item| {
          enum_item
            .variants
            .iter()
            .find(|variant| variant.name == item)
            .map(|variant| ConstructorTarget {
              kind: ConstructorKind::Variant,
              enum_name: enum_item.name.clone(),
              name: variant.name.clone(),
              tag: enum_item.tag.clone(),
              fields: variant
                .fields
                .iter()
                .map(|field| field.name.clone())
                .collect(),
            })
        }),
    }
  }
}

/// The built-in `Option`/`Result` variants (ADR-0015), resolvable
/// without an import.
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

#[derive(Default)]
struct BodyBuilder {
  decls: ModuleDecls,
  /// `fn`/closure nesting depth: `?` and `return` are only valid inside
  /// a function body.
  fn_depth: usize,
  /// Loop nesting depth within the innermost closure: `break` and
  /// `continue` are only valid inside a loop in the same closure.
  loop_depth: usize,
  exprs: Vec<Expr>,
  expr_ranges: Vec<TextRange>,
  closure_param_ranges: Vec<Vec<TextRange>>,
  patterns: Vec<Pattern>,
  pattern_ranges: Vec<TextRange>,
  types: TypeBuilder,
  diagnostics: Vec<Diagnostic>,
}

impl BodyBuilder {
  fn finish(
    mut self,
    signature: Signature,
    statements: Vec<Statement>,
    tail: Option<ExprId>,
  ) -> BodyWithSourceMap {
    let mut diagnostics = std::mem::take(&mut self.diagnostics);
    diagnostics.extend(std::mem::take(&mut self.types.diagnostics));
    BodyWithSourceMap {
      body: Body {
        params: signature.params,
        generic_params: signature.generic_params,
        return_type: signature.return_type,
        statements,
        tail,
        exprs: self.exprs,
        patterns: self.patterns,
        types: self.types.types,
      },
      source_map: BodySourceMap {
        diagnostics,
        expr_ranges: self.expr_ranges,
        pattern_ranges: self.pattern_ranges,
        type_ranges: self.types.ranges,
        param_ranges: signature.param_ranges,
        generic_param_ranges: signature.generic_ranges,
        closure_param_ranges: self.closure_param_ranges,
      },
    }
  }

  /// Lowers a `fn` signature into this body's arena, quietly: the item
  /// tree already reported any diagnostics for the same CST types, and
  /// module resolution checks them there, so re-reporting here would
  /// duplicate every diagnostic.
  fn lower_fn_signature(&mut self, decl: &togi_syntax::TogiFnDeclaration) -> Signature {
    let diagnostic_count = self.types.diagnostics.len();
    let signature = lower_signature_parts(
      decl.parameters().ok(),
      decl.return_type(),
      decl.type_parameters(),
      &mut self.types,
    );
    self.types.diagnostics.truncate(diagnostic_count);
    signature
  }

  fn push_expr(&mut self, expr: Expr, range: TextRange) -> ExprId {
    let id = ExprId(u32::try_from(self.exprs.len()).unwrap_or(u32::MAX));
    self.exprs.push(expr);
    self.expr_ranges.push(range);
    self.closure_param_ranges.push(Vec::new());
    id
  }

  fn push_pattern(&mut self, pattern: Pattern, range: TextRange) -> PatternId {
    let id = PatternId(u32::try_from(self.patterns.len()).unwrap_or(u32::MAX));
    self.patterns.push(pattern);
    self.pattern_ranges.push(range);
    id
  }

  /// An unsupported expression, with a diagnostic unless `quiet` (the syntax
  /// error for this node was already reported by the parser).
  fn unsupported_expr(&mut self, message: String, range: TextRange, quiet: bool) -> ExprId {
    if !quiet {
      self
        .diagnostics
        .push(Diagnostic::unsupported(message.clone(), range));
    }
    self.push_expr(Expr::Unsupported { message }, range)
  }

  /// Reports a bare variant name that several enums in scope provide
  /// (`togi/ambiguous-variant`) with a qualify-it fix naming the first
  /// candidate. The caller lowers to that first candidate; emission is
  /// blocked by the diagnostic either way.
  fn ambiguous_variant(&mut self, name: &str, range: TextRange, candidates: &[ConstructorTarget]) {
    if candidates.len() < 2 {
      return;
    }
    let qualified = |target: &ConstructorTarget| {
      if target.enum_name.is_empty() {
        match target.kind {
          ConstructorKind::Some | ConstructorKind::None => {
            format!("Option::{}", target.name)
          },
          _ => format!("Result::{}", target.name),
        }
      } else {
        format!("{}::{}", target.enum_name, target.name)
      }
    };
    let listing = candidates
      .iter()
      .map(qualified)
      .collect::<Vec<_>>()
      .join(", ");
    let first = qualified(&candidates[0]);
    self.diagnostics.push(
      Diagnostic::new(
        AMBIGUOUS_VARIANT_CODE,
        format!(
          "ambiguous variant `{name}`: it belongs to several enums in scope ({listing}); qualify it"
        ),
        range,
      )
      .with_fix(Fix {
        message: format!("qualify the variant as `{first}`"),
        edits: vec![TextEdit {
          range,
          replacement: first,
        }],
      }),
    );
  }

  /// Lowers a required sub-expression (quietly unsupported when missing;
  /// the parser already reported the hole).
  fn lower_required_expr(&mut self, expr: Option<AnyTogiExpression>, range: TextRange) -> ExprId {
    match expr {
      Some(expr) => self.lower_expr(&expr),
      None => self.unsupported_expr("bogus expressions".to_owned(), range, true),
    }
  }

  fn lower_block(&mut self, block: &TogiBlockExpression) -> (Vec<Statement>, Option<ExprId>) {
    let list = block.statements();
    let mut statements: Vec<AnyTogiStatement> = Vec::new();
    for statement in &list {
      statements.push(statement);
    }
    // A block's last expression statement is its value, not a statement.
    let tail_expr = match statements.last() {
      Some(AnyTogiStatement::TogiExpressionStatement(stmt)) => stmt.expression().ok(),
      _ => None,
    };
    let body_count = if tail_expr.is_some() {
      statements.len() - 1
    } else {
      statements.len()
    };
    let mut lowered = Vec::new();
    for statement in &statements[.. body_count] {
      lowered.push(self.lower_statement(statement));
    }
    let tail = tail_expr.map(|expr| self.lower_expr(&expr));
    (lowered, tail)
  }

  fn lower_statement(&mut self, stmt: &AnyTogiStatement) -> Statement {
    match stmt {
      AnyTogiStatement::TogiLetStatement(stmt) => self.lower_let(stmt),
      AnyTogiStatement::TogiAssignmentStatement(stmt) => {
        let target = stmt.target().ok();
        let value = stmt.value().ok();
        let operator = stmt
          .operator()
          .ok()
          .and_then(|token| token.text_trimmed().strip_suffix('=').and_then(binary_op));
        match (target, value) {
          (Some(target), Some(value)) => {
            let target = self.lower_expr(&target);
            let value = self.lower_expr(&value);
            Statement::Assign {
              target,
              operator,
              value,
            }
          },
          // The parser already reported the missing part.
          _ => Statement::Unsupported {
            message: "bogus statements".to_owned(),
          },
        }
      },
      AnyTogiStatement::TogiExpressionStatement(stmt) => stmt.expression().ok().map_or_else(
        // The parser already reported the missing expression.
        || Statement::Unsupported {
          message: "bogus statements".to_owned(),
        },
        |expr| Statement::Expr(self.lower_expr(&expr)),
      ),
      AnyTogiStatement::TogiReturnStatement(stmt) => {
        self.check_in_function(stmt.range());
        Statement::Return(stmt.value().map(|expr| self.lower_expr(&expr)))
      },
      AnyTogiStatement::TogiBreakStatement(stmt) => {
        self.check_in_loop(stmt.range(), "break");
        Statement::Break
      },
      AnyTogiStatement::TogiContinueStatement(stmt) => {
        self.check_in_loop(stmt.range(), "continue");
        Statement::Continue
      },
      AnyTogiStatement::TogiForStatement(stmt) => {
        let pattern = match stmt.pattern().ok() {
          Some(pattern) => self.lower_pattern(&pattern),
          None => self.push_pattern(
            Pattern::Unsupported {
              message: "bogus patterns".to_owned(),
            },
            stmt.range(),
          ),
        };
        let iterable = match stmt.iterable().ok() {
          Some(iterable) => self.lower_for_iterable(&iterable),
          None => ForIterable::Expr(self.unsupported_expr(
            "bogus expressions".to_owned(),
            stmt.range(),
            true,
          )),
        };
        let body = self.lower_loop_body(stmt.body().ok(), stmt.range());
        Statement::For {
          pattern,
          iterable,
          body,
        }
      },
      AnyTogiStatement::TogiWhileStatement(stmt) => {
        let condition = match stmt.condition().ok() {
          Some(condition) => self.lower_condition(&condition),
          None => IfCondition::Expr(self.unsupported_expr(
            "bogus expressions".to_owned(),
            stmt.range(),
            true,
          )),
        };
        let body = self.lower_loop_body(stmt.body().ok(), stmt.range());
        Statement::While { condition, body }
      },
      other @ AnyTogiStatement::TogiBogusStatement(_) => {
        let label = statement_label(other);
        let range = other.range();
        let message = format!("not supported yet: {label}");
        if !matches!(other, AnyTogiStatement::TogiBogusStatement(_)) {
          self
            .diagnostics
            .push(Diagnostic::unsupported(message.clone(), range));
        }
        Statement::Unsupported { message }
      },
    }
  }

  /// A loop body, lowered with `loop_depth` raised so `break`/`continue`
  /// inside it check out.
  fn lower_loop_body(&mut self, block: Option<TogiBlockExpression>, range: TextRange) -> ExprId {
    self.loop_depth += 1;
    let body = match block {
      Some(block) => self.lower_block_expr(&block),
      None => self.unsupported_expr("bogus expressions".to_owned(), range, true),
    };
    self.loop_depth -= 1;
    body
  }

  /// `return` (like `?`) is only valid inside a function or closure.
  fn check_in_function(&mut self, range: TextRange) {
    if self.fn_depth == 0 {
      self.diagnostics.push(Diagnostic::unsupported(
        "not supported yet: `return` outside a function",
        range,
      ));
    }
  }

  /// `break`/`continue` are only valid inside a loop of the same closure.
  fn check_in_loop(&mut self, range: TextRange, keyword: &str) {
    if self.loop_depth == 0 {
      self.diagnostics.push(Diagnostic::unsupported(
        format!("not supported yet: `{keyword}` outside a loop"),
        range,
      ));
    }
  }

  fn lower_let(&mut self, stmt: &TogiLetStatement) -> Statement {
    let range = stmt.range();
    let pattern = match stmt.pattern().ok() {
      Some(pattern) => self.lower_pattern(&pattern),
      None => self.push_pattern(
        Pattern::Unsupported {
          message: "bogus patterns".to_owned(),
        },
        range,
      ),
    };
    let ty = stmt
      .type_annotation()
      .and_then(|annotation| annotation.ty().ok())
      .map(|ty| self.types.lower_type(&ty));
    let init = match stmt.initializer().ok() {
      Some(expr) => self.lower_expr(&expr),
      None => self.unsupported_expr("bogus expressions".to_owned(), range, true),
    };
    let else_block = stmt
      .else_clause()
      .and_then(|clause| clause.body().ok())
      .map(|block| {
        let block_range = block.range();
        let (statements, tail) = self.lower_block(&block);
        self.push_expr(Expr::Block { statements, tail }, block_range)
      });
    Statement::Let {
      pattern,
      init,
      ty,
      else_block,
    }
  }

  fn lower_pattern(&mut self, pattern: &AnyTogiPattern) -> PatternId {
    let range = pattern.range();
    match pattern {
      AnyTogiPattern::TogiIdentifierPattern(identifier) => {
        let name = identifier
          .name()
          .ok()
          .map_or_else(String::new, |name| name_text(&name));
        // A bare name that uniquely names an enum variant in scope is a
        // variant pattern, not a binding (stopgap until types give the
        // expected type, ADR-0023); `mut` always binds.
        if name != "_" && identifier.mut_token().is_none() && !name.is_empty() {
          let candidates = self.decls.variant_candidates(&name);
          if !candidates.is_empty() {
            if candidates.len() > 1 {
              self.ambiguous_variant(&name, range, &candidates);
            }
            let target = candidates.into_iter().next().expect("candidates exist");
            return self.push_pattern(
              Pattern::Variant(VariantPatternInfo {
                target,
                fields: Vec::new(),
              }),
              range,
            );
          }
        }
        let lowered = if name == "_" {
          Pattern::Wildcard
        } else {
          Pattern::Bind {
            name,
            mutable: identifier.mut_token().is_some(),
          }
        };
        self.push_pattern(lowered, range)
      },
      AnyTogiPattern::TogiVariantPattern(variant) => self.lower_variant_pattern(variant, range),
      AnyTogiPattern::TogiWildcardPattern(_) => self.push_pattern(Pattern::Wildcard, range),
      AnyTogiPattern::TogiRestPattern(_) => self.push_pattern(Pattern::Rest, range),
      AnyTogiPattern::TogiLiteralPattern(literal) => {
        let text = literal
          .value()
          .ok()
          .map_or_else(String::new, |token| token.text_trimmed().to_owned());
        let lowered = if text.starts_with('\'') || text.starts_with('"') {
          LiteralPattern::String(decode_string_literal(&text))
        } else if text == "true" || text == "false" {
          LiteralPattern::Bool(text == "true")
        } else if literal.minus_token().is_some() && !text.starts_with('-') {
          LiteralPattern::Number(format!("-{text}"))
        } else {
          LiteralPattern::Number(text)
        };
        self.push_pattern(Pattern::Literal(lowered), range)
      },
      AnyTogiPattern::TogiTuplePattern(tuple) => {
        let list = tuple.elements();
        let mut elements = Vec::new();
        for element in &list {
          match element {
            Ok(element) => elements.push(self.lower_pattern(&element)),
            Err(_) => elements.push(self.push_pattern(
              Pattern::Unsupported {
                message: "bogus patterns".to_owned(),
              },
              range,
            )),
          }
        }
        self.push_pattern(Pattern::Tuple(elements), range)
      },
      AnyTogiPattern::TogiRecordPattern(record) => self.lower_record_pattern(record, range),
      AnyTogiPattern::TogiBogusPattern(_) => self.push_pattern(
        Pattern::Unsupported {
          message: "bogus patterns".to_owned(),
        },
        range,
      ),
    }
  }

  fn lower_variant_fields(
    &mut self,
    target: &ConstructorTarget,
    variant: &togi_syntax::TogiVariantPattern,
    range: TextRange,
  ) -> Vec<VariantPatternField> {
    let mut assigned = vec![false; target.fields.len()];
    let mut fields = Vec::new();
    if let Some(arguments) = variant.arguments() {
      let list = arguments.fields();
      for field in &list {
        match field {
          Ok(AnyTogiVariantPatternField::TogiVariantPatternField(named)) => {
            let key_name = named
              .name()
              .ok()
              .map_or_else(String::new, |name| name_text(&name));
            let index = target
              .fields
              .iter()
              .position(|field_name| field_name.as_deref() == Some(key_name.as_str()));
            let sub = match named.pattern().ok() {
              Some(pattern) => self.lower_pattern(&pattern),
              None => self.push_pattern(
                Pattern::Unsupported {
                  message: "bogus patterns".to_owned(),
                },
                range,
              ),
            };
            if let Some(index) = index {
              assigned[index] = true;
            }
            fields.push(VariantPatternField {
              key: field_runtime_key(target, index, &key_name),
              pattern: sub,
            });
          },
          Ok(AnyTogiVariantPatternField::AnyTogiPattern(pattern)) => {
            if matches!(pattern, AnyTogiPattern::TogiRestPattern(_)) {
              continue;
            }
            let bind_name = match pattern {
              AnyTogiPattern::TogiIdentifierPattern(ref identifier)
                if identifier.mut_token().is_none() =>
                identifier
                  .name()
                  .ok()
                  .map(|name| name_text(&name))
                  .filter(|name| name != "_"),
              _ => None,
            };
            let index = bind_name
              .as_deref()
              .and_then(|name| {
                target
                  .fields
                  .iter()
                  .position(|field_name| field_name.as_deref() == Some(name))
              })
              .filter(|index| !assigned[*index])
              .or_else(|| assigned.iter().position(|done| !*done));
            let sub = self.lower_pattern(&pattern);
            if let Some(index) = index {
              assigned[index] = true;
            }
            let fallback = bind_name.unwrap_or_default();
            fields.push(VariantPatternField {
              key: field_runtime_key(target, index, &fallback),
              pattern: sub,
            });
          },
          Err(_) => {
            let sub = self.push_pattern(
              Pattern::Unsupported {
                message: "bogus patterns".to_owned(),
              },
              range,
            );
            fields.push(VariantPatternField {
              key: Some(String::new()),
              pattern: sub,
            });
          },
        }
      }
    }
    fields
  }

  fn lower_variant_pattern(
    &mut self,
    variant: &togi_syntax::TogiVariantPattern,
    range: TextRange,
  ) -> PatternId {
    let Some(segments) = path_segment_names(&variant.segments()) else {
      self.diagnostics.push(Diagnostic::unsupported(
        "not supported yet: self patterns".to_owned(),
        range,
      ));
      return self.push_pattern(
        Pattern::Unsupported {
          message: "not supported yet: self patterns".to_owned(),
        },
        range,
      );
    };
    if variant.arguments().is_none()
      && segments.len() == 2
      && segments[0] == "Number"
      && (segments[1] == "NaN" || segments[1] == "Infinity")
    {
      let constant = if segments[1] == "NaN" {
        NumberConstant::NaN
      } else {
        NumberConstant::Infinity
      };
      return self.push_pattern(Pattern::NumberConstant(constant), range);
    }
    let target = match segments.as_slice() {
      [name] =>
        if let Some(target) = self.decls.struct_target(name) {
          Some(target)
        } else {
          let candidates = self.decls.variant_candidates(name);
          match candidates.len() {
            0 => None,
            1 => candidates.into_iter().next(),
            _ => {
              self.ambiguous_variant(name, range, &candidates);
              candidates.into_iter().next()
            },
          }
        },
      [ty, item] => self.decls.qualified_target(ty, item),
      _ => None,
    };
    if let Some(target) = target {
      let fields = self.lower_variant_fields(&target, variant, range);
      return self.push_pattern(
        Pattern::Variant(VariantPatternInfo { target, fields }),
        range,
      );
    }
    if segments.len() > 1 {
      let message = "not supported yet: variant patterns with ::".to_owned();
      self
        .diagnostics
        .push(Diagnostic::unsupported(message.clone(), range));
      return self.push_pattern(Pattern::Unsupported { message }, range);
    }
    // A single-segment name that is no struct/variant is a type-test
    // pattern (`String(s)`, ADR-0019): its one argument is the subject.
    let type_name = segments.first().cloned().unwrap_or_default();
    let mut sub = None;
    if let Some(arguments) = variant.arguments() {
      let list = arguments.fields();
      for field in &list {
        let lowered = match field {
          Ok(AnyTogiVariantPatternField::TogiVariantPatternField(named)) => named
            .pattern()
            .ok()
            .map(|pattern| self.lower_pattern(&pattern)),
          Ok(AnyTogiVariantPatternField::AnyTogiPattern(pattern)) =>
            Some(self.lower_pattern(&pattern)),
          Err(_) => None,
        };
        if let Some(lowered) = lowered {
          sub = Some(lowered);
          break;
        }
      }
    }
    let sub = sub.unwrap_or_else(|| self.push_pattern(Pattern::Wildcard, range));
    self.push_pattern(
      Pattern::TypeTest {
        type_name,
        pattern: sub,
      },
      range,
    )
  }

  fn lower_record_pattern(
    &mut self,
    record: &togi_syntax::TogiRecordPattern,
    range: TextRange,
  ) -> PatternId {
    let list = record.fields();
    let mut fields = Vec::new();
    let mut has_rest = false;
    for field in &list {
      match field {
        Ok(AnyTogiRecordPatternField::TogiRecordPatternField(field)) => {
          let key = field
            .key()
            .ok()
            .map_or_else(String::new, |key| record_key_text(&key));
          let sub = match field.pattern().ok() {
            Some(pattern) => self.lower_pattern(&pattern),
            None => self.push_pattern(
              Pattern::Unsupported {
                message: "bogus patterns".to_owned(),
              },
              field.range(),
            ),
          };
          fields.push(RecordPatternField { key, pattern: sub });
        },
        Ok(AnyTogiRecordPatternField::TogiIdentifierPattern(identifier)) => {
          let name = identifier
            .name()
            .ok()
            .map_or_else(String::new, |name| name_text(&name));
          let lowered = if name == "_" {
            Pattern::Wildcard
          } else {
            Pattern::Bind {
              name: name.clone(),
              mutable: identifier.mut_token().is_some(),
            }
          };
          let sub = self.push_pattern(lowered, identifier.range());
          fields.push(RecordPatternField {
            key: name,
            pattern: sub,
          });
        },
        Ok(AnyTogiRecordPatternField::TogiWildcardPattern(node)) => {
          let sub = self.push_pattern(Pattern::Wildcard, node.range());
          fields.push(RecordPatternField {
            key: "_".to_owned(),
            pattern: sub,
          });
        },
        Ok(AnyTogiRecordPatternField::TogiRestPattern(_)) => {
          has_rest = true;
        },
        Ok(AnyTogiRecordPatternField::TogiBogusPattern(node)) => {
          let sub = self.push_pattern(
            Pattern::Unsupported {
              message: "bogus patterns".to_owned(),
            },
            node.range(),
          );
          fields.push(RecordPatternField {
            key: String::new(),
            pattern: sub,
          });
        },
        Err(_) => {
          let sub = self.push_pattern(
            Pattern::Unsupported {
              message: "bogus patterns".to_owned(),
            },
            range,
          );
          fields.push(RecordPatternField {
            key: String::new(),
            pattern: sub,
          });
        },
      }
    }
    self.push_pattern(Pattern::Record { fields, has_rest }, range)
  }

  fn lower_block_expr(&mut self, block: &TogiBlockExpression) -> ExprId {
    let (statements, tail) = self.lower_block(block);
    let range = block.range();
    self.push_expr(Expr::Block { statements, tail }, range)
  }

  fn lower_condition(&mut self, condition: &AnyTogiIfCondition) -> IfCondition {
    match condition {
      AnyTogiIfCondition::TogiExpressionCondition(expr_condition) =>
        match expr_condition.expression().ok() {
          Some(expr) => IfCondition::Expr(self.lower_expr(&expr)),
          None => IfCondition::Expr(self.unsupported_expr(
            "bogus expressions".to_owned(),
            expr_condition.range(),
            true,
          )),
        },
      AnyTogiIfCondition::TogiLetCondition(let_condition) => {
        let range = let_condition.range();
        let pattern = match let_condition.pattern().ok() {
          Some(pattern) => self.lower_pattern(&pattern),
          None => self.push_pattern(
            Pattern::Unsupported {
              message: "bogus patterns".to_owned(),
            },
            range,
          ),
        };
        let value = match let_condition.expression().ok() {
          Some(expr) => self.lower_expr(&expr),
          None => self.unsupported_expr("bogus expressions".to_owned(), range, true),
        };
        IfCondition::Let { pattern, value }
      },
    }
  }

  /// A `for` iterable: a range (through parentheses) becomes a counting
  /// loop; anything else is a plain expression.
  fn lower_for_iterable(&mut self, iterable: &AnyTogiExpression) -> ForIterable {
    fn range_bounds(expr: &AnyTogiExpression) -> Option<(AnyTogiExpression, AnyTogiExpression)> {
      match expr {
        AnyTogiExpression::TogiRangeExpression(range) => range.start().ok().zip(range.end().ok()),
        AnyTogiExpression::TogiParenthesizedExpression(paren) => paren
          .expression()
          .ok()
          .and_then(|inner| range_bounds(&inner)),
        _ => None,
      }
    }
    if let Some((start, end)) = range_bounds(iterable) {
      let range = iterable.range();
      let start = self.lower_expr(&start);
      let end = self.lower_expr(&end);
      let _ = range;
      ForIterable::Range { start, end }
    } else {
      ForIterable::Expr(self.lower_expr(iterable))
    }
  }

  fn lower_arguments(&mut self, arguments: &TogiCallArguments, range: TextRange) -> Vec<ExprId> {
    let mut args = Vec::new();
    let list = arguments.items();
    for argument in &list {
      match argument {
        Ok(AnyTogiArgument::AnyTogiExpression(arg)) => {
          args.push(self.lower_expr(&arg));
        },
        Ok(AnyTogiArgument::TogiNamedArgument(named)) => {
          let named_range = named.range();
          args.push(self.unsupported_expr(
            "not supported yet: named arguments".to_owned(),
            named_range,
            false,
          ));
        },
        Err(_) => {
          args.push(self.unsupported_expr("bogus expressions".to_owned(), range, true));
        },
      }
    }
    args
  }

  /// Constructor arguments: positional and named (`radius: 1`) alike.
  fn lower_constructor_arguments(
    &mut self,
    arguments: &TogiCallArguments,
    range: TextRange,
  ) -> Vec<ConstructorArg> {
    let mut args = Vec::new();
    let list = arguments.items();
    for argument in &list {
      match argument {
        Ok(AnyTogiArgument::AnyTogiExpression(arg)) => {
          args.push(ConstructorArg::Positional(self.lower_expr(&arg)));
        },
        Ok(AnyTogiArgument::TogiNamedArgument(named)) => {
          let key = named
            .name()
            .ok()
            .map_or_else(String::new, |name| name_text(&name));
          let value = self.lower_required_expr(named.value().ok(), range);
          args.push(ConstructorArg::Named { key, value });
        },
        Err(_) => args.push(ConstructorArg::Positional(self.unsupported_expr(
          "bogus expressions".to_owned(),
          range,
          true,
        ))),
      }
    }
    args
  }

  fn lower_record(
    &mut self,
    record: &togi_syntax::TogiRecordExpression,
    range: TextRange,
  ) -> ExprId {
    let list = record.members();
    let mut fields = Vec::new();
    for member in &list {
      match member {
        Ok(AnyTogiRecordMember::TogiRecordField(field)) => {
          let key = field
            .key()
            .ok()
            .map_or_else(String::new, |key| record_key_text(&key));
          let value = self.lower_required_expr(field.value().ok(), range);
          fields.push(RecordField { key, value });
        },
        Ok(AnyTogiRecordMember::TogiShorthandRecordField(field)) => {
          let name = field
            .name()
            .ok()
            .map_or_else(String::new, |name| name_text(&name));
          let value = self.push_expr(Expr::Name(name.clone()), field.range());
          fields.push(RecordField { key: name, value });
        },
        Err(_) => fields.push(RecordField {
          key: String::new(),
          value: self.unsupported_expr("bogus expressions".to_owned(), range, true),
        }),
      }
    }
    self.push_expr(Expr::Record { fields }, range)
  }

  fn lower_template(
    &mut self,
    template: &togi_syntax::TogiTemplateExpression,
    range: TextRange,
  ) -> ExprId {
    let head = template
      .head_token()
      .ok()
      .map_or_else(String::new, |token| token.text_trimmed().to_owned());
    let mut quasis = vec![decode_template_head(&head)];
    let mut exprs = Vec::new();
    let list = template.elements();
    for element in &list {
      let expr = self.lower_required_expr(element.expression().ok(), range);
      exprs.push(expr);
      let chunk = element
        .chunk()
        .ok()
        .map_or_else(String::new, |token| token.text_trimmed().to_owned());
      // The tail chunk ends at the closing quote; middles end at `{`.
      quasis.push(if chunk.ends_with('\'') || chunk.ends_with('"') {
        decode_template_tail(&chunk)
      } else {
        decode_template_middle(&chunk)
      });
    }
    self.push_expr(Expr::Template { quasis, exprs }, range)
  }

  fn lower_match(
    &mut self,
    match_expr: &togi_syntax::TogiMatchExpression,
    range: TextRange,
  ) -> ExprId {
    let subject = self.lower_required_expr(match_expr.subject().ok(), range);
    let mut arms = Vec::new();
    let list = match_expr.arms();
    for arm in &list {
      let Some(arm) = arm.as_togi_match_arm() else {
        continue;
      };
      let arm_range = arm.range();
      let pattern = match arm.pattern().ok() {
        Some(pattern) => self.lower_pattern(&pattern),
        None => self.push_pattern(
          Pattern::Unsupported {
            message: "bogus patterns".to_owned(),
          },
          arm_range,
        ),
      };
      let guard = arm
        .guard()
        .and_then(|guard| guard.condition().ok())
        .map(|condition| self.lower_expr(&condition));
      let body = match arm.body().ok() {
        Some(AnyTogiArmBody::TogiBlockExpression(block)) => self.lower_block_expr(&block),
        Some(AnyTogiArmBody::AnyTogiExpression(expr)) => self.lower_expr(&expr),
        None => self.unsupported_expr("bogus expressions".to_owned(), arm_range, true),
      };
      arms.push(MatchArm {
        pattern,
        guard,
        body,
      });
    }
    self.push_expr(Expr::Match { subject, arms }, range)
  }

  fn lower_if(&mut self, if_expr: &togi_syntax::TogiIfExpression, range: TextRange) -> ExprId {
    let condition = match if_expr.condition().ok() {
      Some(condition) => self.lower_condition(&condition),
      None => IfCondition::Expr(self.unsupported_expr("bogus expressions".to_owned(), range, true)),
    };
    let then_branch = match if_expr.then_branch().ok() {
      Some(block) => self.lower_block_expr(&block),
      None => self.unsupported_expr("bogus expressions".to_owned(), range, true),
    };
    let else_branch = if_expr
      .else_branch()
      .and_then(|clause| clause.body().ok())
      .map(|body| match body {
        AnyTogiElseBody::TogiBlockExpression(block) => self.lower_block_expr(&block),
        AnyTogiElseBody::TogiIfExpression(nested) =>
          self.lower_expr(&AnyTogiExpression::TogiIfExpression(nested)),
      });
    self.push_expr(
      Expr::If {
        condition,
        then_branch,
        else_branch,
      },
      range,
    )
  }

  fn lower_expr(&mut self, expr: &AnyTogiExpression) -> ExprId {
    let range = expr.range();
    match expr {
      AnyTogiExpression::TogiNumberLiteralExpression(literal) => match literal.value_token().ok() {
        Some(token) => self.push_expr(Expr::NumberLiteral(token.text_trimmed().to_owned()), range),
        None => self.unsupported_expr("bogus expressions".to_owned(), range, true),
      },
      AnyTogiExpression::TogiStringLiteralExpression(literal) => match literal.value_token().ok() {
        Some(token) => self.push_expr(
          Expr::StringLiteral(decode_string_literal(token.text_trimmed())),
          range,
        ),
        None => self.unsupported_expr("bogus expressions".to_owned(), range, true),
      },
      AnyTogiExpression::TogiPathExpression(path) => self.lower_path(path, range),
      AnyTogiExpression::TogiClosureExpression(closure) => self.lower_closure(closure, range),
      AnyTogiExpression::TogiMemberExpression(member) => self.lower_member(member, range),
      AnyTogiExpression::TogiBooleanLiteralExpression(literal) => match literal.value().ok() {
        Some(token) => self.push_expr(Expr::BooleanLiteral(token.text_trimmed() == "true"), range),
        None => self.unsupported_expr("bogus expressions".to_owned(), range, true),
      },
      AnyTogiExpression::TogiParenthesizedExpression(paren) => match paren.expression().ok() {
        Some(inner) => self.lower_expr(&inner),
        None => self.unsupported_expr("bogus expressions".to_owned(), range, true),
      },
      AnyTogiExpression::TogiBinaryExpression(binary) => self.lower_binary(binary, range),
      AnyTogiExpression::TogiUnaryExpression(unary) => self.lower_unary(unary, range),
      AnyTogiExpression::TogiArrayExpression(array) => self.lower_array(array, range),
      AnyTogiExpression::TogiTupleExpression(tuple) => self.lower_tuple(tuple, range),
      AnyTogiExpression::TogiRecordExpression(record) => self.lower_record(record, range),
      AnyTogiExpression::TogiTemplateExpression(template) => self.lower_template(template, range),
      AnyTogiExpression::TogiIfExpression(if_expr) => self.lower_if(if_expr, range),
      AnyTogiExpression::TogiPipeExpression(pipe) => {
        let left = self.lower_required_expr(pipe.left().ok(), range);
        let right = self.lower_required_expr(pipe.right().ok(), range);
        self.push_expr(Expr::Pipe { left, right }, range)
      },
      AnyTogiExpression::TogiRangeExpression(range_expr) => {
        // Ranges lower only as `for` iterables (a counting loop); a range
        // as a value would have to materialize an array.
        self.diagnostics.push(Diagnostic::unsupported(
          "not supported yet: range expressions outside for loops",
          range,
        ));
        let start = self.lower_required_expr(range_expr.start().ok(), range);
        let end = self.lower_required_expr(range_expr.end().ok(), range);
        self.push_expr(Expr::Range { start, end }, range)
      },
      AnyTogiExpression::TogiNewExpression(new_expr) => {
        let callee = self.lower_required_expr(new_expr.callee().ok(), range);
        let args = new_expr
          .arguments()
          .ok()
          .map_or_else(Vec::new, |arguments| {
            self.lower_arguments(&arguments, range)
          });
        self.push_expr(Expr::New { callee, args }, range)
      },
      AnyTogiExpression::TogiIndexExpression(index) => {
        let object = self.lower_required_expr(index.object().ok(), range);
        let idx = self.lower_required_expr(index.index().ok(), range);
        self.push_expr(Expr::Index { object, index: idx }, range)
      },
      AnyTogiExpression::TogiUnsafeExpression(unsafe_expr) => match unsafe_expr.body().ok() {
        Some(block) => {
          let block_id = self.lower_block_expr(&block);
          self.push_expr(Expr::Unsafe(block_id), range)
        },
        None => self.unsupported_expr("bogus expressions".to_owned(), range, true),
      },
      AnyTogiExpression::TogiCallExpression(call) => self.lower_call(call, range),
      AnyTogiExpression::TogiMatchExpression(match_expr) => self.lower_match(match_expr, range),
      AnyTogiExpression::TogiTryExpression(try_expr) => {
        let argument = self.lower_required_expr(try_expr.argument().ok(), range);
        self.push_expr(Expr::Try(argument), range)
      },
      AnyTogiExpression::TogiPropagateExpression(propagate) => {
        if self.fn_depth == 0 {
          return self.unsupported_expr(
            "not supported yet: `?` outside a function".to_owned(),
            range,
            false,
          );
        }
        let argument = self.lower_required_expr(propagate.argument().ok(), range);
        self.push_expr(Expr::Propagate(argument), range)
      },
      AnyTogiExpression::TogiAwaitExpression(await_expr) => {
        let argument = self.lower_required_expr(await_expr.argument().ok(), range);
        self.push_expr(Expr::Await(argument), range)
      },
      other => {
        let label = expr_label(other);
        let quiet = matches!(other, AnyTogiExpression::TogiBogusExpression(_));
        self.unsupported_expr(format!("not supported yet: {label}"), range, quiet)
      },
    }
  }

  fn lower_call(&mut self, call: &togi_syntax::TogiCallExpression, range: TextRange) -> ExprId {
    let Some(callee) = call.callee().ok() else {
      return self.unsupported_expr("bogus expressions".to_owned(), range, true);
    };
    // A call whose callee path names a struct or variant is a
    // construction, with named arguments allowed (ADR-0021).
    if let AnyTogiExpression::TogiPathExpression(path) = &callee
      && path.type_arguments().is_none()
      && let Some(segments) = path_segment_names(&path.segments())
      && let Some(target) = self.call_target(&segments, callee.range())
    {
      let args = call.arguments().ok().map_or_else(Vec::new, |arguments| {
        self.lower_constructor_arguments(&arguments, range)
      });
      return self.push_expr(Expr::Construct { target, args }, range);
    }
    let callee = self.lower_expr(&callee);
    let args = call.arguments().ok().map_or_else(Vec::new, |arguments| {
      self.lower_arguments(&arguments, range)
    });
    self.push_expr(Expr::Call { callee, args }, range)
  }

  fn lower_member(
    &mut self,
    member: &togi_syntax::TogiMemberExpression,
    range: TextRange,
  ) -> ExprId {
    if member.type_arguments().is_some() {
      return self.unsupported_expr(
        "not supported yet: turbofish type arguments".to_owned(),
        range,
        false,
      );
    }
    let Some(object) = member.object().ok() else {
      return self.unsupported_expr("bogus expressions".to_owned(), range, true);
    };
    let object = self.lower_expr(&object);
    let name = member
      .member()
      .ok()
      .map_or_else(String::new, |name| name_text(&name));
    self.push_expr(Expr::Member { object, name }, range)
  }

  fn lower_binary(
    &mut self,
    binary: &togi_syntax::TogiBinaryExpression,
    range: TextRange,
  ) -> ExprId {
    let op_text = binary
      .operator()
      .ok()
      .map_or_else(String::new, |token| token.text_trimmed().to_owned());
    let Some(op) = binary_op(&op_text) else {
      return self.unsupported_expr(
        format!("not supported yet: binary operator `{op_text}`"),
        range,
        false,
      );
    };
    let left = self.lower_required_expr(binary.left().ok(), range);
    let right = self.lower_required_expr(binary.right().ok(), range);
    self.push_expr(Expr::Binary { op, left, right }, range)
  }

  fn lower_unary(&mut self, unary: &togi_syntax::TogiUnaryExpression, range: TextRange) -> ExprId {
    let op_text = unary
      .operator()
      .ok()
      .map_or_else(String::new, |token| token.text_trimmed().to_owned());
    let op = match op_text.as_str() {
      "-" => UnaryOp::Negate,
      "+" => UnaryOp::Plus,
      "!" => UnaryOp::Not,
      _ => {
        return self.unsupported_expr(
          format!("not supported yet: unary operator `{op_text}`"),
          range,
          false,
        );
      },
    };
    let arg = self.lower_required_expr(unary.argument().ok(), range);
    self.push_expr(Expr::Unary { op, arg }, range)
  }

  fn lower_array(&mut self, array: &togi_syntax::TogiArrayExpression, range: TextRange) -> ExprId {
    let list = array.elements();
    let mut elements = Vec::new();
    for element in &list {
      match element {
        Ok(element) => elements.push(self.lower_expr(&element)),
        Err(_) => elements.push(self.unsupported_expr("bogus expressions".to_owned(), range, true)),
      }
    }
    self.push_expr(Expr::Array(elements), range)
  }

  fn lower_tuple(&mut self, tuple: &togi_syntax::TogiTupleExpression, range: TextRange) -> ExprId {
    let list = tuple.elements();
    let mut elements = Vec::new();
    for element in &list {
      match element {
        Ok(element) => elements.push(self.lower_expr(&element)),
        Err(_) => elements.push(self.unsupported_expr("bogus expressions".to_owned(), range, true)),
      }
    }
    self.push_expr(Expr::Tuple(elements), range)
  }

  fn lower_closure(&mut self, closure: &TogiClosureExpression, range: TextRange) -> ExprId {
    if let Some(effects) = closure.effects() {
      self.diagnostics.push(Diagnostic::unsupported(
        "not supported yet: effect rows (with …)",
        effects.range(),
      ));
    }
    if let Some(contracts) = closure.contracts() {
      self.diagnostics.push(Diagnostic::unsupported(
        "not supported yet: contracts (requires/ensures)",
        contracts.range(),
      ));
    }
    let (params, param_ranges) = match closure.parameters() {
      Ok(parameters) => lower_params(&parameters, &mut self.types),
      Err(_) => (Vec::new(), Vec::new()),
    };
    let return_type = closure
      .return_type()
      .and_then(|ret| ret.ty().ok())
      .map(|ty| self.types.lower_type(&ty));
    self.fn_depth += 1;
    let outer_loop_depth = self.loop_depth;
    self.loop_depth = 0;
    let body = match closure.body().ok() {
      Some(AnyTogiFunctionBody::TogiExpressionBody(expr_body)) => match expr_body.expression() {
        Ok(expr) => self.lower_expr(&expr),
        Err(_) => self.unsupported_expr("bogus expressions".to_owned(), range, true),
      },
      Some(AnyTogiFunctionBody::TogiBlockExpression(block)) => {
        let (statements, tail) = self.lower_block(&block);
        let block_range = block.range();
        self.push_expr(Expr::Block { statements, tail }, block_range)
      },
      None => self.unsupported_expr("bogus expressions".to_owned(), range, true),
    };
    self.loop_depth = outer_loop_depth;
    self.fn_depth -= 1;
    let id = self.push_expr(
      Expr::Closure {
        params,
        return_type,
        body,
      },
      range,
    );
    self.closure_param_ranges[id.index()] = param_ranges;
    id
  }

  /// The value form of a constructor target used without a call: a
  /// nullary variant is a value, anything with fields is a function.
  fn constructor_value_expr(&mut self, target: ConstructorTarget, range: TextRange) -> ExprId {
    if target.fields.is_empty()
      && matches!(
        target.kind,
        ConstructorKind::Variant | ConstructorKind::None
      )
    {
      self.push_expr(Expr::VariantValue(target), range)
    } else {
      self.push_expr(Expr::ConstructorValue(target), range)
    }
  }

  /// Resolves a call callee's path segments to a constructor target, if
  /// it names a struct, a unique (or first, when ambiguous) variant, or
  /// a qualified variant.
  fn call_target(&mut self, segments: &[String], range: TextRange) -> Option<ConstructorTarget> {
    match segments {
      [name] => {
        if let Some(target) = self.decls.struct_target(name) {
          return Some(target);
        }
        let candidates = self.decls.variant_candidates(name);
        match candidates.len() {
          0 => None,
          1 => candidates.into_iter().next(),
          _ => {
            self.ambiguous_variant(name, range, &candidates);
            candidates.into_iter().next()
          },
        }
      },
      [ty, item] => self.decls.qualified_target(ty, item),
      _ => None,
    }
  }

  fn lower_path(&mut self, path: &togi_syntax::TogiPathExpression, range: TextRange) -> ExprId {
    if path.type_arguments().is_some() {
      return self.unsupported_expr(
        "not supported yet: turbofish type arguments".to_owned(),
        range,
        false,
      );
    }
    let Some(segments) = path_segment_names(&path.segments()) else {
      return self.unsupported_expr("not supported yet: self paths".to_owned(), range, false);
    };
    match segments.as_slice() {
      [name] => {
        if let Some(target) = self.decls.struct_target(name) {
          return self.constructor_value_expr(target, range);
        }
        let candidates = self.decls.variant_candidates(name);
        match candidates.len() {
          0 => self.push_expr(Expr::Name(name.clone()), range),
          1 => {
            let target = candidates.into_iter().next().expect("one candidate");
            self.constructor_value_expr(target, range)
          },
          _ => {
            self.ambiguous_variant(name, range, &candidates);
            let target = candidates.into_iter().next().expect("candidates exist");
            self.constructor_value_expr(target, range)
          },
        }
      },
      [ty, item] if ty == "Number" && (item == "NaN" || item == "Infinity") =>
        self.push_expr(Expr::Name(item.clone()), range),
      [ty, item] => match self.decls.qualified_target(ty, item) {
        Some(target) => self.constructor_value_expr(target, range),
        None => self.unsupported_expr("not supported yet: paths with ::".to_owned(), range, false),
      },
      [] => self.unsupported_expr("bogus expressions".to_owned(), range, true),
      _ => self.unsupported_expr("not supported yet: paths with ::".to_owned(), range, false),
    }
  }
}

/// The runtime key of a constructor field at `index`: `None` when the
/// field is the value itself (`Some(x)`, a newtype struct), the declared
/// name when written, the index as a string for a bare field type, and
/// `fallback` when no declared field matched.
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
      "0".to_owned()
    } else {
      fallback.to_owned()
    }),
  }
}

/// The names of a path's segments, or `None` for a `self` path or a
/// bogus segment.
fn path_segment_names(list: &togi_syntax::TogiPathSegmentList) -> Option<Vec<String>> {
  let mut segments = Vec::new();
  for segment in list {
    match segment {
      Ok(AnyTogiPathSegment::TogiName(name)) => segments.push(name_text(&name)),
      Ok(AnyTogiPathSegment::TogiSelf(_)) | Err(_) => return None,
    }
  }
  Some(segments)
}

fn binary_op(text: &str) -> Option<BinaryOp> {
  Some(match text {
    "+" => BinaryOp::Add,
    "-" => BinaryOp::Subtract,
    "*" => BinaryOp::Multiply,
    "/" => BinaryOp::Divide,
    "%" => BinaryOp::Remainder,
    "<" => BinaryOp::LessThan,
    ">" => BinaryOp::GreaterThan,
    "<=" => BinaryOp::LessOrEqual,
    ">=" => BinaryOp::GreaterOrEqual,
    "==" => BinaryOp::Equal,
    "!=" => BinaryOp::NotEqual,
    "&&" => BinaryOp::And,
    "||" => BinaryOp::Or,
    _ => return None,
  })
}

/// A record key: a name, or a string literal (decoded).
fn record_key_text(key: &AnyTogiRecordKey) -> String {
  match key {
    AnyTogiRecordKey::TogiName(name) => name_text(name),
    AnyTogiRecordKey::TogiStringLiteralExpression(literal) => literal
      .value_token()
      .ok()
      .map_or_else(String::new, |token| {
        decode_string_literal(token.text_trimmed())
      }),
  }
}

/// Decodes a template head token (`'text {`): drops the opening quote and
/// the interpolation brace, then resolves escapes.
fn decode_template_head(raw: &str) -> String {
  let inner = raw
    .strip_prefix('\'')
    .or_else(|| raw.strip_prefix('"'))
    .unwrap_or(raw);
  let inner = inner.strip_suffix('{').unwrap_or(inner);
  decode_escapes(inner)
}

/// Decodes a template middle chunk (`} text {`).
fn decode_template_middle(raw: &str) -> String {
  let inner = raw.strip_prefix('}').unwrap_or(raw);
  let inner = inner.strip_suffix('{').unwrap_or(inner);
  decode_escapes(inner)
}

/// Decodes a template tail chunk (`} text'`).
fn decode_template_tail(raw: &str) -> String {
  let inner = raw.strip_prefix('}').unwrap_or(raw);
  let inner = inner
    .strip_suffix('\'')
    .or_else(|| inner.strip_suffix('"'))
    .unwrap_or(inner);
  decode_escapes(inner)
}

/// Decodes a plain (interpolation-free) string literal token: strips the
/// quotes and resolves backslash escapes with JavaScript semantics for the
/// common escapes (`\'`, `\n`, `\u{…}`); an unknown escape keeps the escaped
/// character. The grammar defines no other escape rules yet.
fn decode_string_literal(raw: &str) -> String {
  let inner = if raw.len() >= 2
    && ((raw.starts_with('\'') && raw.ends_with('\''))
      || (raw.starts_with('"') && raw.ends_with('"')))
  {
    &raw[1 .. raw.len() - 1]
  } else {
    raw
  };
  decode_escapes(inner)
}

fn decode_escapes(inner: &str) -> String {
  let mut decoded = String::with_capacity(inner.len());
  let mut chars = inner.chars().peekable();
  while let Some(character) = chars.next() {
    if character != '\\' {
      decoded.push(character);
      continue;
    }
    match chars.next() {
      None => decoded.push('\\'),
      Some(escaped) => decoded.push(decode_escape(escaped, &mut chars)),
    }
  }
  decoded
}

fn decode_escape(escaped: char, chars: &mut std::iter::Peekable<std::str::Chars<'_>>) -> char {
  match escaped {
    'n' => '\n',
    'r' => '\r',
    't' => '\t',
    '0' => '\0',
    'b' => '\u{8}',
    'f' => '\u{c}',
    'v' => '\u{b}',
    'u' => decode_unicode_escape(chars),
    'x' => decode_hex_escape(chars, 2),
    other => other,
  }
}

fn decode_unicode_escape(chars: &mut std::iter::Peekable<std::str::Chars<'_>>) -> char {
  if chars.peek() == Some(&'{') {
    chars.next();
    let mut hex = String::new();
    for character in chars.by_ref() {
      if character == '}' {
        break;
      }
      hex.push(character);
    }
    u32::from_str_radix(&hex, 16)
      .ok()
      .and_then(char::from_u32)
      .unwrap_or('\u{fffd}')
  } else {
    decode_hex_escape(chars, 4)
  }
}

fn decode_hex_escape(chars: &mut std::iter::Peekable<std::str::Chars<'_>>, digits: usize) -> char {
  let mut hex = String::new();
  while hex.len() < digits {
    match chars.peek() {
      Some(character) if character.is_ascii_hexdigit() => {
        hex.push(chars.next().expect("peeked a character"));
      },
      _ => break,
    }
  }
  u32::from_str_radix(&hex, 16)
    .ok()
    .and_then(char::from_u32)
    .unwrap_or('\u{fffd}')
}

const fn item_label(item: &AnyTogiItem) -> &'static str {
  match item {
    AnyTogiItem::TogiImportDeclaration(_) => "import declarations",
    AnyTogiItem::TogiExportNamedDeclaration(_) => "export declarations",
    AnyTogiItem::TogiExportAllDeclaration(_) => "export * declarations",
    AnyTogiItem::TogiExportDefaultDeclaration(_) => "export default declarations",
    AnyTogiItem::TogiFnDeclaration(_) => "fn declarations",
    AnyTogiItem::TogiStructDeclaration(_) => "struct declarations",
    AnyTogiItem::TogiEnumDeclaration(_) => "enum declarations",
    AnyTogiItem::TogiTypeAliasDeclaration(_) => "type alias declarations",
    AnyTogiItem::TogiAssignmentStatement(_) => "assignment statements",
    AnyTogiItem::TogiForStatement(_) => "for statements",
    AnyTogiItem::TogiWhileStatement(_) => "while statements",
    AnyTogiItem::TogiReturnStatement(_) => "return statements",
    AnyTogiItem::TogiBreakStatement(_) => "break statements",
    AnyTogiItem::TogiContinueStatement(_) => "continue statements",
    AnyTogiItem::TogiEffectDeclaration(_) => "effect declarations",
    AnyTogiItem::TogiEffectAliasDeclaration(_) => "effect alias declarations",
    AnyTogiItem::TogiLetStatement(_)
    | AnyTogiItem::TogiExpressionStatement(_)
    | AnyTogiItem::TogiBogusItem(_) => "bogus items",
  }
}

const fn statement_label(stmt: &AnyTogiStatement) -> &'static str {
  match stmt {
    AnyTogiStatement::TogiBogusStatement(_)
    | AnyTogiStatement::TogiAssignmentStatement(_)
    | AnyTogiStatement::TogiBreakStatement(_)
    | AnyTogiStatement::TogiContinueStatement(_)
    | AnyTogiStatement::TogiExpressionStatement(_)
    | AnyTogiStatement::TogiForStatement(_)
    | AnyTogiStatement::TogiLetStatement(_)
    | AnyTogiStatement::TogiReturnStatement(_)
    | AnyTogiStatement::TogiWhileStatement(_) => "bogus statements",
  }
}

const fn expr_label(expr: &AnyTogiExpression) -> &'static str {
  match expr {
    AnyTogiExpression::TogiAwaitExpression(_) => "await expressions (.await)",
    AnyTogiExpression::TogiHandleExpression(_) => "handle expressions",
    AnyTogiExpression::TogiJsxElementExpression(_)
    | AnyTogiExpression::TogiJsxFragmentExpression(_)
    | AnyTogiExpression::TogiJsxSelfClosingElementExpression(_) => "JSX expressions",
    AnyTogiExpression::TogiMatchExpression(_) => "match expressions",
    AnyTogiExpression::TogiPipeClosureExpression(_) => "pipe closures",
    AnyTogiExpression::TogiPropagateExpression(_) => "propagate expressions (?)",
    AnyTogiExpression::TogiTryExpression(_) => "try expressions (.try)",
    AnyTogiExpression::TogiArrayExpression(_)
    | AnyTogiExpression::TogiBinaryExpression(_)
    | AnyTogiExpression::TogiBooleanLiteralExpression(_)
    | AnyTogiExpression::TogiBogusExpression(_)
    | AnyTogiExpression::TogiCallExpression(_)
    | AnyTogiExpression::TogiClosureExpression(_)
    | AnyTogiExpression::TogiIfExpression(_)
    | AnyTogiExpression::TogiIndexExpression(_)
    | AnyTogiExpression::TogiMemberExpression(_)
    | AnyTogiExpression::TogiNewExpression(_)
    | AnyTogiExpression::TogiNumberLiteralExpression(_)
    | AnyTogiExpression::TogiParenthesizedExpression(_)
    | AnyTogiExpression::TogiPathExpression(_)
    | AnyTogiExpression::TogiPipeExpression(_)
    | AnyTogiExpression::TogiRangeExpression(_)
    | AnyTogiExpression::TogiRecordExpression(_)
    | AnyTogiExpression::TogiStringLiteralExpression(_)
    | AnyTogiExpression::TogiTemplateExpression(_)
    | AnyTogiExpression::TogiTupleExpression(_)
    | AnyTogiExpression::TogiUnaryExpression(_)
    | AnyTogiExpression::TogiUnsafeExpression(_) => "bogus expressions",
  }
}

#[cfg(test)]
mod tests {
  use std::sync::{Arc, Mutex};

  use togi_db::{Package, SourceFile};
  use togi_syntax::FileKind;

  use super::{decode_string_literal, function_body, module_exports};
  use crate::ItemId;

  /// A database that records salsa events, for the backdating test.
  #[salsa::db]
  #[derive(Clone)]
  struct EventDatabase {
    storage: salsa::Storage<Self>,
    log: Arc<Mutex<Vec<String>>>,
  }

  impl Default for EventDatabase {
    fn default() -> Self {
      let log = Arc::new(Mutex::new(Vec::new()));
      Self {
        storage: salsa::Storage::new(Some(Box::new({
          let log = log.clone();
          move |event| {
            log
              .lock()
              .expect("log lock")
              .push(format!("{:?}", event.kind));
          }
        }))),
        log,
      }
    }
  }

  #[salsa::db]
  impl togi_db::Db for EventDatabase {}

  #[salsa::db]
  impl salsa::Database for EventDatabase {}

  impl EventDatabase {
    fn clear_log(&self) {
      self.log.lock().expect("log lock").clear();
    }

    fn will_execute(&self) -> Vec<String> {
      self
        .log
        .lock()
        .expect("log lock")
        .iter()
        .filter(|entry| entry.contains("WillExecute"))
        .cloned()
        .collect()
    }
  }

  /// A consumer of the plain (position-free) `function_body` only: if the
  /// plain body backdates, this never re-executes.
  #[salsa::tracked(returns(clone))]
  fn param_names(db: &dyn togi_db::Db, file: SourceFile, item: ItemId) -> Vec<String> {
    function_body(db, file, item)
      .params
      .iter()
      .map(|param| param.name.clone())
      .collect()
  }

  #[test]
  fn comment_only_edit_backdates_plain_queries() {
    use salsa::Setter as _;

    let mut db = EventDatabase::default();
    let file = SourceFile::new(
      &db,
      "m.tg".to_owned(),
      "export fn greet(name) = name\ngreet('x')\n".to_owned(),
      FileKind::Tg,
    );
    let package = Package::new(&db, String::new(), vec![file]);
    let tree = crate::module_item_tree(&db, file);
    let item = tree.items[0].id();
    assert_eq!(param_names(&db, file, item), ["name"]);
    assert_eq!(module_exports(&db, package, file).names, ["greet"]);

    db.clear_log();
    // A comment above the function shifts every CST range below it but
    // changes no position-free HIR.
    file
      .set_text(&mut db)
      .to("// just a comment\nexport fn greet(name) = name\ngreet('x')\n".to_owned());

    assert_eq!(param_names(&db, file, item), ["name"]);
    assert_eq!(module_exports(&db, package, file).names, ["greet"]);
    let executed = db.will_execute();
    assert!(
      !executed.iter().any(|entry| entry.contains("param_names")),
      "param_names re-executed past the backdated plain body: {executed:?}"
    );
    assert!(
      !executed
        .iter()
        .any(|entry| entry.contains("module_exports")),
      "module_exports re-executed past the backdated plain tree: {executed:?}"
    );
    assert!(
      executed
        .iter()
        .any(|entry| entry.contains("module_item_tree_with_source_map")
          || entry.contains("function_body_with_source_map")),
      "the source-map queries should have re-checked after the edit: {executed:?}"
    );
  }

  /// Ticket 06 / ADR-0035: editing one module's function body must not
  /// re-execute `module_exports` — neither the edited module's own (its
  /// item tree is position-free and backdates) nor an importer's that
  /// re-exports from it (its expansion reads only that backdated tree).
  #[test]
  fn body_edit_does_not_reexecute_module_exports() {
    use salsa::Setter as _;

    let mut db = EventDatabase::default();
    let exporter = SourceFile::new(
      &db,
      "a.tg".to_owned(),
      "export fn greet(name) = 'hello ' + name\n".to_owned(),
      FileKind::Tg,
    );
    let importer = SourceFile::new(
      &db,
      "b.tg".to_owned(),
      "export { greet } from './a.tg'\nexport fn wrap() = greet('x')\n".to_owned(),
      FileKind::Tg,
    );
    let package = Package::new(&db, String::new(), vec![exporter, importer]);
    assert_eq!(module_exports(&db, package, exporter).names, ["greet"]);
    assert_eq!(module_exports(&db, package, importer).names, [
      "greet", "wrap"
    ]);

    db.clear_log();
    exporter
      .set_text(&mut db)
      .to("export fn greet(name) = 'hi ' + name\n".to_owned());

    assert_eq!(module_exports(&db, package, exporter).names, ["greet"]);
    assert_eq!(module_exports(&db, package, importer).names, [
      "greet", "wrap"
    ]);
    let executed = db.will_execute();
    assert!(
      !executed
        .iter()
        .any(|entry| entry.contains("module_exports")),
      "module_exports re-executed after a body-only edit: {executed:?}"
    );
    assert!(
      executed
        .iter()
        .any(|entry| entry.contains("module_item_tree_with_source_map")),
      "the edited module's tree should still have re-checked: {executed:?}"
    );
  }

  #[test]
  fn decodes_plain_strings() {
    assert_eq!(decode_string_literal("'plain'"), "plain");
    assert_eq!(decode_string_literal("'it\\'s'"), "it's");
    assert_eq!(
      decode_string_literal("'escaped \\{brace}'"),
      "escaped {brace}"
    );
    assert_eq!(decode_string_literal("''"), "");
    assert_eq!(decode_string_literal(r"'a\nb\t\\'"), "a\nb\t\\");
    assert_eq!(decode_string_literal(r"'Aé'"), "Aé");
  }
}
