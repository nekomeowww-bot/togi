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

use togi_db::{
  AMBIGUOUS_VARIANT_CODE,
  Db,
  Diagnostic,
  MULTILINE_INDENT_CODE,
  MULTIPLE_CAPTURES_CODE,
  Package,
  SourceFile,
  UNKNOWN_VARIANT_CODE,
  UNRESOLVED_NAME_CODE,
  UNRESOLVED_TYPE_CODE,
};
use togi_syntax::{
  AnyTogiArgument,
  AnyTogiArmBody,
  AnyTogiArrayPatternElement,
  AnyTogiAttributeArgument,
  AnyTogiClosureParameters,
  AnyTogiEffectOperation,
  AnyTogiEffectTerm,
  AnyTogiElseBody,
  AnyTogiExpression,
  AnyTogiFunctionBody,
  AnyTogiHandlerClause,
  AnyTogiIfCondition,
  AnyTogiImportSpecifiers,
  AnyTogiItem,
  AnyTogiJsxAttribute,
  AnyTogiJsxAttributeValue,
  AnyTogiJsxChild,
  AnyTogiJsxTagName,
  AnyTogiPathSegment,
  AnyTogiPattern,
  AnyTogiRecordKey,
  AnyTogiRecordMember,
  AnyTogiRecordPatternField,
  AnyTogiStatement,
  AnyTogiType,
  AnyTogiVariantPatternField,
  AstNode,
  TextRange,
  TextSize,
  TogiAttributes,
  TogiBlockExpression,
  TogiCallArguments,
  TogiClosureExpression,
  TogiComposeExpression,
  TogiFieldList,
  TogiLetStatement,
  TogiModule,
  TogiName,
  TogiParameter,
  TogiParameters,
  TogiTypeParameters,
};

use crate::{
  ArrayPatternElement,
  BinaryOp,
  Body,
  BodySourceMap,
  BodyWithSourceMap,
  CallArg,
  EffectAliasItem,
  EffectItem,
  EffectOperation,
  EffectTermHir,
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
  HandlerClause,
  IfCondition,
  ImportBinding,
  ImportBindingKind,
  ImportItem,
  Item,
  ItemId,
  ItemSourceMap,
  JsxAttribute,
  JsxTag,
  LiteralPattern,
  MatchArm,
  MethodReceiver,
  ModuleExports,
  ModuleItemTree,
  ModuleItemTreeSourceMap,
  ModuleItemTreeWithSourceMap,
  Param,
  PathVariantField,
  Pattern,
  PatternId,
  RecordField,
  RecordPatternField,
  RefinementGuard,
  RefinementTarget,
  Statement,
  StructItem,
  TopLevelItem,
  Type,
  TypeAliasItem,
  TypeField,
  TypeId,
  UnaryOp,
  UnsupportedItem,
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
      AnyTogiItem::TogiEffectDeclaration(decl) =>
        lower_effect_header(decl, id, &mut types, &mut diagnostics, &mut map),
      AnyTogiItem::TogiEffectAliasDeclaration(decl) =>
        lower_effect_alias_header(decl, id, &mut types, &mut diagnostics, &mut map),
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
  let tables = expansion_tables(db, package, &modules, &trees);
  let mut root = tables.into_iter().next().unwrap_or_default();
  order_root_exports(db, &modules, &trees, &mut root);
  root
}

