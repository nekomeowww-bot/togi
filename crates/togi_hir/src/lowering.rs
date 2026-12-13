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

use togi_db::{Db, Diagnostic, SourceFile};
use togi_syntax::{
  AnyTogiArgument,
  AnyTogiExpression,
  AnyTogiFunctionBody,
  AnyTogiImportSpecifiers,
  AnyTogiItem,
  AnyTogiPathSegment,
  AnyTogiPattern,
  AnyTogiStatement,
  AnyTogiType,
  AstNode,
  FileKind,
  TextRange,
  TextSize,
  TogiBlockExpression,
  TogiClosureExpression,
  TogiFieldList,
  TogiLetStatement,
  TogiModule,
  TogiName,
  TogiParameters,
  TogiTypeParameters,
};

use crate::{
  Body,
  BodySourceMap,
  BodyWithSourceMap,
  EnumItem,
  EnumVariant,
  Expr,
  ExprId,
  FnItem,
  ImportBinding,
  ImportBindingKind,
  ImportItem,
  Item,
  ItemId,
  ItemSourceMap,
  ModuleExports,
  ModuleItemTree,
  ModuleItemTreeSourceMap,
  ModuleItemTreeWithSourceMap,
  Param,
  Pattern,
  PatternId,
  Statement,
  StructItem,
  TopLevelItem,
  Type,
  TypeAliasItem,
  TypeField,
  TypeId,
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
      AnyTogiItem::TogiImportDeclaration(decl) =>
        lower_import(decl, id, &mut diagnostics, &mut map),
      AnyTogiItem::TogiLetStatement(_)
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

/// The names a module exports: `export fn` names, in declaration order.
#[salsa::tracked(returns(clone))]
pub fn module_exports(db: &dyn Db, file: SourceFile) -> ModuleExports {
  let tree = module_item_tree(db, file);
  let names = tree
    .items
    .iter()
    .filter_map(|item| match item {
      Item::Function(item) if item.exported => Some(item.name.clone()),
      _ => None,
    })
    .collect();
  ModuleExports { names }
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
pub fn module_diagnostics(db: &dyn Db, file: SourceFile) -> Vec<Diagnostic> {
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
  diagnostics.extend(crate::resolution::resolve_module(db, file).diagnostics);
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
  let fields = lower_opt_fields(decl.fields(), types);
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
  let mut variants = Vec::new();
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
    let fields = variant
      .fields()
      .map_or_else(Vec::new, |fields| lower_fields(&fields.fields(), types));
    variants.push(EnumVariant { name, fields });
  }
  Item::Enum(EnumItem {
    id,
    name: name_text(&name_node),
    exported: decl.export_token().is_some(),
    generic_params,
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

fn lower_import(
  decl: &togi_syntax::TogiImportDeclaration,
  id: ItemId,
  diagnostics: &mut Vec<Diagnostic>,
  map: &mut ItemSourceMap,
) -> Item {
  // Bindings are lowered now so resolution can use them; the diagnostic
  // keeps emission off until module resolution implements imports.
  diagnostics.push(Diagnostic::unsupported(
    "not supported yet: import declarations",
    decl.range(),
  ));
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
  let source = decl
    .source_clause()
    .and_then(|clause| clause.source().ok())
    .and_then(|literal| literal.value_token().ok())
    .map(|token| decode_string_literal(token.text_trimmed()));
  Item::Import(ImportItem {
    id,
    bindings,
    source,
  })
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
) -> Vec<TypeField> {
  fields.map_or_else(Vec::new, |fields| lower_fields(&fields.fields(), types))
}

fn lower_fields(list: &TogiFieldList, types: &mut TypeBuilder) -> Vec<TypeField> {
  let mut fields = Vec::new();
  for field in list {
    let Ok(field) = field else {
      continue;
    };
    let ty = match field.ty() {
      Ok(ty) => types.lower_type(&ty),
      Err(_) => types.push_unsupported("bogus types".to_owned(), field.range()),
    };
    fields.push(TypeField {
      name: field.name().map(|name| name_text(&name)),
      ty,
    });
  }
  fields
}

fn name_text(name: &TogiName) -> String {
  name
    .value_token()
    .ok()
    .map_or_else(String::new, |token| token.text_trimmed().to_owned())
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
        let fields = lower_fields(&record.fields(), self);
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

#[derive(Default)]
struct BodyBuilder {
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
        match (target, value) {
          (Some(target), Some(value)) => {
            let target = self.lower_expr(&target);
            let value = self.lower_expr(&value);
            Statement::Assign { target, value }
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
      other => {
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
    if stmt.else_clause().is_some() {
      let message = "not supported yet: let-else statements".to_owned();
      self
        .diagnostics
        .push(Diagnostic::unsupported(message.clone(), range));
      return Statement::Unsupported { message };
    }
    Statement::Let { pattern, init, ty }
  }

  fn lower_pattern(&mut self, pattern: &AnyTogiPattern) -> PatternId {
    let range = pattern.range();
    match pattern {
      AnyTogiPattern::TogiIdentifierPattern(identifier) => {
        let name = identifier
          .name()
          .ok()
          .map_or_else(String::new, |name| name_text(&name));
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
      AnyTogiPattern::TogiWildcardPattern(_) => self.push_pattern(Pattern::Wildcard, range),
      other => {
        let label = pattern_label(other);
        let message = format!("not supported yet: {label}");
        let lowered = Pattern::Unsupported {
          message: message.clone(),
        };
        if !matches!(other, AnyTogiPattern::TogiBogusPattern(_)) {
          self
            .diagnostics
            .push(Diagnostic::unsupported(message, range));
        }
        self.push_pattern(lowered, range)
      },
    }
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
      AnyTogiExpression::TogiMemberExpression(member) => {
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
      },
      AnyTogiExpression::TogiCallExpression(call) => {
        let Some(callee) = call.callee().ok() else {
          return self.unsupported_expr("bogus expressions".to_owned(), range, true);
        };
        let callee = self.lower_expr(&callee);
        let mut args = Vec::new();
        if let Ok(arguments) = call.arguments() {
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
        }
        self.push_expr(Expr::Call { callee, args }, range)
      },
      other => {
        let label = expr_label(other);
        let quiet = matches!(other, AnyTogiExpression::TogiBogusExpression(_));
        self.unsupported_expr(format!("not supported yet: {label}"), range, quiet)
      },
    }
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

  fn lower_path(&mut self, path: &togi_syntax::TogiPathExpression, range: TextRange) -> ExprId {
    if path.type_arguments().is_some() {
      return self.unsupported_expr(
        "not supported yet: turbofish type arguments".to_owned(),
        range,
        false,
      );
    }
    let list = path.segments();
    let mut segments: Vec<String> = Vec::new();
    for segment in &list {
      match segment {
        Ok(AnyTogiPathSegment::TogiName(name)) => segments.push(name_text(&name)),
        Ok(AnyTogiPathSegment::TogiSelf(_)) => {
          return self.unsupported_expr("not supported yet: self paths".to_owned(), range, false);
        },
        Err(_) => return self.unsupported_expr("bogus expressions".to_owned(), range, true),
      }
    }
    match segments.as_slice() {
      [name] => self.push_expr(Expr::Name(name.clone()), range),
      [] => self.unsupported_expr("bogus expressions".to_owned(), range, true),
      _ => self.unsupported_expr("not supported yet: paths with ::".to_owned(), range, false),
    }
  }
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
    AnyTogiItem::TogiEffectDeclaration(_) => "effect declarations",
    AnyTogiItem::TogiEffectAliasDeclaration(_) => "effect alias declarations",
    AnyTogiItem::TogiLetStatement(_)
    | AnyTogiItem::TogiExpressionStatement(_)
    | AnyTogiItem::TogiBogusItem(_) => "bogus items",
  }
}

const fn statement_label(stmt: &AnyTogiStatement) -> &'static str {
  match stmt {
    AnyTogiStatement::TogiAssignmentStatement(_) => "assignment statements",
    AnyTogiStatement::TogiReturnStatement(_) => "return statements",
    AnyTogiStatement::TogiForStatement(_) => "for statements",
    AnyTogiStatement::TogiWhileStatement(_) => "while statements",
    AnyTogiStatement::TogiBreakStatement(_) => "break statements",
    AnyTogiStatement::TogiContinueStatement(_) => "continue statements",
    AnyTogiStatement::TogiBogusStatement(_)
    | AnyTogiStatement::TogiLetStatement(_)
    | AnyTogiStatement::TogiExpressionStatement(_) => "bogus statements",
  }
}

const fn pattern_label(pattern: &AnyTogiPattern) -> &'static str {
  match pattern {
    AnyTogiPattern::TogiTuplePattern(_) => "tuple patterns",
    AnyTogiPattern::TogiVariantPattern(_) => "variant patterns",
    AnyTogiPattern::TogiRecordPattern(_) => "record patterns",
    AnyTogiPattern::TogiLiteralPattern(_) => "literal patterns",
    AnyTogiPattern::TogiRestPattern(_) => "rest patterns",
    AnyTogiPattern::TogiBogusPattern(_)
    | AnyTogiPattern::TogiWildcardPattern(_)
    | AnyTogiPattern::TogiIdentifierPattern(_) => "bogus patterns",
  }
}

const fn expr_label(expr: &AnyTogiExpression) -> &'static str {
  match expr {
    AnyTogiExpression::TogiArrayExpression(_) => "array expressions",
    AnyTogiExpression::TogiAwaitExpression(_) => "await expressions (.await)",
    AnyTogiExpression::TogiBinaryExpression(_) => "binary expressions",
    AnyTogiExpression::TogiBooleanLiteralExpression(_) => "boolean literals",
    AnyTogiExpression::TogiClosureExpression(_) => "closures",
    AnyTogiExpression::TogiHandleExpression(_) => "handle expressions",
    AnyTogiExpression::TogiIfExpression(_) => "if expressions",
    AnyTogiExpression::TogiIndexExpression(_) => "index expressions",
    AnyTogiExpression::TogiJsxElementExpression(_)
    | AnyTogiExpression::TogiJsxFragmentExpression(_)
    | AnyTogiExpression::TogiJsxSelfClosingElementExpression(_) => "JSX expressions",
    AnyTogiExpression::TogiMatchExpression(_) => "match expressions",
    AnyTogiExpression::TogiNewExpression(_) => "new expressions",
    AnyTogiExpression::TogiParenthesizedExpression(_) => "parenthesized expressions",
    AnyTogiExpression::TogiPipeClosureExpression(_) => "pipe closures",
    AnyTogiExpression::TogiPipeExpression(_) => "pipe expressions (|>)",
    AnyTogiExpression::TogiPropagateExpression(_) => "propagate expressions (?)",
    AnyTogiExpression::TogiRangeExpression(_) => "range expressions",
    AnyTogiExpression::TogiRecordExpression(_) => "record expressions",
    AnyTogiExpression::TogiTemplateExpression(_) => "string interpolation",
    AnyTogiExpression::TogiTryExpression(_) => "try expressions (.try)",
    AnyTogiExpression::TogiTupleExpression(_) => "tuple expressions",
    AnyTogiExpression::TogiUnaryExpression(_) => "unary expressions",
    AnyTogiExpression::TogiUnsafeExpression(_) => "unsafe blocks",
    AnyTogiExpression::TogiBogusExpression(_)
    | AnyTogiExpression::TogiCallExpression(_)
    | AnyTogiExpression::TogiMemberExpression(_)
    | AnyTogiExpression::TogiNumberLiteralExpression(_)
    | AnyTogiExpression::TogiPathExpression(_)
    | AnyTogiExpression::TogiStringLiteralExpression(_) => "bogus expressions",
  }
}

#[cfg(test)]
mod tests {
  use std::sync::{Arc, Mutex};

  use togi_db::SourceFile;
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
    let tree = crate::module_item_tree(&db, file);
    let item = tree.items[0].id();
    assert_eq!(param_names(&db, file, item), ["name"]);
    assert_eq!(module_exports(&db, file).names, ["greet"]);

    db.clear_log();
    // A comment above the function shifts every CST range below it but
    // changes no position-free HIR.
    file
      .set_text(&mut db)
      .to("// just a comment\nexport fn greet(name) = name\ngreet('x')\n".to_owned());

    assert_eq!(param_names(&db, file, item), ["name"]);
    assert_eq!(module_exports(&db, file).names, ["greet"]);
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