/// The per-module expansion tables of `module_exports`, built by
/// fixpoint: a re-export may name a module later in the list, and
/// `export *` chains may be long.
#[allow(
  clippy::too_many_lines,
  reason = "one arm per item kind, each adding its exported names in both namespaces"
)]
fn expansion_tables(
  db: &dyn Db,
  package: Package,
  modules: &[SourceFile],
  trees: &[ModuleItemTree],
) -> Vec<ModuleExports> {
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
          Item::Function(item) if item.is_exported_value(tree) =>
            add(&mut next, ExportKind::Value, &item.js_name(), &mut changed),
          Item::Struct(item) if item.exported =>
            add(&mut next, ExportKind::Type, &item.name, &mut changed),
          Item::Enum(item) if item.exported =>
            add(&mut next, ExportKind::Type, &item.name, &mut changed),
          Item::TypeAlias(item) if item.exported => {
            add(&mut next, ExportKind::Type, &item.name, &mut changed);
          },
          Item::Effect(item) if item.exported => {
            add(&mut next, ExportKind::Type, &item.name, &mut changed);
            for operation in &item.operations {
              add(&mut next, ExportKind::Value, &operation.name, &mut changed);
            }
          },
          Item::EffectAlias(item) if item.exported => {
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
                reexport_target_exports(db, package, modules, &tables, from_path, source);
              for specifier in &item.specifiers {
                // Delayed until the target's kind for this name is
                // known: guessing `Value` on an early pass (when the
                // target's table is still empty) would stick, since
                // the fixpoint only ever adds. An external or
                // unknown-star target keeps the `Value` guess.
                match &target_exports {
                  None => add(
                    &mut next,
                    ExportKind::Value,
                    specifier.exported(),
                    &mut changed,
                  ),
                  Some(exports) =>
                    if let Some(kind) = ExportKind::of(exports, &specifier.name) {
                      add(&mut next, kind, specifier.exported(), &mut changed);
                    } else if exports.has_unknown_star {
                      add(
                        &mut next,
                        ExportKind::Value,
                        specifier.exported(),
                        &mut changed,
                      );
                    },
                }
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
            match reexport_target_exports(db, package, modules, &tables, from_path, source) {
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
  tables
}

/// Reorders the root module's export lists into source order. The
/// fixpoint above adds names in the pass they become known (a name
/// re-exported from a later module arrives a pass after a local
/// declaration below it), which scrambles the documented order; the
/// ordered walk below is the order names are brought in.
/// The names `tree` exports explicitly (never through `export *`).
fn explicit_names_of(tree: &ModuleItemTree) -> BTreeSet<String> {
  let mut explicit = BTreeSet::new();
  for item in &tree.items {
    match item {
      Item::Function(item) if item.is_exported_value(tree) => {
        explicit.insert(item.js_name());
      },
      Item::Struct(item) if item.exported => {
        explicit.insert(item.name.clone());
      },
      Item::Enum(item) if item.exported => {
        explicit.insert(item.name.clone());
      },
      Item::TypeAlias(item) if item.exported => {
        explicit.insert(item.name.clone());
      },
      Item::Effect(item) if item.exported => {
        explicit.insert(item.name.clone());
        for operation in &item.operations {
          explicit.insert(operation.name.clone());
        }
      },
      Item::EffectAlias(item) if item.exported => {
        explicit.insert(item.name.clone());
      },
      Item::ExportDefault(_) => {
        explicit.insert("default".to_owned());
      },
      Item::ExportNamed(item) =>
        for specifier in &item.specifiers {
          explicit.insert(specifier.exported().to_owned());
        },
      Item::ExportAll(item) =>
        if let Some(name) = &item.name {
          explicit.insert(name.clone());
        },
      _ => {},
    }
  }
  explicit
}

/// Appends `position`'s exported names to `out` in source order,
/// expanding stars through the modules being expanded.
fn ordered_export_names(
  db: &dyn Db,
  modules: &[SourceFile],
  trees: &[ModuleItemTree],
  position: usize,
  visiting: &mut BTreeSet<usize>,
  out: &mut Vec<String>,
) {
  if !visiting.insert(position) {
    return;
  }
  let Some(tree) = trees.get(position) else {
    return;
  };
  let explicit = explicit_names_of(tree);
  let from_path = modules[position].path(db).to_owned();
  let push = |name: &str, out: &mut Vec<String>| {
    if !out.iter().any(|existing| existing == name) {
      out.push(name.to_owned());
    }
  };
  for item in &tree.items {
    match item {
      Item::Function(item) if item.is_exported_value(tree) => push(&item.js_name(), out),
      Item::Struct(item) if item.exported => push(&item.name, out),
      Item::Enum(item) if item.exported => push(&item.name, out),
      Item::TypeAlias(item) if item.exported => push(&item.name, out),
      Item::Effect(item) if item.exported => {
        push(&item.name, out);
        for operation in &item.operations {
          push(&operation.name, out);
        }
      },
      Item::EffectAlias(item) if item.exported => push(&item.name, out),
      Item::ExportDefault(_) => push("default", out),
      Item::ExportNamed(item) =>
        for specifier in &item.specifiers {
          push(specifier.exported(), out);
        },
      Item::ExportAll(item) => {
        if let Some(name) = &item.name {
          push(name, out);
          continue;
        }
        let Some(source) = &item.source else {
          continue;
        };
        let Some(target_path) = crate::resolve_togi_specifier(&from_path, source) else {
          continue;
        };
        let Some(target) = modules
          .iter()
          .position(|module| module.path(db) == target_path)
        else {
          continue;
        };
        let mut target_names = Vec::new();
        ordered_export_names(db, modules, trees, target, visiting, &mut target_names);
        for name in target_names {
          if name != "default" && !explicit.contains(&name) {
            push(&name, out);
          }
        }
      },
      _ => {},
    }
  }
}

fn order_root_exports(
  db: &dyn Db,
  modules: &[SourceFile],
  trees: &[ModuleItemTree],
  root: &mut ModuleExports,
) {
  let mut want = Vec::new();
  ordered_export_names(db, modules, trees, 0, &mut BTreeSet::new(), &mut want);
  let names = std::mem::take(&mut root.names);
  root.names = want
    .iter()
    .filter(|name| names.contains(name))
    .cloned()
    .chain(names.iter().filter(|name| !want.contains(name)).cloned())
    .collect();
  let value_names = std::mem::take(&mut root.value_names);
  root.value_names = root
    .names
    .iter()
    .filter(|name| value_names.contains(name))
    .cloned()
    .collect();
  let type_names = std::mem::take(&mut root.type_names);
  root.type_names = root
    .names
    .iter()
    .filter(|name| type_names.contains(name))
    .cloned()
    .collect();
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
      Item::Effect(item) => {
        if item
          .operations
          .iter()
          .any(|operation| operation.name == name)
        {
          return ExportKind::Value;
        }
        item.name == name
      },
      Item::EffectAlias(item) => item.name == name,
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
  let mut builder = BodyBuilder::default();
  match (item, cst_item) {
    (Item::Function(_), AnyTogiItem::TogiFnDeclaration(decl)) => {
      builder.fn_depth = 1;
      builder.lower_contracts(decl);
      builder.lower_refinements(decl, &cst_items);
      let mut signature = builder.lower_fn_signature(decl);
      let parameters = syntax_parameters(decl.parameters().ok());
      let param_lets = builder.param_pattern_lets(&parameters, &mut signature.params);
      let (mut statements, tail) = lower_fn_body(&mut builder, decl);
      statements.splice(0 .. 0, param_lets);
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

/// Ranges semantic stages must not diagnose inside: every bogus node's
/// range, plus the whole range of every item whose parse produced a
/// diagnostic or that contains a bogus node.
fn suppressed_ranges(parsed: &togi_db::ParsedFile) -> Vec<TextRange> {
  use togi_syntax::TogiSyntaxKind::{
    TOGI_BOGUS,
    TOGI_BOGUS_EXPRESSION,
    TOGI_BOGUS_ITEM,
    TOGI_BOGUS_MATCH_ARM,
    TOGI_BOGUS_PATTERN,
    TOGI_BOGUS_STATEMENT,
    TOGI_BOGUS_TYPE,
  };
  let Some(module) = parsed.module() else {
    return Vec::new();
  };
  let bogus_kinds = [
    TOGI_BOGUS,
    TOGI_BOGUS_EXPRESSION,
    TOGI_BOGUS_ITEM,
    TOGI_BOGUS_MATCH_ARM,
    TOGI_BOGUS_PATTERN,
    TOGI_BOGUS_STATEMENT,
    TOGI_BOGUS_TYPE,
  ];
  let overlaps = |a: TextRange, b: TextRange| a.start() <= b.end() && b.start() <= a.end();
  let mut ranges: Vec<TextRange> = module
    .syntax()
    .descendants()
    .filter(|node| bogus_kinds.contains(&node.kind()))
    .map(|node| node.text_range_with_trivia())
    .collect();
  let syntax_ranges: Vec<TextRange> = parsed
    .diagnostics()
    .iter()
    .filter_map(Diagnostic::range)
    .collect();
  for item in collect_items(&module) {
    let range = item.range();
    if syntax_ranges.iter().any(|syntax| overlaps(range, *syntax))
      || ranges.iter().any(|bogus| overlaps(range, *bogus))
    {
      ranges.push(range);
    }
  }
  ranges
}

/// Every diagnostic for a file, from every stage, in source order: syntax
/// errors, lowering, module-level resolution and per-body resolution. The
/// sort is stable, so diagnostics at the same range keep stage order.
#[salsa::tracked(returns(clone))]
pub fn module_diagnostics(db: &dyn Db, package: Package, file: SourceFile) -> Vec<Diagnostic> {
  let mut diagnostics = Vec::new();
  let parsed = togi_db::parse(db, file);
  diagnostics.extend(parsed.diagnostics().iter().cloned());
  // Cascade reduction (ADR-0008): a semantic diagnostic inside an item
  // whose parse failed, or inside a bogus node, repeats the parse error in
  // other words — suppress it. The parse diagnostic itself stands.
  let suppress_ranges = suppressed_ranges(&parsed);
  let keep = |diagnostic: &Diagnostic, out: &mut Vec<Diagnostic>| {
    let suppressed = diagnostic.range().is_some_and(|range| {
      suppress_ranges
        .iter()
        .any(|suppressed| range.start() <= suppressed.end() && suppressed.start() <= range.end())
    });
    if !suppressed {
      out.push(diagnostic.clone());
    }
  };
  let tree_with = module_item_tree_with_source_map(db, file);
  for diagnostic in &tree_with.source_map.diagnostics {
    keep(diagnostic, &mut diagnostics);
  }
  for diagnostic in &crate::resolution::resolve_module(db, package, file).diagnostics {
    keep(diagnostic, &mut diagnostics);
  }
  for item in &tree_with.tree.items {
    for diagnostic in &function_body_with_source_map(db, file, item.id())
      .source_map
      .diagnostics
    {
      keep(diagnostic, &mut diagnostics);
    }
    for diagnostic in &crate::resolution::resolve_body(db, package, file, item.id()).diagnostics {
      keep(diagnostic, &mut diagnostics);
    }
  }
  // An interpolation that parses but does not resolve (`'.btn { display }'`)
  // was probably literal text: its inner diagnostics become one report at
  // the `{` (ADR-0008), exactly as the parser does for a failed parse.
  replace_failed_interpolations(&parsed, file.text(db), &mut diagnostics);
  diagnostics.sort_by_key(|diagnostic| {
    diagnostic
      .range()
      .map_or(0, |range| u32::from(range.start()))
  });
  diagnostics
}

/// Diagnostic codes that mean an interpolation expression did not resolve.
const RESOLUTION_CODES: &[&str] = &[
  UNRESOLVED_NAME_CODE,
  UNRESOLVED_TYPE_CODE,
  UNKNOWN_VARIANT_CODE,
  AMBIGUOUS_VARIANT_CODE,
];

/// One interpolation whose expression failed to resolve: its `{`, its
/// expression's range, the whole string's range, and how many elements the
/// string has.
struct FailedInterpolation {
  brace: TextRange,
  expression: TextRange,
  string: TextRange,
  elements: usize,
  /// Whether the raw-string fix applies (plain single-quoted strings only;
  /// a multi-line string gets the `\{` fix).
  single_line: bool,
}

/// Replaces unresolved-name-style diagnostics inside a single-quoted
/// string's interpolation with one brace diagnostic (its fix rewrites the
/// string as raw when nothing else in it interpolates or escapes, and
/// escapes this one brace otherwise). Nested failures keep only the
/// innermost, so a string reports one brace per literal-text mistake.
fn replace_failed_interpolations(
  parsed: &togi_db::ParsedFile,
  source: &str,
  diagnostics: &mut Vec<Diagnostic>,
) {
  let Some(module) = parsed.module() else {
    return;
  };
  let failed = failed_interpolations(&module, diagnostics);
  if failed.is_empty() {
    return;
  }
  diagnostics.retain(|diagnostic| {
    !(is_resolution_failure(diagnostic)
      && diagnostic.range().is_some_and(|range| {
        failed
          .iter()
          .any(|candidate| range_inside(range, candidate.expression))
      }))
  });
  for candidate in &failed {
    diagnostics.push(brace_diagnostic(candidate, source));
  }
}

fn is_resolution_failure(diagnostic: &Diagnostic) -> bool {
  RESOLUTION_CODES.contains(&diagnostic.code())
}

fn range_inside(range: TextRange, outer: TextRange) -> bool {
  range.start() >= outer.start() && range.end() <= outer.end()
}

/// Every interpolation in `module` whose expression carries a resolution
/// failure, keeping only innermost ones (an outer interpolation whose only
/// failure is a nested string's brace reports at the inner brace).
fn failed_interpolations(
  module: &TogiModule,
  diagnostics: &[Diagnostic],
) -> Vec<FailedInterpolation> {
  use togi_syntax::TogiSyntaxKind::{TOGI_STRING_HEAD, TOGI_TEMPLATE_EXPRESSION};

  let mut failed: Vec<FailedInterpolation> = Vec::new();
  for node in module.syntax().descendants() {
    if node.kind() != TOGI_TEMPLATE_EXPRESSION {
      continue;
    }
    let Some(template) = togi_syntax::TogiTemplateExpression::cast(node) else {
      continue;
    };
    let Ok(head) = template.head() else {
      continue;
    };
    // Backtick templates already carry their habit diagnostic, so their
    // interpolations keep their own errors.
    if head.text_trimmed().starts_with('`') {
      continue;
    }
    let single_line = head.kind() == TOGI_STRING_HEAD;
    let string_range = template.range();
    let element_list = template.elements();
    let mut elements = Vec::new();
    for element in &element_list {
      elements.push(element);
    }
    let mut prev_chunk_end = head.text_range().end();
    for element in &elements {
      let brace = TextRange::new(prev_chunk_end - TextSize::from(1_u32), prev_chunk_end);
      if let Ok(expression) = element.expression()
        && let Some(chunk) = element.chunk().ok()
      {
        let expression_range = expression.range();
        if diagnostics.iter().any(|diagnostic| {
          is_resolution_failure(diagnostic)
            && diagnostic
              .range()
              .is_some_and(|range| range_inside(range, expression_range))
        }) {
          failed.push(FailedInterpolation {
            brace,
            expression: expression_range,
            string: string_range,
            elements: elements.len(),
            single_line,
          });
        }
        prev_chunk_end = chunk.text_range().end();
      }
    }
  }
  let keep: Vec<bool> = failed
    .iter()
    .enumerate()
    .map(|(index, candidate)| {
      !failed.iter().enumerate().any(|(other_index, other)| {
        other_index != index && range_inside(other.brace, candidate.expression)
      })
    })
    .collect();
  failed
    .into_iter()
    .zip(keep)
    .filter_map(|(candidate, keep)| keep.then_some(candidate))
    .collect()
}

/// The brace diagnostic for one [`FailedInterpolation`]: its fix rewrites
/// the string as raw when nothing else in it interpolates or escapes (and
/// no `'` would end the raw string early), and escapes this one brace
/// otherwise.
fn brace_diagnostic(candidate: &FailedInterpolation, source: &str) -> Diagnostic {
  let (start, end) = (
    usize::from(candidate.string.start()),
    usize::from(candidate.string.end()),
  );
  let interior = if end >= start + 2 {
    source.get(start + 1 .. end - 1).unwrap_or("")
  } else {
    ""
  };
  let raw_ok = candidate.single_line
    && candidate.elements == 1
    && !interior.contains('\\')
    && !interior.contains('\'');
  let (message, replacement, at) = if raw_ok {
    (
      "rewrite the string as a raw string `r'…'`",
      "r",
      candidate.string.start(),
    )
  } else {
    ("escape the `{` as `\\{`", "\\", candidate.brace.start())
  };
  Diagnostic::new(
    togi_syntax::BRACE_INTERPOLATION_CODE,
    togi_syntax::BRACE_INTERPOLATION_MESSAGE,
    candidate.brace,
  )
  .with_fix(togi_syntax::Fix {
    message: message.to_owned(),
    edits: vec![togi_syntax::TextEdit {
      range: TextRange::empty(at),
      replacement: replacement.to_owned(),
    }],
  })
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
  effects: Option<Vec<EffectTermHir>>,
}

fn lower_fn_header(
  decl: &togi_syntax::TogiFnDeclaration,
  id: ItemId,
  types: &mut TypeBuilder,
  diagnostics: &mut Vec<Diagnostic>,
  map: &mut ItemSourceMap,
) -> Item {
  map.name = decl.name().ok().map(|name| name_range(&name));
  // A method declaration (`fn Type::name(…)`): the receiver type is
  // lowered into the item tree's arena like any signature type.
  // Whether it names a `struct`/`enum` of this module is a type-level
  // question `togi_types` answers; lowering stays neutral.
  let receiver = decl.receiver().and_then(|receiver| {
    let ty_node = receiver.ty().ok()?;
    let ty = types.lower_type(&togi_syntax::AnyTogiType::TogiReferenceType(ty_node));
    map.receiver = types.ranges.get(ty.index()).copied();
    match types.types.get(ty.index()) {
      Some(Type::Reference { names, args }) => Some(MethodReceiver {
        ty,
        names: names.clone(),
        args: args.clone(),
      }),
      _ => None,
    }
  });
  let mut is_test = false;
  if let Some(attributes) = decl.attributes() {
    let parsed = parse_attributes(&attributes, false, false, true, true, diagnostics);
    is_test = parsed.is_test;
    if parsed.others {
      diagnostics.push(Diagnostic::unsupported(
        "not supported yet: attributes",
        attributes.range(),
      ));
    }
  }
  if let Some(effects) = decl.effects() {
    map.effects = Some(effects.range());
  }
  // The missing-effects fix inserts after the return type when one is
  // written, else after the parameter list.
  map.signature_tail = Some(decl.return_type().map_or_else(
    || {
      decl
        .parameters()
        .ok()
        .map_or(map.range, |params| params.range())
    },
    |ret| ret.range(),
  ));
  let Some(name_node) = decl.name().ok() else {
    return Item::Unsupported(UnsupportedItem {
      id,
      kind: "bogus items".to_owned(),
    });
  };
  let signature = lower_signature_parts(
    decl.parameters().ok(),
    decl.return_type(),
    decl.effects(),
    decl.type_parameters(),
    types,
  );
  map.params = signature.param_ranges;
  map.generic_params = signature.generic_ranges;
  Item::Function(FnItem {
    id,
    name: name_text(&name_node),
    receiver,
    params: signature.params,
    exported: decl.export_token().is_some(),
    return_type: signature.return_type,
    effects: signature.effects,
    generic_params: signature.generic_params,
    is_test,
  })
}

fn lower_struct_header(
  decl: &togi_syntax::TogiStructDeclaration,
  id: ItemId,
  types: &mut TypeBuilder,
  diagnostics: &mut Vec<Diagnostic>,
  map: &mut ItemSourceMap,
) -> Item {
  map.name = decl.name().ok().map(|name| name_range(&name));
  let mut derives = crate::DeriveFlags::default();
  if let Some(attributes) = decl.attributes() {
    let parsed = parse_attributes(&attributes, false, true, false, false, diagnostics);
    derives = parsed.derives;
    if parsed.others {
      diagnostics.push(Diagnostic::unsupported(
        "not supported yet: attributes",
        attributes.range(),
      ));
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
  let (fields, field_ranges) = lower_opt_fields(decl.fields(), types);
  map.field_ranges = vec![field_ranges];
  Item::Struct(StructItem {
    id,
    name: name_text(&name_node),
    exported: decl.export_token().is_some(),
    generic_params,
    fields,
    derives,
  })
}

fn lower_enum_header(
  decl: &togi_syntax::TogiEnumDeclaration,
  id: ItemId,
  types: &mut TypeBuilder,
  diagnostics: &mut Vec<Diagnostic>,
  map: &mut ItemSourceMap,
) -> Item {
  map.name = decl.name().ok().map(|name| name_range(&name));
  // `#[tag('kind')]` (ADR-0020) and `#[derive(...)]` (ADR-0009) are
  // supported on enums; every other attribute keeps the unsupported
  // diagnostic.
  let mut tag = "type".to_owned();
  let mut derives = crate::DeriveFlags::default();
  if let Some(attributes) = decl.attributes() {
    let parsed = parse_attributes(&attributes, true, true, false, false, diagnostics);
    derives = parsed.derives;
    if parsed.others {
      diagnostics.push(Diagnostic::unsupported(
        "not supported yet: attributes",
        attributes.range(),
      ));
    }
    if let Some((value, range)) = parsed.tag {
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
      report_unsupported_attributes(&attributes, diagnostics);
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
    derives,
  })
}

fn lower_alias_header(
  decl: &togi_syntax::TogiTypeAliasDeclaration,
  id: ItemId,
  types: &mut TypeBuilder,
  diagnostics: &mut Vec<Diagnostic>,
  map: &mut ItemSourceMap,
) -> Item {
  map.name = decl.name().ok().map(|name| name_range(&name));
  if let Some(attributes) = decl.attributes() {
    report_unsupported_attributes(&attributes, diagnostics);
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

fn lower_effect_header(
  decl: &togi_syntax::TogiEffectDeclaration,
  id: ItemId,
  types: &mut TypeBuilder,
  diagnostics: &mut Vec<Diagnostic>,
  map: &mut ItemSourceMap,
) -> Item {
  map.name = decl.name().ok().map(|name| name_range(&name));
  if let Some(attributes) = decl.attributes() {
    report_unsupported_attributes(&attributes, diagnostics);
  }
  let Ok(name_node) = decl.name() else {
    return Item::Unsupported(UnsupportedItem {
      id,
      kind: "bogus items".to_owned(),
    });
  };
  let (generic_params, generic_ranges) = lower_generic_params(decl.type_parameters());
  map.generic_params = generic_ranges;
  let mut operations = Vec::new();
  // Manual child scan, not the generated list accessor: mutated CST
  // can leave the list slot holding a non-list node, and accessors
  // panic there (the robustness property forbids panics).
  let operation_nodes: Vec<_> = decl
    .syntax()
    .children()
    .find(|child| child.kind() == togi_syntax::TogiSyntaxKind::TOGI_EFFECT_OPERATION_LIST)
    .map_or_else(Vec::new, |list| list.children().collect());
  for operation_node in &operation_nodes {
    let Some(operation) = AnyTogiEffectOperation::cast(operation_node.clone()) else {
      continue;
    };
    let (ctl, name, parameters, return_type) = match &operation {
      AnyTogiEffectOperation::TogiEffectFnOperation(op) => (
        false,
        op.name().ok(),
        op.parameters().ok(),
        op.return_type(),
      ),
      AnyTogiEffectOperation::TogiEffectCtlOperation(op) =>
        (true, op.name().ok(), op.parameters().ok(), op.return_type()),
    };
    let (params, _) = parameters.map_or_else(
      || (Vec::new(), Vec::new()),
      |parameters| lower_params(&parameters, types),
    );
    let return_type = return_type
      .and_then(|ret| ret.ty().ok())
      .map(|ty| types.lower_type(&ty));
    operations.push(EffectOperation {
      name: name.map_or_else(String::new, |name| name_text(&name)),
      ctl,
      params,
      return_type,
    });
  }
  Item::Effect(EffectItem {
    id,
    name: name_text(&name_node),
    exported: decl.export_token().is_some(),
    generic_params,
    operations,
  })
}

fn lower_effect_alias_header(
  decl: &togi_syntax::TogiEffectAliasDeclaration,
  id: ItemId,
  types: &mut TypeBuilder,
  diagnostics: &mut Vec<Diagnostic>,
  map: &mut ItemSourceMap,
) -> Item {
  map.name = decl.name().ok().map(|name| name_range(&name));
  if let Some(attributes) = decl.attributes() {
    report_unsupported_attributes(&attributes, diagnostics);
  }
  let Ok(name_node) = decl.name() else {
    return Item::Unsupported(UnsupportedItem {
      id,
      kind: "bogus items".to_owned(),
    });
  };
  let (generic_params, generic_ranges) = lower_generic_params(decl.type_parameters());
  map.generic_params = generic_ranges;
  let effects = decl
    .effects()
    .ok()
    .map_or_else(Vec::new, |term| lower_effect_terms(&term, types));
  Item::EffectAlias(EffectAliasItem {
    id,
    name: name_text(&name_node),
    exported: decl.export_token().is_some(),
    generic_params,
    effects,
  })
}

/// The decoded source of a module source clause, recording the string
/// token's range in `map` for linking diagnostics.
fn module_source(
  clause: Option<togi_syntax::TogiModuleSourceClause>,
  map: &mut ItemSourceMap,
) -> Option<String> {
  let literal = clause?.source().ok()?;
  let token = literal.value().ok()?;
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
    ranges.push(name_range(&name));
    bindings.push(ImportBinding {
      imported: "default".to_owned(),
      local: name_text(&name),
      kind: ImportBindingKind::Default,
    });
  }
  match decl.specifiers() {
    Some(AnyTogiImportSpecifiers::TogiNamespaceSpecifier(namespace)) => {
      if let Ok(name) = namespace.name() {
        ranges.push(name_range(&name));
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
    report_unsupported_attributes(&attributes, diagnostics);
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
    ranges.push(name_range(&name));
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
    report_unsupported_attributes(&attributes, diagnostics);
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
    report_unsupported_attributes(&attributes, diagnostics);
  }
  Item::ExportDefault(ExportDefaultItem { id })
}

/// Lowers the parameter/return/generic parts of a signature into `types`.
/// Shared by the item tree (which reports type diagnostics) and bodies
/// (which re-lower quietly; see `BodyBuilder::lower_fn_signature`).
fn lower_signature_parts(
  parameters: Option<TogiParameters>,
  return_type: Option<togi_syntax::TogiReturnType>,
  effects: Option<togi_syntax::TogiEffectRow>,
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
  let effects = effects
    .and_then(|row| row.effects().ok())
    .map(|term| lower_effect_terms(&term, types));
  let (generic_params, generic_ranges) = lower_generic_params(type_parameters);
  Signature {
    params,
    param_ranges,
    generic_params,
    generic_ranges,
    return_type,
    effects,
  }
}

/// Lowers an effect sum (`Async + State<String> + e`) into flat terms.
fn lower_effect_terms(term: &AnyTogiEffectTerm, types: &mut TypeBuilder) -> Vec<EffectTermHir> {
  match term {
    AnyTogiEffectTerm::TogiEffect(effect) => {
      let name = effect
        .name()
        .ok()
        .map_or_else(String::new, |name| name_text(&name));
      let mut args = Vec::new();
      if let Some(arguments) = effect.type_arguments() {
        // Manual scan (see `lower_effect_header`): no panicking slot.
        for child in arguments.syntax().children() {
          if child.kind() != togi_syntax::TogiSyntaxKind::TOGI_TYPE_ARGUMENT_LIST {
            continue;
          }
          for arg_node in child.children() {
            if let Some(argument) = AnyTogiType::cast(arg_node) {
              args.push(types.lower_type(&argument));
            }
          }
        }
      }
      vec![EffectTermHir { name, args }]
    },
    AnyTogiEffectTerm::TogiEffectSum(sum) => {
      let mut terms = Vec::new();
      if let Ok(left) = sum.left() {
        terms.extend(lower_effect_terms(&left, types));
      }
      if let Ok(right) = sum.right() {
        terms.extend(lower_effect_terms(&right, types));
      }
      terms
    },
  }
}

/// The parameter nodes of a parameter list, bogus ones dropped (they
/// already carry a Param placeholder from `lower_params`).
fn syntax_parameters(parameters: Option<TogiParameters>) -> Vec<TogiParameter> {
  parameters.map_or_else(Vec::new, |parameters| {
    let list = parameters.items();
    (&list).into_iter().flatten().collect()
  })
}

fn lower_params(
  parameters: &TogiParameters,
  types: &mut TypeBuilder,
) -> (Vec<Param>, Vec<TextRange>) {
  let list = parameters.items();
  let mut params = Vec::new();
  let mut ranges = Vec::new();
  for (index, parameter) in (&list).into_iter().enumerate() {
    if let Ok(parameter) = parameter {
      let (param, range) = lower_parameter(&parameter, types, index);
      ranges.push(range);
      params.push(param);
    } else {
      ranges.push(parameters.range());
      params.push(Param {
        name: "_".to_owned(),
        mutable: false,
        ty: None,
        pattern: None,
        pattern_text: None,
      });
    }
  }
  (params, ranges)
}

/// One parameter: its name (or a fresh placeholder for a pattern
/// parameter), its range, and its lowered type annotation when it has
/// one. A plain binding identifier (`x`, `mut x`, `self`) keeps its
/// name; anything else (tuple/record/array/variant patterns, literals,
/// `_`, a bare `PascalCase` name that resolution may classify as a
/// variant) becomes `$param<index>` with the written pattern text kept
/// for diagnostics — the body lowering destructures it with a
/// synthetic `let` (see `BodyBuilder::param_pattern_lets`).
fn lower_parameter(
  parameter: &TogiParameter,
  types: &mut TypeBuilder,
  index: usize,
) -> (Param, TextRange) {
  let ty = parameter
    .type_annotation()
    .and_then(|annotation| annotation.ty().ok())
    .map(|ty| types.lower_type(&ty));
  let plain: Option<(String, bool, TextRange)> = match parameter.pattern().ok() {
    Some(AnyTogiPattern::TogiWildcardPattern(_)) =>
      Some(("_".to_owned(), false, parameter.range())),
    Some(AnyTogiPattern::TogiIdentifierPattern(identifier)) => {
      let name = identifier
        .name()
        .ok()
        .map_or_else(String::new, |name| name_text(&name));
      let mutable = identifier.mut_token().is_some();
      // `self`, `mut x` and a lowercase name always bind; a bare
      // PascalCase name may be a nullary variant, so it stays a pattern.
      let binds = name == "self"
        || mutable
        || name
          .chars()
          .next()
          .is_some_and(|c| c.is_lowercase() || c == '_');
      binds.then(|| {
        let range = identifier
          .name()
          .ok()
          .map_or_else(|| parameter.range(), |name| name_range(&name));
        (name, mutable, range)
      })
    },
    _ => None,
  };
  if let Some((name, mutable, range)) = plain {
    (
      Param {
        name,
        mutable,
        ty,
        pattern: None,
        pattern_text: None,
      },
      range,
    )
  } else {
    let pattern_text = parameter.pattern().ok().map(|pattern| {
      let text = pattern.syntax().text_trimmed().to_string();
      text.split_whitespace().collect::<Vec<_>>().join(" ")
    });
    (
      Param {
        name: format!("$param{index}"),
        mutable: false,
        ty,
        pattern: None,
        pattern_text,
      },
      parameter
        .pattern()
        .map_or_else(|_| parameter.range(), |pattern| pattern.range()),
    )
  }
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
    ranges.push(name_range(&name));
    names.push(name_text(&name));
  }
  (names, ranges)
}

/// Whether a `( … )` / `{ … }` run opens with a brace: named-field
/// construction and patterns use braces, a single unnamed field
/// parentheses (ADR-0021).
fn brace_delimited(first_token_kind: Option<togi_syntax::TogiSyntaxKind>) -> bool {
  first_token_kind == Some(togi_syntax::TogiSyntaxKind::L_CURLY)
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
        .map_or_else(|| field.range(), |name| name_range(&name)),
    );
    fields.push(TypeField {
      name: field.name().map(|name| name_text(&name)),
      ty,
    });
  }
  (fields, ranges)
}

/// A name's range without its leading trivia: a node's range is its token
/// plus the trivia before it, which would underline the newline above the
/// name (and once leaked into diagnostic messages) — diagnostics point at
/// the trimmed token only.
fn name_range(name: &TogiName) -> TextRange {
  name
    .value_token()
    .ok()
    .map_or_else(|| name.range(), |token| token.text_trimmed_range())
}

fn name_text(name: &TogiName) -> String {
  name
    .value_token()
    .ok()
    .map_or_else(String::new, |token| token.text_trimmed().to_owned())
}

fn jsx_name_text(name: &togi_syntax::TogiJsxName) -> String {
  name
    .value_token()
    .ok()
    .map_or_else(String::new, |token| token.text_trimmed().to_owned())
}

/// A JSX tag or attribute name flattened to text (`UI.Card`, `svg:path`,
/// `data-id`).
fn jsx_tag_name_text(name: &AnyTogiJsxTagName) -> String {
  match name {
    AnyTogiJsxTagName::TogiJsxName(jsx_name) => jsx_name_text(jsx_name),
    AnyTogiJsxTagName::TogiJsxMemberName(member) => {
      let object = member
        .object()
        .ok()
        .map_or_else(String::new, |object| jsx_tag_name_text(&object));
      let member_name = member
        .member()
        .ok()
        .map_or_else(String::new, |member| jsx_name_text(&member));
      format!("{object}.{member_name}")
    },
    AnyTogiJsxTagName::TogiJsxNamespaceName(namespace) => {
      let ns = namespace
        .namespace()
        .ok()
        .map_or_else(String::new, |ns| jsx_name_text(&ns));
      let local = namespace
        .name()
        .ok()
        .map_or_else(String::new, |local| jsx_name_text(&local));
      format!("{ns}:{local}")
    },
  }
}

/// A JSX attribute string literal (`"…"`, may span lines): the quotes come
/// off, HTML entities decode, and backslashes stay literal (JSX habit).
fn decode_jsx_string(raw: &str) -> String {
  let inner = raw
    .strip_prefix(['"', '\''])
    .and_then(|text| text.strip_suffix(['"', '\'']))
    .unwrap_or(raw);
  decode_jsx_entities(inner)
}

/// JSX text whitespace (the standard React/Babel rule): split into lines,
/// trim the leading whitespace of every line but the first and the
/// trailing whitespace of every line but the last (tabs count as spaces),
/// drop empty lines, and join the survivors with a single space.
fn clean_jsx_text(raw: &str) -> String {
  // Fold `\r\n` / `\r` into `\n` so lines split plainly.
  let mut normalized = String::with_capacity(raw.len());
  let mut chars = raw.chars().peekable();
  while let Some(ch) = chars.next() {
    if ch == '\r' {
      if chars.peek() == Some(&'\n') {
        chars.next();
      }
      normalized.push('\n');
    } else {
      normalized.push(ch);
    }
  }
  let lines: Vec<&str> = normalized.split('\n').collect();
  let mut result = String::new();
  let mut survivors: Vec<String> = Vec::new();
  for (index, line) in lines.iter().enumerate() {
    let replaced = line.replace('\t', " ");
    let mut text: &str = &replaced;
    if index > 0 {
      text = text.trim_start();
    }
    if index + 1 < lines.len() {
      text = text.trim_end();
    }
    if !text.is_empty() {
      survivors.push(text.to_owned());
    }
  }
  for (index, survivor) in survivors.iter().enumerate() {
    if index > 0 {
      result.push(' ');
    }
    result.push_str(survivor);
  }
  result
}

/// HTML entities in JSX text and attribute strings (`&amp;`, `&lt;`,
/// `&#65;`, `&#x41;`); unknown or malformed entities stay literal.
fn decode_jsx_entities(raw: &str) -> String {
  if !raw.contains('&') {
    return raw.to_owned();
  }
  let mut out = String::with_capacity(raw.len());
  let mut rest = raw;
  while let Some(at) = rest.find('&') {
    out.push_str(&rest[.. at]);
    let after = &rest[at ..];
    let decoded = decode_jsx_entity(after);
    if let Some((text, consumed)) = decoded {
      out.push_str(&text);
      rest = &after[consumed ..];
    } else {
      out.push('&');
      rest = &after[1 ..];
    }
  }
  out.push_str(rest);
  out
}

fn decode_jsx_entity(text: &str) -> Option<(String, usize)> {
  let semi = text.find(';')?;
  if semi == 0 || semi > 10 {
    return None;
  }
  let body = &text[1 .. semi];
  let named = match body {
    "amp" => Some('&'),
    "lt" => Some('<'),
    "gt" => Some('>'),
    "quot" => Some('"'),
    "apos" => Some('\''),
    _ => None,
  };
  if let Some(ch) = named {
    return Some((ch.to_string(), semi + 1));
  }
  let code = if let Some(hex) = body.strip_prefix("#x").or_else(|| body.strip_prefix("#X")) {
    u32::from_str_radix(hex, 16).ok()?
  } else {
    let dec = body.strip_prefix('#')?;
    dec.parse::<u32>().ok()?
  };
  let ch = char::from_u32(code)?;
  Some((ch.to_string(), semi + 1))
}

/// Reports `not supported yet: attributes` unless every attribute is
/// a `#[allow(...)]` suppression (ADR-0002): suppressions are for the
/// linter (`sumu_lint`) to consume, and must not stop compilation.
fn report_unsupported_attributes(attributes: &TogiAttributes, diagnostics: &mut Vec<Diagnostic>) {
  let list = attributes.items();
  let has_other = (&list).into_iter().any(|attribute| {
    attribute
      .name()
      .ok()
      .map_or_else(String::new, |name| name_text(&name))
      != "allow"
  });
  if has_other {
    diagnostics.push(Diagnostic::unsupported(
      "not supported yet: attributes",
      attributes.range(),
    ));
  }
}

/// What attribute lowering recognized on one item.
struct ParsedAttributes {
  derives: crate::DeriveFlags,
  is_test: bool,
  tag: Option<(String, TextRange)>,
  /// Whether any attribute was present that this position does not
  /// recognize (those keep the `not supported yet: attributes`
  /// diagnostic).
  others: bool,
}

/// Parses an item's attributes (ADR-0009, ADR-0020, ADR-0032),
/// recognizing only what the flags allow: `#[derive(Eq, Inspect,
/// Decode, Encode)]` on `struct`/`enum`, `#[tag('…')]` on `enum`, and
/// `#[test]` on `fn`. An unknown derive name is its own diagnostic;
/// every other unrecognized attribute reports through `others`.
#[allow(
  clippy::fn_params_excessive_bools,
  reason = "one flag per attribute kind this position recognizes"
)]
fn parse_attributes(
  attributes: &TogiAttributes,
  allow_tag: bool,
  allow_derive: bool,
  allow_test: bool,
  allow_contracts: bool,
  diagnostics: &mut Vec<Diagnostic>,
) -> ParsedAttributes {
  let mut parsed = ParsedAttributes {
    derives: crate::DeriveFlags::default(),
    is_test: false,
    tag: None,
    others: false,
  };
  let list = attributes.items();
  for attribute in &list {
    let name = attribute
      .name()
      .ok()
      .map_or_else(String::new, |name| name_text(&name));
    match name.as_str() {
      // `#[allow(...)]` suppressions (ADR-0002) are recognized on every
      // item `parse_attributes` runs on; they carry no HIR meaning.
      "allow" => {},
      "derive" if allow_derive =>
        if let Some(arguments) = attribute.arguments() {
          let items = arguments.items();
          for argument in (&items).into_iter().flatten() {
            let text = argument
              .syntax()
              .text_trimmed()
              .to_string()
              .trim()
              .to_owned();
            match text.as_str() {
              "Eq" => parsed.derives.eq = true,
              "Inspect" => parsed.derives.inspect = true,
              "Decode" => parsed.derives.decode = true,
              "Encode" => parsed.derives.encode = true,
              _ => diagnostics.push(Diagnostic::new(
                "togi/unknown-derive",
                format!("unknown derive `{text}`: expected Eq, Inspect, Decode or Encode"),
                argument.syntax().text_trimmed_range(),
              )),
            }
          }
        } else {
          parsed.others = true;
        },
      "test" if allow_test && attribute.arguments().is_none() => {
        parsed.is_test = true;
      },
      // `#[requires(...)]` / `#[ensures(...)]` (ADR-0029) are
      // recognized on `fn` here so they do not report as unsupported;
      // their clauses are lowered (and validated) with the body.
      "requires" | "ensures" if allow_contracts => {},
      "tag" if allow_tag => {
        let mut found = false;
        if let Some(arguments) = attribute.arguments() {
          let items = arguments.items();
          for argument in &items {
            if let Ok(AnyTogiAttributeArgument::AnyTogiExpression(
              AnyTogiExpression::TogiStringLiteralExpression(literal),
            )) = argument
              && let Ok(token) = literal.value()
            {
              parsed.tag = Some((decode_string_literal(token.text_trimmed()), literal.range()));
              found = true;
              break;
            }
          }
        }
        if !found {
          parsed.others = true;
        }
      },
      _ => {
        parsed.others = true;
      },
    }
  }
  parsed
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
            first_range = Some(name_range(&name));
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
        let effects = function
          .effects()
          .and_then(|row| row.effects().ok())
          .map_or_else(Vec::new, |term| lower_effect_terms(&term, self));
        self.push(
          Type::Function {
            params,
            ret,
            effects,
          },
          range,
        )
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
        // The predicate is lowered into the owning body's refinements
        // where a body exists (see `BodyBuilder::lower_refinements`);
        // the type arena keeps the base type.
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

#[derive(Default)]
struct BodyBuilder {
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
  /// Stack of in-progress `_` placeholder captures (ADR-0008): one frame
  /// per lift site (a call argument, a pipe segment, a composition),
  /// innermost last. Lowering a `_` path while a frame is open substitutes
  /// `$capture` and records the hole in the innermost frame; the lift
  /// site then wraps the result in a one-parameter closure. Boundaries
  /// (blocks, closures, `match`, containers) clear the stack so a
  /// placeholder never binds across them.
  capture_frames: Vec<Vec<TextRange>>,
  requires: Vec<crate::ContractClause>,
  requires_ranges: Vec<TextRange>,
  ensures: Vec<crate::ContractClause>,
  ensures_ranges: Vec<TextRange>,
  refinements: Vec<RefinementGuard>,
  refinement_ranges: Vec<TextRange>,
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
        effects: signature.effects,
        requires: self.requires,
        ensures: self.ensures,
        refinements: self.refinements,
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
        requires_ranges: self.requires_ranges,
        ensures_ranges: self.ensures_ranges,
        refinement_ranges: self.refinement_ranges,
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
      decl.effects(),
      decl.type_parameters(),
      &mut self.types,
    );
    self.types.diagnostics.truncate(diagnostic_count);
    signature
  }

  /// Lowers a `fn`'s `#[requires(...)]` / `#[ensures(...)]` clauses
  /// (ADR-0029) into this body's arena, in source order. An attribute
  /// with no arguments or more than one is a `togi/invalid-contract`
  /// diagnostic, never a panic; the clause is then dropped.
  fn lower_contracts(&mut self, decl: &togi_syntax::TogiFnDeclaration) {
    let Some(attributes) = decl.attributes() else {
      return;
    };
    let list = attributes.items();
    for attribute in &list {
      let name = attribute
        .name()
        .map_or_else(|_| String::new(), |name| name_text(&name));
      if name != "requires" && name != "ensures" {
        continue;
      }
      let invalid = |diagnostics: &mut Vec<Diagnostic>, message: String, range: TextRange| {
        diagnostics.push(Diagnostic::new("togi/invalid-contract", message, range));
      };
      let Some(arguments) = attribute.arguments() else {
        invalid(
          &mut self.diagnostics,
          format!("`#[{name}]` needs exactly one contract argument"),
          attribute.range(),
        );
        continue;
      };
      let items_list = arguments.items();
      let items: Vec<_> = (&items_list).into_iter().flatten().collect();
      if items.len() != 1 {
        invalid(
          &mut self.diagnostics,
          format!("`#[{name}(...)]` takes exactly one contract argument"),
          arguments.range(),
        );
        continue;
      }
      let (clause_name, expr_node) = match &items[0] {
        AnyTogiAttributeArgument::TogiAttributeAssignment(assignment) => (
          assignment.name().ok().map(|n| name_text(&n)),
          assignment.value().ok(),
        ),
        AnyTogiAttributeArgument::AnyTogiExpression(expr) => (None, Some(expr.clone())),
      };
      let Some(expr_node) = expr_node else {
        continue;
      };
      let range = expr_node.range();
      let expr = self.lower_expr(&expr_node);
      let clause = crate::ContractClause {
        name: clause_name,
        expr,
      };
      if name == "requires" {
        self.requires.push(clause);
        self.requires_ranges.push(range);
      } else {
        self.ensures.push(clause);
        self.ensures_ranges.push(range);
      }
    }
  }

  /// Lowers the refinement predicates (ADR-0029) of a `fn`'s parameter
  /// and return annotations into this body's arena, in source order:
  /// `Int where 0 <= self` written directly, nested/chained, or through
  /// a `type` alias declared in this module (`type Count = Int where
  /// 0 <= self`). The predicate keeps its `self` references; resolution
  /// binds `self` to the guarded value.
  fn lower_refinements(&mut self, decl: &togi_syntax::TogiFnDeclaration, items: &[AnyTogiItem]) {
    let parameters = syntax_parameters(decl.parameters().ok());
    for (index, parameter) in parameters.iter().enumerate() {
      if let Some(annotation) = parameter.type_annotation()
        && let Ok(ty) = annotation.ty()
      {
        self.collect_refinements(&ty, RefinementTarget::Param(index), items, 0);
      }
    }
    if let Some(return_type) = decl.return_type()
      && let Ok(ty) = return_type.ty()
    {
      self.collect_refinements(&ty, RefinementTarget::Return, items, 0);
    }
  }

  fn collect_refinements(
    &mut self,
    ty: &AnyTogiType,
    target: RefinementTarget,
    items: &[AnyTogiItem],
    depth: usize,
  ) {
    if depth > 16 {
      return;
    }
    match ty {
      AnyTogiType::TogiRefinementType(refinement) => {
        if let Ok(predicate) = refinement.predicate() {
          let range = predicate.range();
          let expr = self.lower_expr(&predicate);
          self.refinements.push(RefinementGuard { target, expr });
          self.refinement_ranges.push(range);
        }
        if let Ok(inner) = refinement.ty() {
          self.collect_refinements(&inner, target, items, depth + 1);
        }
      },
      AnyTogiType::TogiParenthesizedType(parenthesized) =>
        if let Ok(inner) = parenthesized.ty() {
          self.collect_refinements(&inner, target, items, depth + 1);
        },
      AnyTogiType::TogiReferenceType(reference) => {
        let list = reference.names();
        let segments: Vec<_> = (&list).into_iter().flatten().collect();
        if segments.len() == 1 {
          let alias_name = name_text(&segments[0]);
          for item in items {
            if let AnyTogiItem::TogiTypeAliasDeclaration(alias) = item
              && alias
                .name()
                .is_ok_and(|name| name_text(&name) == alias_name)
              && let Ok(alias_ty) = alias.ty()
            {
              self.collect_refinements(&alias_ty, target, items, depth + 1);
              break;
            }
          }
        }
      },
      _ => {},
    }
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

  /// Runs `parse` with a fresh `_` placeholder frame (see
  /// `capture_frames`), returning its result and the holes recorded at
  /// this level (holes an inner lift site consumed are not recorded).
  fn with_capture_frame<T>(&mut self, parse: impl FnOnce(&mut Self) -> T) -> (T, Vec<TextRange>) {
    self.capture_frames.push(Vec::new());
    let result = parse(self);
    let holes = self.capture_frames.pop().unwrap_or_default();
    (result, holes)
  }

  /// Runs `parse` with no capture frame open: a `_` inside becomes an
  /// ordinary (unresolved) name unless an inner lift site captures it.
  fn with_capture_boundary<T>(&mut self, parse: impl FnOnce(&mut Self) -> T) -> T {
    let saved = std::mem::take(&mut self.capture_frames);
    let result = parse(self);
    self.capture_frames = saved;
    result
  }

  /// Reports `togi/multiple-captures` when a lifted expression recorded
  /// more than one `_` (ADR-0008: at most one per lifted closure).
  fn check_capture_holes(&mut self, holes: &[TextRange]) {
    if holes.len() > 1 {
      self.diagnostics.push(Diagnostic::new(
        MULTIPLE_CAPTURES_CODE,
        "multiple `_` placeholders in one capture: at most one `_` is \
         allowed per lifted closure",
        holes[1],
      ));
    }
  }

  /// Wraps `body` in the synthetic one-parameter `$capture` closure every
  /// placeholder lift produces, its parameter pointing at the hole.
  fn wrap_capture(&mut self, body: ExprId, range: TextRange, hole_range: TextRange) -> ExprId {
    let id = self.push_expr(
      Expr::Closure {
        params: vec![Param {
          name: "$capture".to_owned(),
          mutable: false,
          ty: None,
          pattern: None,
          pattern_text: None,
        }],
        return_type: None,
        effects: None,
        body,
      },
      range,
    );
    self.closure_param_ranges[id.index()] = vec![hole_range];
    id
  }

  /// Lowers an expression at a lift site (a call argument): when it
  /// recorded exactly one `_` placeholder, the result becomes
  /// `$capture => <expr>` (ADR-0008's restricted Scala-style capture);
  /// with none it is the expression itself.
  fn lower_captured(&mut self, expr: &AnyTogiExpression) -> ExprId {
    let (value, holes) = self.with_capture_frame(|this| this.lower_expr(expr));
    if holes.is_empty() {
      return value;
    }
    let hole_range = holes[0];
    self.check_capture_holes(&holes);
    self.wrap_capture(value, expr.range(), hole_range)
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

  /// Lowers a required sub-expression (quietly unsupported when missing;
  /// the parser already reported the hole).
  fn lower_required_expr(&mut self, expr: Option<AnyTogiExpression>, range: TextRange) -> ExprId {
    match expr {
      Some(expr) => self.lower_expr(&expr),
      None => self.unsupported_expr("bogus expressions".to_owned(), range, true),
    }
  }

  fn lower_block(&mut self, block: &TogiBlockExpression) -> (Vec<Statement>, Option<ExprId>) {
    // A block is a capture boundary (ADR-0008): a `_` inside one never
    // lifts an expression outside it.
    self.with_capture_boundary(|this| this.lower_block_inner(block))
  }

  fn lower_block_inner(&mut self, block: &TogiBlockExpression) -> (Vec<Statement>, Option<ExprId>) {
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
      AnyTogiStatement::TogiFnDeclaration(stmt) => self.lower_local_fn(stmt),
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

  /// The synthetic `let <pattern> = $param<index>` statements that
  /// destructure pattern parameters at the top of a body (ticket 02;
  /// the fresh-parameter-plus-destructure choice from the spec, so
  /// codegen never emits a JS destructuring parameter). Records each
  /// pattern on its [`Param`] for the refutability check in `togi_types`.
  fn param_pattern_lets(
    &mut self,
    parameters: &[TogiParameter],
    params: &mut [Param],
  ) -> Vec<Statement> {
    let mut lets = Vec::new();
    for (parameter, param) in parameters.iter().zip(params.iter_mut()) {
      if param.pattern_text.is_none() {
        continue;
      }
      let Some(pattern) = parameter.pattern().ok() else {
        continue;
      };
      let range = pattern.range();
      let pattern_id = self.lower_pattern(&pattern);
      param.pattern = Some(pattern_id);
      let init = self.push_expr(Expr::Name(param.name.clone()), range);
      lets.push(Statement::Let {
        pattern: pattern_id,
        init,
        ty: None,
        else_block: None,
      });
    }
    lets
  }

  /// A local `fn` declaration (ticket 04): lowered like a closure
  /// over its parameters (pattern parameters destructured at the top
  /// of the body, as for named functions), with its written return
  /// type kept for the checker. The statement is hoisted by
  /// resolution/types/codegen pre-binding its name in the block scope.
  fn lower_local_fn(&mut self, decl: &togi_syntax::TogiFnDeclaration) -> Statement {
    let range = decl.range();
    let name = decl
      .name()
      .ok()
      .map_or_else(String::new, |name| name_text(&name));
    let (mut params, param_ranges) = decl.parameters().ok().map_or_else(
      || (Vec::new(), Vec::new()),
      |parameters| lower_params(&parameters, &mut self.types),
    );
    let return_type = decl
      .return_type()
      .and_then(|ret| ret.ty().ok())
      .map(|ty| self.types.lower_type(&ty));
    let effects = decl
      .effects()
      .and_then(|row| row.effects().ok())
      .map(|term| lower_effect_terms(&term, &mut self.types));
    let syntax_params = syntax_parameters(decl.parameters().ok());
    let param_lets = self.param_pattern_lets(&syntax_params, &mut params);
    self.fn_depth += 1;
    let outer_loop_depth = self.loop_depth;
    self.loop_depth = 0;
    let (mut statements, tail) = self.with_capture_boundary(|this| lower_fn_body(this, decl));
    self.loop_depth = outer_loop_depth;
    self.fn_depth -= 1;
    statements.splice(0 .. 0, param_lets);
    let is_block = matches!(
      decl.body().ok(),
      Some(AnyTogiFunctionBody::TogiBlockExpression(_))
    );
    let body = if is_block || !statements.is_empty() {
      let body_range = decl.body().ok().map_or(range, |body| body.range());
      self.push_expr(Expr::Block { statements, tail }, body_range)
    } else {
      tail.unwrap_or_else(|| self.unsupported_expr("bogus expressions".to_owned(), range, true))
    };
    let definition = self.push_expr(
      Expr::Closure {
        params,
        return_type,
        effects,
        body,
      },
      range,
    );
    self.closure_param_ranges[definition.index()] = param_ranges;
    Statement::LocalFn { name, definition }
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
        // Neutral: resolution decides whether this binds or is a bare
        // variant (ADR-0023 stopgap); `mut` always binds there too.
        let lowered = if name == "_" {
          Pattern::Wildcard
        } else {
          Pattern::Identifier {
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
      AnyTogiPattern::TogiArrayPattern(array) => self.lower_array_pattern(array, range),
      AnyTogiPattern::TogiOrPattern(or) => {
        let mut alternatives = Vec::new();
        self.collect_or_alternatives(
          &AnyTogiPattern::TogiOrPattern(or.clone()),
          &mut alternatives,
        );
        self.push_pattern(Pattern::Or(alternatives), range)
      },
      AnyTogiPattern::TogiRangePattern(range_pattern) =>
        self.lower_range_pattern(range_pattern, range),
      AnyTogiPattern::TogiRecordPattern(record) => self.lower_record_pattern(record, range),
      AnyTogiPattern::TogiBogusPattern(_) => self.push_pattern(
        Pattern::Unsupported {
          message: "bogus patterns".to_owned(),
        },
        range,
      ),
    }
  }

  fn lower_array_pattern(
    &mut self,
    array: &togi_syntax::TogiArrayPattern,
    range: TextRange,
  ) -> PatternId {
    let list = array.elements();
    let mut elements = Vec::new();
    for element in &list {
      match element {
        Ok(AnyTogiArrayPatternElement::AnyTogiPattern(pattern)) =>
          elements.push(ArrayPatternElement::Pattern(self.lower_pattern(&pattern))),
        Ok(AnyTogiArrayPatternElement::TogiArrayRestPattern(rest)) => {
          let target = rest.pattern().map(|pattern| self.lower_pattern(&pattern));
          elements.push(ArrayPatternElement::Rest(target));
        },
        Err(_) => elements.push(ArrayPatternElement::Pattern(self.push_pattern(
          Pattern::Unsupported {
            message: "bogus patterns".to_owned(),
          },
          range,
        ))),
      }
    }
    self.push_pattern(Pattern::Array(elements), range)
  }

  fn lower_range_pattern(
    &mut self,
    range_pattern: &togi_syntax::TogiRangePattern,
    range: TextRange,
  ) -> PatternId {
    let endpoint = |this: &mut Self, pattern: Option<AnyTogiPattern>| match pattern {
      Some(pattern) => this.lower_pattern(&pattern),
      None => this.push_pattern(
        Pattern::Unsupported {
          message: "bogus patterns".to_owned(),
        },
        range,
      ),
    };
    let start = endpoint(self, range_pattern.start().ok());
    let end = endpoint(self, range_pattern.end().ok());
    let inclusive = range_pattern
      .operator()
      .is_ok_and(|token| token.text_trimmed() == "..=");
    self.push_pattern(
      Pattern::Range {
        start,
        end,
        inclusive,
      },
      range,
    )
  }

  /// Flattens a (left-nested) or-pattern into its alternatives, in order.
  fn collect_or_alternatives(&mut self, pattern: &AnyTogiPattern, out: &mut Vec<PatternId>) {
    match pattern {
      AnyTogiPattern::TogiOrPattern(or) => {
        if let Ok(left) = or.left() {
          self.collect_or_alternatives(&left, out);
        }
        if let Ok(right) = or.right() {
          out.push(self.lower_pattern(&right));
        }
      },
      other => out.push(self.lower_pattern(other)),
    }
  }

  /// The written fields of a path pattern, neutrally: an explicit
  /// `name: pattern` keeps its name; anything else is positional/punned
  /// until resolution assigns it to a declared field. A `..` rest is
  /// reported separately (unwritten fields simply do not appear).
  fn lower_variant_fields(
    &mut self,
    variant: &togi_syntax::TogiVariantPattern,
    range: TextRange,
  ) -> (Vec<PathVariantField>, bool) {
    let mut fields = Vec::new();
    let mut has_rest = false;
    if let Some(arguments) = variant.arguments() {
      let list = arguments.fields();
      for field in &list {
        match field {
          Ok(AnyTogiVariantPatternField::TogiVariantPatternField(named)) => {
            let key_name = named
              .name()
              .ok()
              .map_or_else(String::new, |name| name_text(&name));
            let sub = match named.pattern().ok() {
              Some(pattern) => self.lower_pattern(&pattern),
              None => self.push_pattern(
                Pattern::Unsupported {
                  message: "bogus patterns".to_owned(),
                },
                range,
              ),
            };
            fields.push(PathVariantField {
              name: Some(key_name),
              pattern: sub,
            });
          },
          Ok(AnyTogiVariantPatternField::AnyTogiPattern(pattern)) => {
            if matches!(pattern, AnyTogiPattern::TogiRestPattern(_)) {
              has_rest = true;
              continue;
            }
            let sub = self.lower_pattern(&pattern);
            fields.push(PathVariantField {
              name: None,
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
            fields.push(PathVariantField {
              name: None,
              pattern: sub,
            });
          },
        }
      }
    }
    (fields, has_rest)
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
    let has_arguments = variant.arguments().is_some();
    let brace_fields = variant
      .arguments()
      .is_some_and(|arguments| brace_delimited(arguments.syntax().first_token().map(|t| t.kind())));
    let (fields, has_rest) = self.lower_variant_fields(variant, range);
    self.push_pattern(
      Pattern::PathVariant {
        segments,
        fields,
        has_arguments,
        brace_fields,
        has_rest,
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
    fn range_bounds(
      expr: &AnyTogiExpression,
    ) -> Option<(AnyTogiExpression, AnyTogiExpression, bool)> {
      match expr {
        AnyTogiExpression::TogiRangeExpression(range) => range
          .start()
          .ok()
          .zip(range.end().ok())
          .map(|(start, end)| {
            let inclusive = range
              .operator()
              .is_ok_and(|token| token.text_trimmed() == "..=");
            (start, end, inclusive)
          }),
        AnyTogiExpression::TogiParenthesizedExpression(paren) => paren
          .expression()
          .ok()
          .and_then(|inner| range_bounds(&inner)),
        _ => None,
      }
    }
    if let Some((start, end, inclusive)) = range_bounds(iterable) {
      let start = self.lower_expr(&start);
      let end = self.lower_expr(&end);
      ForIterable::Range {
        start,
        end,
        inclusive,
      }
    } else {
      ForIterable::Expr(self.lower_expr(iterable))
    }
  }

  fn lower_arguments(&mut self, arguments: &TogiCallArguments, range: TextRange) -> Vec<ExprId> {
    // Only `new` uses these plain arguments: capture never applies
    // there, not even from an enclosing lift site.
    self.with_capture_boundary(|this| this.lower_arguments_inner(arguments, range))
  }

  fn lower_arguments_inner(
    &mut self,
    arguments: &TogiCallArguments,
    range: TextRange,
  ) -> Vec<ExprId> {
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

  /// Neutral call arguments: positional and named (`radius: 1`) alike.
  /// Resolution decides whether named arguments are allowed here. A
  /// whole-argument `_` (ticket 03 capture) lowers to the capture
  /// parameter name and is reported in the holes list (argument index
  /// plus range) for `lower_call` to wrap or replace.
  fn lower_call_arguments(
    &mut self,
    arguments: &TogiCallArguments,
    range: TextRange,
  ) -> (Vec<CallArg>, Vec<(usize, TextRange)>) {
    let mut args = Vec::new();
    let mut holes = Vec::new();
    let list = arguments.items();
    for argument in &list {
      match argument {
        Ok(AnyTogiArgument::AnyTogiExpression(AnyTogiExpression::TogiSpreadExpression(spread))) => {
          // A spread is no lift site (ADR-0008): a `_` under it keeps its
          // ordinary unresolved-name error.
          let value = self
            .with_capture_boundary(|this| this.lower_required_expr(spread.argument().ok(), range));
          args.push(CallArg::Spread(value));
        },
        Ok(AnyTogiArgument::AnyTogiExpression(arg)) => {
          if let Some(hole_range) = capture_hole_range(&arg) {
            holes.push((args.len(), hole_range));
            let value = self.push_expr(Expr::Name("$capture".to_owned()), hole_range);
            args.push(CallArg::Positional(value));
          } else {
            // Restricted Scala-style capture (ADR-0008): a `_` inside the
            // argument lifts the argument, never this call; the
            // whole-argument hole above is the one that lifts the call.
            args.push(CallArg::Positional(self.lower_captured(&arg)));
          }
        },
        Ok(AnyTogiArgument::TogiNamedArgument(named)) => {
          let key = named
            .name()
            .ok()
            .map_or_else(String::new, |name| name_text(&name));
          let value_node = named.value().ok();
          let value = match value_node
            .clone()
            .and_then(|node| capture_hole_range(&node))
          {
            Some(hole_range) => {
              holes.push((args.len(), hole_range));
              self.push_expr(Expr::Name("$capture".to_owned()), hole_range)
            },
            None => match value_node {
              Some(node) => self.lower_captured(&node),
              None => self.lower_required_expr(None, range),
            },
          };
          args.push(CallArg::Named { key, value });
        },
        Err(_) => args.push(CallArg::Positional(self.unsupported_expr(
          "bogus expressions".to_owned(),
          range,
          true,
        ))),
      }
    }
    (args, holes)
  }

  fn lower_record(
    &mut self,
    record: &togi_syntax::TogiRecordExpression,
    range: TextRange,
  ) -> ExprId {
    // A `_` nested in a record field is not captured by an outer lift
    // site (ADR-0008); it keeps its ordinary unresolved-name error.
    self.with_capture_boundary(|this| this.lower_record_inner(record, range))
  }

  fn lower_record_inner(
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
          fields.push(RecordField::Field { key, value });
        },
        Ok(AnyTogiRecordMember::TogiShorthandRecordField(field)) => {
          let name = field
            .name()
            .ok()
            .map_or_else(String::new, |name| name_text(&name));
          let value = self.push_expr(Expr::Name(name.clone()), field.range());
          fields.push(RecordField::Field { key: name, value });
        },
        Ok(AnyTogiRecordMember::TogiSpreadExpression(spread)) => {
          let value = self.lower_required_expr(spread.argument().ok(), range);
          fields.push(RecordField::Spread(value));
        },
        Err(_) => fields.push(RecordField::Field {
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
    self.with_capture_boundary(|this| this.lower_template_inner(template, range))
  }

  fn lower_template_inner(
    &mut self,
    template: &togi_syntax::TogiTemplateExpression,
    range: TextRange,
  ) -> ExprId {
    let head_token = template.head().ok();
    let head = head_token
      .as_ref()
      .map_or_else(String::new, |token| token.text_trimmed().to_owned());
    // A `'''…'''` template: its chunks use `'''` delimiters and the closing
    // line's indentation comes out of every line (ADR-0008).
    let multiline = head_token
      .as_ref()
      .is_some_and(|token| token.kind() == togi_syntax::TogiSyntaxKind::TOGI_MULTILINE_STRING_HEAD);
    let mut quasis = vec![if multiline {
      decode_multiline_head(&head)
    } else {
      decode_template_head(&head)
    }];
    let mut exprs = Vec::new();
    // Source range of each chunk token, for multi-line indentation errors.
    let mut chunk_ranges: Vec<(TextRange, usize)> =
      vec![head_token.as_ref().map_or((range, 0), |token| {
        (token.text_range(), if multiline { 3 } else { 1 })
      })];
    let list = template.elements();
    for element in &list {
      let expr = self.lower_required_expr(element.expression().ok(), range);
      exprs.push(expr);
      let chunk_token = element.chunk().ok();
      let chunk = chunk_token
        .as_ref()
        .map_or_else(String::new, |token| token.text_trimmed().to_owned());
      if let Some(token) = &chunk_token {
        chunk_ranges.push((token.text_range(), 1));
      }
      // The tail chunk ends at the closing quote; middles end at `{`.
      quasis.push(if multiline {
        if chunk.ends_with("'''") {
          decode_multiline_tail(&chunk)
        } else {
          decode_template_middle(&chunk)
        }
      } else if chunk.ends_with('\'') || chunk.ends_with('"') {
        decode_template_tail(&chunk)
      } else {
        decode_template_middle(&chunk)
      });
    }
    if multiline {
      let (dedented, errors) = dedent_quasis(&quasis);
      quasis = dedented;
      for (quasi, position) in errors {
        let range = chunk_ranges
          .get(quasi)
          .map_or(range, |(chunk_range, content_start)| {
            approximate_range(*chunk_range, *content_start, position)
          });
        self.diagnostics.push(Diagnostic::new(
          MULTILINE_INDENT_CODE,
          "this line does not start with the indentation of the closing `'''`",
          range,
        ));
      }
    }
    self.push_expr(Expr::Template { quasis, exprs }, range)
  }

  /// Lowers a JSX element (or, with `name`/`attributes` absent, keeps it
  /// quietly unsupported for a bogus opening tag).
  fn lower_jsx_element(
    &mut self,
    opening: Option<togi_syntax::TogiJsxOpeningElement>,
    children: &togi_syntax::TogiJsxChildList,
    range: TextRange,
  ) -> ExprId {
    self.with_capture_boundary(|this| {
      let Some(opening) = opening else {
        return this.unsupported_expr("bogus expressions".to_owned(), range, true);
      };
      let tag = opening.name().ok().map_or_else(
        || JsxTag::Intrinsic(String::new()),
        |name| this.lower_jsx_tag(&name),
      );
      let attributes = this.lower_jsx_attributes(&opening.attributes(), range);
      let children = this.lower_jsx_children(children);
      this.push_expr(
        Expr::Jsx {
          tag,
          attributes,
          children,
        },
        range,
      )
    })
  }

  fn lower_jsx_self_closing(
    &mut self,
    element: &togi_syntax::TogiJsxSelfClosingElementExpression,
    range: TextRange,
  ) -> ExprId {
    self.with_capture_boundary(|this| {
      let tag = element.name().ok().map_or_else(
        || JsxTag::Intrinsic(String::new()),
        |name| this.lower_jsx_tag(&name),
      );
      let attributes = this.lower_jsx_attributes(&element.attributes(), range);
      // The attribute list slot can be missing on a bogus node; the
      // generated accessor already tolerates that.
      this.push_expr(
        Expr::Jsx {
          tag,
          attributes,
          children: Vec::new(),
        },
        range,
      )
    })
  }

  /// A JSX tag: a member chain or a `PascalCase` name is a component
  /// (a value reference); anything else is an intrinsic string tag.
  fn lower_jsx_tag(&mut self, name: &AnyTogiJsxTagName) -> JsxTag {
    match name {
      AnyTogiJsxTagName::TogiJsxMemberName(_) => self.lower_jsx_tag_expr(name).map_or_else(
        || JsxTag::Intrinsic(jsx_tag_name_text(name)),
        JsxTag::Component,
      ),
      AnyTogiJsxTagName::TogiJsxNamespaceName(_) => JsxTag::Intrinsic(jsx_tag_name_text(name)),
      AnyTogiJsxTagName::TogiJsxName(jsx_name) => {
        let text = jsx_name
          .value_token()
          .map_or_else(|_| String::new(), |token| token.text_trimmed().to_owned());
        if text.chars().next().is_some_and(char::is_uppercase) {
          let range = jsx_name.range();
          JsxTag::Component(self.push_expr(Expr::Name(text), range))
        } else {
          JsxTag::Intrinsic(text)
        }
      },
    }
  }

  /// The value expression of a component tag (`UI.Card` →
  /// `Member { Name("UI"), "Card" }`); `None` when a namespace name
  /// appears inside the chain (an intrinsic tag instead).
  fn lower_jsx_tag_expr(&mut self, name: &AnyTogiJsxTagName) -> Option<ExprId> {
    match name {
      AnyTogiJsxTagName::TogiJsxName(jsx_name) => {
        let text = jsx_name.value_token().ok()?.text_trimmed().to_owned();
        Some(self.push_expr(Expr::Name(text), jsx_name.range()))
      },
      AnyTogiJsxTagName::TogiJsxMemberName(member) => {
        let object = self.lower_jsx_tag_expr(&member.object().ok()?)?;
        let member_name = jsx_name_text(&member.member().ok()?);
        let range = member.range();
        Some(self.push_expr(
          Expr::Member {
            object,
            name: member_name,
          },
          range,
        ))
      },
      AnyTogiJsxTagName::TogiJsxNamespaceName(_) => None,
    }
  }

  fn lower_jsx_attributes(
    &mut self,
    list: &togi_syntax::TogiJsxAttributeList,
    range: TextRange,
  ) -> Vec<JsxAttribute> {
    let mut attributes = Vec::new();
    for attribute in list {
      match attribute {
        AnyTogiJsxAttribute::TogiJsxSpreadAttribute(spread) => {
          let value = self.lower_required_expr(spread.argument(), range);
          attributes.push(JsxAttribute::Spread(value));
        },
        AnyTogiJsxAttribute::TogiJsxAttribute(attribute) => {
          let key = attribute
            .name()
            .ok()
            .map_or_else(String::new, |name| jsx_tag_name_text(&name));
          let attr_range = attribute.range();
          let value = match attribute.initializer() {
            // A shorthand boolean attribute (`<input disabled />`).
            None => self.push_expr(Expr::BooleanLiteral(true), attr_range),
            Some(initializer) => match initializer.value() {
              Ok(AnyTogiJsxAttributeValue::TogiJsxString(string)) => {
                let text = string.value_token().map_or_else(
                  |_| String::new(),
                  |token| decode_jsx_string(token.text_trimmed()),
                );
                self.push_expr(Expr::StringLiteral(text), string.range())
              },
              Ok(AnyTogiJsxAttributeValue::TogiJsxExpressionAttributeValue(value)) =>
                self.lower_required_expr(value.expression().ok(), attr_range),
              Ok(AnyTogiJsxAttributeValue::TogiStringLiteralExpression(literal)) =>
                self.lower_expr(&AnyTogiExpression::TogiStringLiteralExpression(literal)),
              Ok(AnyTogiJsxAttributeValue::TogiTemplateExpression(template)) =>
                self.lower_expr(&AnyTogiExpression::TogiTemplateExpression(template)),
              Ok(AnyTogiJsxAttributeValue::TogiJsxElementExpression(element)) =>
                self.lower_expr(&AnyTogiExpression::TogiJsxElementExpression(element)),
              Ok(AnyTogiJsxAttributeValue::TogiJsxFragmentExpression(fragment)) =>
                self.lower_expr(&AnyTogiExpression::TogiJsxFragmentExpression(fragment)),
              Ok(AnyTogiJsxAttributeValue::TogiJsxSelfClosingElementExpression(element)) => self
                .lower_expr(&AnyTogiExpression::TogiJsxSelfClosingElementExpression(
                  element,
                )),
              Err(_) => self.unsupported_expr("bogus expressions".to_owned(), attr_range, true),
            },
          };
          attributes.push(JsxAttribute::Field { key, value });
        },
      }
    }
    attributes
  }

  fn lower_jsx_children(&mut self, list: &togi_syntax::TogiJsxChildList) -> Vec<ExprId> {
    let mut children = Vec::new();
    for child in list {
      match child {
        AnyTogiJsxChild::TogiJsxText(text) => {
          let raw = text
            .value_token()
            .map_or_else(|_| String::new(), |token| token.text_trimmed().to_owned());
          let cleaned = decode_jsx_entities(&clean_jsx_text(&raw));
          if !cleaned.is_empty() {
            let text_range = text.range();
            children.push(self.push_expr(Expr::StringLiteral(cleaned), text_range));
          }
        },
        AnyTogiJsxChild::TogiJsxExpressionChild(expression_child) => {
          // An empty container (`{}` / a comment container) adds no child.
          if let Some(expression) = expression_child.expression() {
            children.push(self.lower_expr(&expression));
          }
        },
        AnyTogiJsxChild::TogiJsxElementExpression(element) => {
          children.push(self.lower_expr(&AnyTogiExpression::TogiJsxElementExpression(element)));
        },
        AnyTogiJsxChild::TogiJsxFragmentExpression(fragment) => {
          children.push(self.lower_expr(&AnyTogiExpression::TogiJsxFragmentExpression(fragment)));
        },
        AnyTogiJsxChild::TogiJsxSelfClosingElementExpression(element) => {
          children.push(
            self.lower_expr(&AnyTogiExpression::TogiJsxSelfClosingElementExpression(
              element,
            )),
          );
        },
      }
    }
    children
  }

  fn lower_match(
    &mut self,
    match_expr: &togi_syntax::TogiMatchExpression,
    range: TextRange,
  ) -> ExprId {
    // A `match` is a capture boundary (ADR-0008): a `_` in its subject,
    // guards or arms never lifts an expression outside it. A subjectless
    // match reaches here only outside a pipe (the parser already
    // diagnosed it), so its subject stays quietly unsupported.
    self.with_capture_boundary(|this| {
      let subject = match match_expr.subject() {
        Some(subject) => this.lower_expr(&subject),
        None => this.unsupported_expr("bogus expressions".to_owned(), range, true),
      };
      this.lower_match_arms(match_expr, subject, range)
    })
  }

  /// Lowers a `match` whose subject is already lowered (its own, or the
  /// left side of `expr |> match { … }`).
  fn lower_match_arms(
    &mut self,
    match_expr: &togi_syntax::TogiMatchExpression,
    subject: ExprId,
    range: TextRange,
  ) -> ExprId {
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

  fn lower_handle(
    &mut self,
    handle: &togi_syntax::TogiHandleExpression,
    range: TextRange,
  ) -> ExprId {
    self.with_capture_boundary(|this| this.lower_handle_inner(handle, range))
  }

  fn lower_handle_inner(
    &mut self,
    handle: &togi_syntax::TogiHandleExpression,
    range: TextRange,
  ) -> ExprId {
    let expr = self.lower_required_expr(handle.expression().ok(), range);
    let mut clauses = Vec::new();
    // Manual child scan (see `lower_effect_header`): the generated
    // list accessor panics on a mutated CST whose list slot holds a
    // non-list node.
    let clause_nodes: Vec<_> = handle
      .syntax()
      .children()
      .find(|child| child.kind() == togi_syntax::TogiSyntaxKind::TOGI_HANDLER_CLAUSE_LIST)
      .map_or_else(Vec::new, |list| list.children().collect());
    for clause_node in &clause_nodes {
      let Some(clause) = AnyTogiHandlerClause::cast(clause_node.clone()) else {
        continue;
      };
      let (params, body_node, op_name) = match &clause {
        AnyTogiHandlerClause::TogiOperationClause(clause) => (
          clause.parameters().ok(),
          clause.body().ok(),
          Some(
            clause
              .name()
              .ok()
              .map_or_else(String::new, |name| name_text(&name)),
          ),
        ),
        AnyTogiHandlerClause::TogiReturnClause(clause) =>
          (clause.parameters().ok(), clause.body().ok(), None),
      };
      let (params, _) = params.map_or_else(
        || (Vec::new(), Vec::new()),
        |parameters| lower_params(&parameters, &mut self.types),
      );
      let body = match body_node {
        Some(AnyTogiArmBody::TogiBlockExpression(block)) => self.lower_block_expr(&block),
        Some(AnyTogiArmBody::AnyTogiExpression(body_expr)) => self.lower_expr(&body_expr),
        None => self.unsupported_expr("bogus expressions".to_owned(), range, true),
      };
      clauses.push(match op_name {
        Some(name) => HandlerClause::Operation { name, params, body },
        None => HandlerClause::Return { params, body },
      });
    }
    self.push_expr(Expr::Handle { expr, clauses }, range)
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

  #[allow(
    clippy::too_many_lines,
    reason = "one arm per expression kind, each lowering into the arena"
  )]
  fn lower_expr(&mut self, expr: &AnyTogiExpression) -> ExprId {
    let range = expr.range();
    match expr {
      AnyTogiExpression::TogiNumberLiteralExpression(literal) => match literal.value_token().ok() {
        Some(token) => self.push_expr(Expr::NumberLiteral(token.text_trimmed().to_owned()), range),
        None => self.unsupported_expr("bogus expressions".to_owned(), range, true),
      },
      AnyTogiExpression::TogiStringLiteralExpression(literal) => match literal.value().ok() {
        Some(token) => {
          let (value, errors) =
            decode_string_literal_inner(token.text_trimmed(), token.text_range());
          for error_range in errors {
            self.diagnostics.push(Diagnostic::new(
              MULTILINE_INDENT_CODE,
              "this line does not start with the indentation of the closing `'''`",
              error_range,
            ));
          }
          self.push_expr(Expr::StringLiteral(value), range)
        },
        None => self.unsupported_expr("bogus expressions".to_owned(), range, true),
      },
      AnyTogiExpression::TogiPathExpression(path) => self.lower_path(path, range, false),
      AnyTogiExpression::TogiClosureExpression(closure) => self.lower_closure(closure, range),
      AnyTogiExpression::TogiMemberExpression(member) => self.lower_member(member, range, false),
      AnyTogiExpression::TogiBooleanLiteralExpression(literal) => match literal.value().ok() {
        Some(token) => self.push_expr(Expr::BooleanLiteral(token.text_trimmed() == "true"), range),
        None => self.unsupported_expr("bogus expressions".to_owned(), range, true),
      },
      AnyTogiExpression::TogiParenthesizedExpression(paren) => match paren.expression().ok() {
        Some(inner) => self.lower_expr(&inner),
        None => self.unsupported_expr("bogus expressions".to_owned(), range, true),
      },
      AnyTogiExpression::TogiReturnExpression(_)
      | AnyTogiExpression::TogiBreakExpression(_)
      | AnyTogiExpression::TogiContinueExpression(_) => self.lower_never_expr(expr, range),
      AnyTogiExpression::TogiBinaryExpression(binary) => self.lower_binary(binary, range),
      AnyTogiExpression::TogiUnaryExpression(unary) => self.lower_unary(unary, range),
      AnyTogiExpression::TogiArrayExpression(array) => self.lower_array(array, range),
      AnyTogiExpression::TogiTupleExpression(tuple) => self.lower_tuple(tuple, range),
      AnyTogiExpression::TogiRecordExpression(record) => self.lower_record(record, range),
      AnyTogiExpression::TogiTemplateExpression(template) => self.lower_template(template, range),
      AnyTogiExpression::TogiIfExpression(if_expr) => self.lower_if(if_expr, range),
      AnyTogiExpression::TogiPipeExpression(pipe) => self.lower_pipe(pipe, range),
      AnyTogiExpression::TogiComposeExpression(compose) => self.lower_compose(compose, range),
      AnyTogiExpression::TogiRangeExpression(_)
      | AnyTogiExpression::TogiSpreadExpression(_)
      | AnyTogiExpression::TogiCastExpression(_) => self.lower_special_expr(expr, range),
      AnyTogiExpression::TogiNewExpression(new_expr) => self.with_capture_boundary(|this| {
        let callee = this.lower_required_expr(new_expr.callee().ok(), range);
        let args = new_expr
          .arguments()
          .ok()
          .map_or_else(Vec::new, |arguments| {
            this.lower_arguments(&arguments, range)
          });
        this.push_expr(Expr::New { callee, args }, range)
      }),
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
      AnyTogiExpression::TogiJsxElementExpression(element) =>
        self.lower_jsx_element(element.opening_tag().ok(), &element.children(), range),
      AnyTogiExpression::TogiJsxFragmentExpression(fragment) =>
        self.with_capture_boundary(|this| {
          let children = this.lower_jsx_children(&fragment.children());
          this.push_expr(
            Expr::Jsx {
              tag: JsxTag::Fragment,
              attributes: Vec::new(),
              children,
            },
            range,
          )
        }),
      AnyTogiExpression::TogiJsxSelfClosingElementExpression(element) =>
        self.lower_jsx_self_closing(element, range),
      AnyTogiExpression::TogiCallExpression(call) => self.lower_call(call, range, None),
      AnyTogiExpression::TogiHandleExpression(handle) => self.lower_handle(handle, range),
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

  /// Ranges as values (`(0..5).map(…)`; `for` iterables lower ranges
  /// elsewhere), spreads and `as` casts in `unsafe` (the value
  /// itself, ADR-0004/0008).
  fn lower_special_expr(&mut self, expr: &AnyTogiExpression, range: TextRange) -> ExprId {
    match expr {
      AnyTogiExpression::TogiRangeExpression(range_expr) => {
        let start = self.lower_required_expr(range_expr.start().ok(), range);
        let end = self.lower_required_expr(range_expr.end().ok(), range);
        let inclusive = range_expr
          .operator()
          .is_ok_and(|token| token.text_trimmed() == "..=");
        self.push_expr(
          Expr::Range {
            start,
            end,
            inclusive,
          },
          range,
        )
      },
      AnyTogiExpression::TogiSpreadExpression(spread) => {
        let argument = self
          .with_capture_boundary(|this| this.lower_required_expr(spread.argument().ok(), range));
        self.push_expr(Expr::Spread(argument), range)
      },
      AnyTogiExpression::TogiCastExpression(cast) => match cast.argument().ok() {
        Some(argument) => self.lower_expr(&argument),
        None => self.unsupported_expr("bogus expressions".to_owned(), range, true),
      },
      _ => self.unsupported_expr("bogus expressions".to_owned(), range, true),
    }
  }

  /// `return`/`break`/`continue` as `Never` expressions, with the same
  /// context checks as the statement forms.
  fn lower_never_expr(&mut self, expr: &AnyTogiExpression, range: TextRange) -> ExprId {
    match expr {
      AnyTogiExpression::TogiReturnExpression(ret) => {
        self.check_in_function(range);
        let value = ret.value().map(|inner| self.lower_expr(&inner));
        self.push_expr(Expr::Return(value), range)
      },
      AnyTogiExpression::TogiBreakExpression(_) => {
        self.check_in_loop(range, "break");
        self.push_expr(Expr::Break, range)
      },
      AnyTogiExpression::TogiContinueExpression(_) => {
        self.check_in_loop(range, "continue");
        self.push_expr(Expr::Continue, range)
      },
      _ => self.unsupported_expr("bogus expressions".to_owned(), range, true),
    }
  }

  /// Lowers a pipe. `x |> f(a, _)`: the piped value takes the hole
  /// (ticket 03), emitted as the plain call `f(a, x)` with no closure.
  /// `x |> match { … }`: the left side becomes the match subject
  /// (ADR-0008). `x |> _.field`: a `_` in the right side lifts that pipe
  /// segment to `$capture => …`, applied to the left side as any pipe.
  fn lower_pipe(&mut self, pipe: &togi_syntax::TogiPipeExpression, range: TextRange) -> ExprId {
    let left = self.lower_required_expr(pipe.left().ok(), range);
    match pipe.right().ok() {
      Some(AnyTogiExpression::TogiMatchExpression(match_expr))
        if match_expr.subject().is_none() =>
        self.lower_match_arms(&match_expr, left, range),
      Some(AnyTogiExpression::TogiCallExpression(call)) if call_hole_count(&call) > 0 =>
        self.lower_call(&call, range, Some(left)),
      Some(right) => {
        let (value, holes) = self.with_capture_frame(|this| this.lower_expr(&right));
        let right_id = if holes.is_empty() {
          value
        } else {
          let hole_range = holes[0];
          self.check_capture_holes(&holes);
          self.wrap_capture(value, right.range(), hole_range)
        };
        self.push_expr(
          Expr::Pipe {
            left,
            right: right_id,
          },
          range,
        )
      },
      None => {
        let right = self.unsupported_expr("bogus expressions".to_owned(), range, true);
        self.push_expr(Expr::Pipe { left, right }, range)
      },
    }
  }

  /// Lowers `f >> g` (ADR-0008) to the closure `$x => g(f($x))`: two
  /// ordinary calls inside a synthetic closure, so type inference,
  /// effect evidence, constructor/method values and codegen all see the
  /// calls they already understand. A `_` in an operand lifts that
  /// operand to its own `$capture` closure first (never an outer lift
  /// site's frame), so `_.text >> trim` as a call argument composes the
  /// lifted operand with no second wrapping around the composition.
  fn lower_compose(&mut self, compose: &TogiComposeExpression, range: TextRange) -> ExprId {
    let left_node = compose.left().ok();
    let right_node = compose.right().ok();
    // Each operand is its own lift site: a `_` in an operand makes that
    // operand the closure `$capture => <operand>` first, and only then
    // is it composed — `_.trim() >> lower` is `(x => x.trim()) >> lower`,
    // not a call of the string the operand produces.
    self.capture_frames.push(Vec::new());
    let left = self.lower_required_expr(left_node.clone(), range);
    let left_holes = self.capture_frames.pop().unwrap_or_default();
    let left = if left_holes.is_empty() {
      left
    } else {
      let hole_range = left_holes[0];
      self.check_capture_holes(&left_holes);
      let operand_range = left_node.as_ref().map_or(range, AstNode::range);
      self.wrap_capture(left, operand_range, hole_range)
    };
    self.capture_frames.push(Vec::new());
    let right = self.lower_required_expr(right_node.clone(), range);
    let right_holes = self.capture_frames.pop().unwrap_or_default();
    let right = if right_holes.is_empty() {
      right
    } else {
      let hole_range = right_holes[0];
      self.check_capture_holes(&right_holes);
      let operand_range = right_node.as_ref().map_or(range, AstNode::range);
      self.wrap_capture(right, operand_range, hole_range)
    };
    let param_range = left_node.as_ref().map_or(range, AstNode::range);
    let capture = self.push_expr(Expr::Name("$capture".to_owned()), param_range);
    let inner = self.push_expr(
      Expr::Call {
        callee: left,
        args: vec![CallArg::Positional(capture)],
        type_args: Vec::new(),
        brace_fields: false,
      },
      range,
    );
    let outer = self.push_expr(
      Expr::Call {
        callee: right,
        args: vec![CallArg::Positional(inner)],
        type_args: Vec::new(),
        brace_fields: false,
      },
      range,
    );
    let id = self.push_expr(
      Expr::Closure {
        params: vec![Param {
          name: "$capture".to_owned(),
          mutable: false,
          ty: None,
          pattern: None,
          pattern_text: None,
        }],
        return_type: None,
        effects: None,
        body: outer,
      },
      range,
    );
    self.closure_param_ranges[id.index()] = vec![param_range];
    id
  }

  /// Lowers a call, applying capture (ticket 03): with a `_` hole and
  /// no pipe replacement the call becomes a one-parameter closure
  /// over `$capture` (the other arguments then evaluate on each
  /// call, as in Gleam's desugaring); with a pipe replacement the
  /// piped value takes the hole's place and the call stays a call.
  fn lower_call(
    &mut self,
    call: &togi_syntax::TogiCallExpression,
    range: TextRange,
    hole_replacement: Option<ExprId>,
  ) -> ExprId {
    let Some(callee) = call.callee().ok() else {
      return self.unsupported_expr("bogus expressions".to_owned(), range, true);
    };
    // Neutral: the callee is an ordinary expression and named arguments
    // are preserved; resolution classifies constructor calls. Turbofish
    // type arguments on a member/path callee are lowered into the call
    // (emission erases them); anywhere else they stay unsupported.
    let callee_range = callee.range();
    let (callee, type_args) = match &callee {
      AnyTogiExpression::TogiMemberExpression(member) => {
        let type_args = self.lower_turbofish(member.type_arguments());
        (self.lower_member(member, callee_range, true), type_args)
      },
      AnyTogiExpression::TogiPathExpression(path) => {
        let type_args = self.lower_turbofish(path.type_arguments());
        (self.lower_path(path, callee_range, true), type_args)
      },
      _ => (self.lower_expr(&callee), Vec::new()),
    };
    let (mut args, holes) = call.arguments().ok().map_or_else(
      || (Vec::new(), Vec::new()),
      |arguments| self.lower_call_arguments(&arguments, range),
    );
    if holes.len() > 1 {
      self.diagnostics.push(Diagnostic::new(
        MULTIPLE_CAPTURES_CODE,
        "multiple `_` captures in one call: a call can capture at most one argument",
        holes[1].1,
      ));
    }
    if let Some(replacement) = hole_replacement
      && !holes.is_empty()
    {
      for (index, _) in &holes {
        match &mut args[*index] {
          CallArg::Positional(value) | CallArg::Spread(value) | CallArg::Named { value, .. } => {
            *value = replacement;
          },
        }
      }
    }
    let brace_fields = call
      .arguments()
      .is_ok_and(|arguments| brace_delimited(arguments.syntax().first_token().map(|t| t.kind())));
    let call_id = self.push_expr(
      Expr::Call {
        callee,
        args,
        type_args,
        brace_fields,
      },
      range,
    );
    if hole_replacement.is_some() || holes.is_empty() {
      return call_id;
    }
    let id = self.push_expr(
      Expr::Closure {
        params: vec![Param {
          name: "$capture".to_owned(),
          mutable: false,
          ty: None,
          pattern: None,
          pattern_text: None,
        }],
        return_type: None,
        effects: None,
        body: call_id,
      },
      range,
    );
    self.closure_param_ranges[id.index()] = vec![holes[0].1];
    id
  }

  /// Lowers turbofish type arguments (`::<A, B>`) into the body's type
  /// arena, in written order.
  fn lower_turbofish(&mut self, turbofish: Option<togi_syntax::TogiTurbofish>) -> Vec<TypeId> {
    let Some(arguments) = turbofish.and_then(|turbofish| turbofish.arguments().ok()) else {
      return Vec::new();
    };
    let list = arguments.items();
    let mut lowered = Vec::new();
    for argument in (&list).into_iter().flatten() {
      lowered.push(self.types.lower_type(&argument));
    }
    lowered
  }

  fn lower_member(
    &mut self,
    member: &togi_syntax::TogiMemberExpression,
    range: TextRange,
    allow_turbofish: bool,
  ) -> ExprId {
    if !allow_turbofish && member.type_arguments().is_some() {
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
    self.with_capture_boundary(|this| this.lower_array_inner(array, range))
  }

  fn lower_array_inner(
    &mut self,
    array: &togi_syntax::TogiArrayExpression,
    range: TextRange,
  ) -> ExprId {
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
    self.with_capture_boundary(|this| this.lower_tuple_inner(tuple, range))
  }

  fn lower_tuple_inner(
    &mut self,
    tuple: &togi_syntax::TogiTupleExpression,
    range: TextRange,
  ) -> ExprId {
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
    // An arrow closure declares no return type or effect row
    // (ADR-0008): its type is inferred, so `return_type` stays `None`.
    let (mut params, param_ranges) = match closure.parameters() {
      Ok(AnyTogiClosureParameters::TogiParameters(parameters)) =>
        lower_params(&parameters, &mut self.types),
      Ok(AnyTogiClosureParameters::TogiParameter(parameter)) => {
        let (param, param_range) = lower_parameter(&parameter, &mut self.types, 0);
        (vec![param], vec![param_range])
      },
      Err(_) => (Vec::new(), Vec::new()),
    };
    let syntax_params = match closure.parameters() {
      Ok(AnyTogiClosureParameters::TogiParameters(parameters)) =>
        syntax_parameters(Some(parameters)),
      Ok(AnyTogiClosureParameters::TogiParameter(parameter)) => vec![parameter],
      Err(_) => Vec::new(),
    };
    let param_lets = self.param_pattern_lets(&syntax_params, &mut params);
    self.fn_depth += 1;
    let outer_loop_depth = self.loop_depth;
    self.loop_depth = 0;
    // A closure body is a capture boundary (ADR-0008).
    let body = self.with_capture_boundary(|this| match closure.body().ok() {
      Some(AnyTogiArmBody::TogiBlockExpression(block)) => this.lower_block_expr(&block),
      Some(AnyTogiArmBody::AnyTogiExpression(expr)) => this.lower_expr(&expr),
      None => this.unsupported_expr("bogus expressions".to_owned(), range, true),
    });
    // Destructure pattern parameters at the top of the body: prepend to
    // a block body, or wrap an expression body in a one-statement block.
    let body = if param_lets.is_empty() {
      body
    } else {
      match self.exprs.get(body.index()).cloned() {
        Some(Expr::Block { statements, tail }) => {
          let mut all = param_lets;
          all.extend(statements);
          self.exprs[body.index()] = Expr::Block {
            statements: all,
            tail,
          };
          body
        },
        _ => self.push_expr(
          Expr::Block {
            statements: param_lets,
            tail: Some(body),
          },
          range,
        ),
      }
    };
    self.loop_depth = outer_loop_depth;
    self.fn_depth -= 1;
    let id = self.push_expr(
      Expr::Closure {
        params,
        return_type: None,
        effects: None,
        body,
      },
      range,
    );
    self.closure_param_ranges[id.index()] = param_ranges;
    id
  }

  fn lower_path(
    &mut self,
    path: &togi_syntax::TogiPathExpression,
    range: TextRange,
    allow_turbofish: bool,
  ) -> ExprId {
    if !allow_turbofish && path.type_arguments().is_some() {
      return self.unsupported_expr(
        "not supported yet: turbofish type arguments".to_owned(),
        range,
        false,
      );
    }
    let Some(segments) = path_segment_names(&path.segments()) else {
      return self.unsupported_expr("bogus expressions".to_owned(), range, true);
    };
    // A lone `_` with a capture frame open (a call argument, a pipe
    // segment, a composition operand) is the placeholder: it becomes
    // `$capture` and the innermost lift site wraps it in a closure.
    // With no frame open it stays the ordinary name `_`, unresolved as
    // before. A whole-argument `_` never reaches here (the call lowering
    // intercepts it), and a turbofished `_` is no placeholder.
    if segments.as_slice() == ["_"]
      && path.type_arguments().is_none()
      && let Some(frame) = self.capture_frames.last_mut()
    {
      frame.push(range);
      return self.push_expr(Expr::Name("$capture".to_owned()), range);
    }
    // Neutral: a single name stays a name and a `::` path stays a path;
    // resolution classifies constructors and numeric constants.
    match segments.as_slice() {
      [name] => self.push_expr(Expr::Name(name.clone()), range),
      [] => self.unsupported_expr("bogus expressions".to_owned(), range, true),
      _ => self.push_expr(Expr::Path(segments), range),
    }
  }
}

/// The names of a path's segments, or `None` for a bogus segment. A
/// `self` segment is the name `self` (a method's first parameter):
/// `self`, `self.x` and `self::name` lower like any other name path.
fn path_segment_names(list: &togi_syntax::TogiPathSegmentList) -> Option<Vec<String>> {
  let mut segments = Vec::new();
  for segment in list {
    match segment {
      Ok(AnyTogiPathSegment::TogiName(name)) => segments.push(name_text(&name)),
      Ok(AnyTogiPathSegment::TogiSelf(_)) => segments.push("self".to_owned()),
      Err(_) => return None,
    }
  }
  Some(segments)
}

/// Whether an argument expression is a capture hole: a whole `_`
/// (ticket 03), optionally parenthesized. A `_` nested inside a
/// larger argument, or under a spread, is not a hole.
fn capture_hole_range(expression: &AnyTogiExpression) -> Option<TextRange> {
  match expression {
    AnyTogiExpression::TogiPathExpression(path) if path.type_arguments().is_none() => {
      let segments = path.segments();
      let mut found = None;
      let mut count = 0_usize;
      for segment in &segments {
        count += 1;
        if let Ok(AnyTogiPathSegment::TogiName(name)) = segment
          && name_text(&name) == "_"
        {
          found = Some(expression.range());
        }
      }
      (count == 1).then_some(found).flatten()
    },
    AnyTogiExpression::TogiParenthesizedExpression(paren) => paren
      .expression()
      .ok()
      .and_then(|inner| capture_hole_range(&inner)),
    _ => None,
  }
}

/// How many capture holes a call's arguments carry (syntactic count,
/// for the pipe lowering decision).
fn call_hole_count(call: &togi_syntax::TogiCallExpression) -> usize {
  let Some(arguments) = call.arguments().ok() else {
    return 0;
  };
  let list = arguments.items();
  let mut holes = 0_usize;
  for argument in &list {
    match argument {
      Ok(AnyTogiArgument::AnyTogiExpression(arg)) =>
        if capture_hole_range(&arg).is_some() {
          holes += 1;
        },
      Ok(AnyTogiArgument::TogiNamedArgument(named)) => {
        if named
          .value()
          .is_ok_and(|value| capture_hole_range(&value).is_some())
        {
          holes += 1;
        }
      },
      Err(_) => {},
    }
  }
  holes
}

fn binary_op(text: &str) -> Option<BinaryOp> {
  Some(match text {
    "+" => BinaryOp::Add,
    "-" => BinaryOp::Subtract,
    "*" => BinaryOp::Multiply,
    "**" => BinaryOp::Power,
    "/" => BinaryOp::Divide,
    "%" => BinaryOp::Remainder,
    "<" => BinaryOp::LessThan,
    ">" => BinaryOp::GreaterThan,
    "<=" => BinaryOp::LessOrEqual,
    ">=" => BinaryOp::GreaterOrEqual,
    "==" | "===" => BinaryOp::Equal,
    "!=" | "!==" => BinaryOp::NotEqual,
    "&&" => BinaryOp::And,
    "||" => BinaryOp::Or,
    _ => return None,
  })
}

/// A record key: a name, or a string literal (decoded).
fn record_key_text(key: &AnyTogiRecordKey) -> String {
  match key {
    AnyTogiRecordKey::TogiName(name) => name_text(name),
    AnyTogiRecordKey::TogiStringLiteralExpression(literal) =>
      literal.value().ok().map_or_else(String::new, |token| {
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

/// Decodes a `'''…{` multi-line template head.
fn decode_multiline_head(raw: &str) -> String {
  let inner = raw.strip_prefix("'''").unwrap_or(raw);
  let inner = inner.strip_suffix('{').unwrap_or(inner);
  decode_escapes(inner)
}

/// Decodes a `}…'''` multi-line template tail.
fn decode_multiline_tail(raw: &str) -> String {
  let inner = raw.strip_prefix('}').unwrap_or(raw);
  let inner = inner.strip_suffix("'''").unwrap_or(inner);
  decode_escapes(inner)
}

/// Decodes a plain (interpolation-free) string literal token in any form:
/// `'…'` (escapes resolved), raw `r'…'` / `r#'…'#` (text as-is),
/// `'''…'''` (escapes resolved, common indentation removed) and
/// `r'''…'''` (text as-is, common indentation removed). An unknown escape
/// keeps the escaped character.
fn decode_string_literal(raw: &str) -> String {
  decode_string_literal_inner(raw, TextRange::empty(TextSize::from(0))).0
}

/// [`decode_string_literal`] plus the ranges of any multi-line lines that
/// are indented less than the closing `'''`, mapped into the token at
/// `range` (approximate past an escape sequence, where decoded and source
/// offsets drift).
fn decode_string_literal_inner(raw: &str, range: TextRange) -> (String, Vec<TextRange>) {
  if let Some(inner) = raw.strip_prefix("r'''") {
    let body = inner.strip_suffix("'''").unwrap_or(inner);
    let (quasis, errors) = dedent_quasis(&[body.to_owned()]);
    return (
      quasis.into_iter().next().unwrap_or_default(),
      indent_error_ranges(range, 4, errors),
    );
  }
  if let Some(inner) = raw.strip_prefix("'''") {
    let body = inner.strip_suffix("'''").unwrap_or(inner);
    let (quasis, errors) = dedent_quasis(&[decode_escapes(body)]);
    return (
      quasis.into_iter().next().unwrap_or_default(),
      indent_error_ranges(range, 3, errors),
    );
  }
  if let Some(rest) = raw.strip_prefix('r') {
    let hashes = rest
      .chars()
      .take_while(|character| *character == '#')
      .count();
    if rest[hashes ..].starts_with('\'') {
      let prefix_len = 1 + hashes + 1;
      let suffix_len = 1 + hashes;
      let body = if raw.len() >= prefix_len + suffix_len
        && raw.ends_with(&format!("'{}", "#".repeat(hashes)))
      {
        &raw[prefix_len .. raw.len() - suffix_len]
      } else if raw.len() >= prefix_len {
        &raw[prefix_len ..]
      } else {
        raw
      };
      return (body.to_owned(), Vec::new());
    }
  }
  let inner = if raw.len() >= 2
    && ((raw.starts_with('\'') && raw.ends_with('\''))
      || (raw.starts_with('"') && raw.ends_with('"')))
  {
    &raw[1 .. raw.len() - 1]
  } else {
    raw
  };
  (decode_escapes(inner), Vec::new())
}

/// Maps dedent error positions in the single decoded quasi of a plain
/// multi-line token back to source ranges inside that token.
fn indent_error_ranges(
  range: TextRange,
  content_start: usize,
  errors: Vec<(usize, usize)>,
) -> Vec<TextRange> {
  errors
    .into_iter()
    .map(|(_, position)| approximate_range(range, content_start, position))
    .collect()
}

/// The one-byte source range at `content_start + position` inside `chunk`,
/// clamped to the chunk.
fn approximate_range(chunk: TextRange, content_start: usize, position: usize) -> TextRange {
  let start = usize::from(chunk.start());
  let end = usize::from(chunk.end());
  let mut at = start + content_start + position;
  if at >= end {
    at = end.saturating_sub(1);
  }
  if at < start {
    at = start;
  }
  let size = |offset: usize| TextSize::try_from(offset).expect("sources are smaller than 4 GiB");
  TextRange::new(size(at), size((at + 1).min(end).max(at)))
}

/// Removes the common indentation of a `'''…'''` string (ADR-0008): the
/// indentation of the closing `'''` line, which is itself dropped along
/// with the line break before it, and one leading line break after the
/// opening `'''`. Lines are logical, across interpolation boundaries: an
/// interpolation in the middle of a line does not restart it, and a line
/// starting with an interpolation has no indentation of its own. Blank
/// lines are emptied without complaint. Returns the rewritten quasis and
/// the (quasi, byte position) of every non-blank line that does not start
/// with the closing indentation, for the caller to map to a range. The
/// first line is exempt when the opening `'''` is not followed by a line
/// break (there its text starts on the opening line itself).
fn dedent_quasis(quasis: &[String]) -> (Vec<String>, Vec<(usize, usize)>) {
  let mut items: Vec<DedentItem> = Vec::new();
  for (index, quasi) in quasis.iter().enumerate() {
    if index > 0 {
      items.push(DedentItem::Expr(index));
    }
    for (position, character) in quasi.char_indices() {
      items.push(DedentItem::Ch(index, position, character));
    }
  }
  let mut removed = vec![false; items.len()];
  let char_item = |items: &[DedentItem], quasi: usize, position: usize| {
    items
      .iter()
      .position(|item| matches!(item, DedentItem::Ch(q, p, _) if *q == quasi && *p == position))
  };
  let mut stripped_opening = false;
  if let Some(first) = quasis.first() {
    if first.starts_with("\r\n") {
      stripped_opening = true;
      if let Some(at) = char_item(&items, 0, 0) {
        removed[at] = true;
      }
      if let Some(at) = char_item(&items, 0, 1) {
        removed[at] = true;
      }
    } else if first.starts_with('\n') || first.starts_with('\r') {
      stripped_opening = true;
      if let Some(at) = char_item(&items, 0, 0) {
        removed[at] = true;
      }
    }
  }
  let indent = closing_indentation(&items, &mut removed);
  let errors = dedent_lines(&items, &mut removed, &indent, stripped_opening);
  let mut rewritten: Vec<String> = quasis.iter().map(|_| String::new()).collect();
  for (index, item) in items.iter().enumerate() {
    if removed[index] {
      continue;
    }
    if let DedentItem::Ch(quasi, _, character) = item {
      rewritten[*quasi].push(*character);
    }
  }
  (rewritten, errors)
}

/// One logical unit of a multi-line string while dedenting: a decoded
/// character (its quasi index and byte position in it) or an interpolation
/// boundary (the quasi index that follows it).
#[derive(Clone, Copy)]
enum DedentItem {
  Ch(usize, usize, char),
  Expr(usize),
}

/// The indentation of the closing `'''` line: the whitespace after the last
/// line break when nothing but whitespace follows it. Those items and the
/// line break before them are marked removed (the closing line is not
/// content); when other content shares the closing line there is no
/// indentation to remove.
fn closing_indentation(items: &[DedentItem], removed: &mut [bool]) -> Vec<char> {
  let Some(separator) = items
    .iter()
    .rposition(|item| matches!(item, DedentItem::Ch(_, _, '\n')))
  else {
    return Vec::new();
  };
  let suffix = &items[separator + 1 ..];
  if !suffix
    .iter()
    .all(|item| matches!(item, DedentItem::Ch(_, _, ' ' | '\t')))
  {
    return Vec::new();
  }
  let indent = suffix
    .iter()
    .filter_map(|item| match item {
      DedentItem::Ch(_, _, character) => Some(*character),
      DedentItem::Expr(_) => None,
    })
    .collect();
  removed[separator] = true;
  for slot in removed.iter_mut().skip(separator + 1) {
    *slot = true;
  }
  indent
}

/// Removes `indent` from the start of every non-blank line of `items`
/// (logical lines, across interpolation boundaries), emptying blank lines,
/// and returns the (quasi, byte position) of lines that do not start with
/// it. The first line is exempt when the opening `'''` was not followed by
/// a line break.
fn dedent_lines(
  items: &[DedentItem],
  removed: &mut [bool],
  indent: &[char],
  stripped_opening: bool,
) -> Vec<(usize, usize)> {
  let mut lines: Vec<Vec<usize>> = vec![Vec::new()];
  for (index, item) in items.iter().enumerate() {
    if removed[index] {
      continue;
    }
    match item {
      DedentItem::Ch(_, _, '\n') => lines.push(Vec::new()),
      _ => lines
        .last_mut()
        .expect("the first line always exists")
        .push(index),
    }
  }
  let mut errors = Vec::new();
  for (line_number, line) in lines.iter().enumerate() {
    if line_number == 0 && !stripped_opening {
      continue;
    }
    let mut content: &[usize] = line;
    // A `\r` before the line break belongs to the break, not the line.
    if content
      .last()
      .is_some_and(|&at| matches!(items[at], DedentItem::Ch(_, _, '\r')))
    {
      content = &content[.. content.len() - 1];
    }
    if content.is_empty() {
      continue;
    }
    let has_expr = content
      .iter()
      .any(|&at| matches!(items[at], DedentItem::Expr(_)));
    let blank = !has_expr
      && content
        .iter()
        .all(|&at| matches!(items[at], DedentItem::Ch(_, _, ' ' | '\t')));
    if blank {
      for &at in content {
        removed[at] = true;
      }
      continue;
    }
    if indent.is_empty() {
      continue;
    }
    let mut prefix_end = 0_usize;
    for &at in content {
      match items[at] {
        DedentItem::Ch(_, _, ' ' | '\t') => prefix_end += 1,
        _ => break,
      }
    }
    let matches_indent = prefix_end >= indent.len()
      && content[.. indent.len()].iter().enumerate().all(|(offset, &at)| {
        matches!(items[at], DedentItem::Ch(_, _, character) if character == indent[offset])
      });
    if matches_indent {
      for &at in &content[.. indent.len()] {
        removed[at] = true;
      }
    } else {
      let position = match items[content[0]] {
        DedentItem::Ch(quasi, position, _) => (quasi, position),
        DedentItem::Expr(next) => (next, 0),
      };
      errors.push(position);
    }
  }
  errors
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

const fn statement_label(stmt: &AnyTogiStatement) -> &'static str {
  match stmt {
    AnyTogiStatement::TogiBogusStatement(_)
    | AnyTogiStatement::TogiFnDeclaration(_)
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
    AnyTogiExpression::TogiFnClosureExpression(_) => "fn closures",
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
    | AnyTogiExpression::TogiCastExpression(_)
    | AnyTogiExpression::TogiComposeExpression(_)
    | AnyTogiExpression::TogiSpreadExpression(_)
    | AnyTogiExpression::TogiUnaryExpression(_)
    | AnyTogiExpression::TogiBreakExpression(_)
    | AnyTogiExpression::TogiContinueExpression(_)
    | AnyTogiExpression::TogiReturnExpression(_)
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
    assert_eq!(decode_string_literal(r#"'\r\0\"\}'"#), "\r\0\"}");
  }

  #[test]
  fn decodes_raw_and_multiline_strings() {
    // Raw strings keep their text exactly: no escapes, no interpolation.
    assert_eq!(decode_string_literal(r"r'a\n{x}'"), r"a\n{x}");
    assert_eq!(decode_string_literal(r"r#'it's'#"), "it's");
    assert_eq!(decode_string_literal(r"r##'a '# b'##"), "a '# b");
    // Multi-line strings lose the opening line break and the closing
    // indentation (blank lines are emptied, extra indentation stays).
    assert_eq!(decode_string_literal("'''\n  a\n  b\n  '''"), "a\nb");
    assert_eq!(
      decode_string_literal("'''\n  a\n\n    b\n  '''"),
      "a\n\n  b"
    );
    assert_eq!(decode_string_literal("r'''\n  a\\b\n  '''"), "a\\b");
    assert_eq!(decode_string_literal("'''\n  '''"), "");
    // Under-indented lines keep their text (and are reported in lowering).
    assert_eq!(decode_string_literal("'''\n  a\nbad\n  '''"), "a\nbad");
  }
}
