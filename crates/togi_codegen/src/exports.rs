use oxc_allocator::ArenaVec;
use oxc_ast::ast::{
  ExportDefaultDeclarationKind,
  ExportSpecifier,
  ImportOrExportKind,
  ModuleDeclaration,
  Statement,
};
use togi_db::Db;
use togi_hir::{self, Body, BodySourceMap, Item, ModuleItemTreeSourceMap};

use crate::emitter::{Emitter, span_of};

/// The relative `.tg` specifier naming `module` from a module at
/// `from_path` (both package-relative): `../` per directory to climb
/// past the common prefix, `./` when none.
pub fn relative_method_specifier(from_path: &str, module: &str) -> String {
  let mut from_parts: Vec<&str> = from_path.split('/').collect();
  from_parts.pop();
  let module_parts: Vec<&str> = module.split('/').collect();
  let mut common = 0_usize;
  while common < from_parts.len()
    && common < module_parts.len()
    && from_parts[common] == module_parts[common]
  {
    common += 1;
  }
  let mut spec = String::new();
  for _ in common .. from_parts.len() {
    spec.push_str("../");
  }
  spec.push_str(&module_parts[common ..].join("/"));
  if spec.starts_with('.') {
    spec
  } else {
    format!("./{spec}")
  }
}

impl<'a> Emitter<'a> {
  /// `export { … }` (local) and `export { … } from '…'` (ADR-0018),
  /// dropping type-only specifiers and specifiers already exported by
  /// their declaration under the same name.
  pub fn lower_export_named(
    &self,
    db: &dyn Db,
    item: &togi_hir::ExportNamedItem,
    tree: &togi_hir::ModuleItemTree,
    tree_map: &ModuleItemTreeSourceMap,
  ) -> Option<Statement<'a>> {
    let item_map = tree_map.item(item.id);
    let span = span_of(item_map.range);
    let target_exports = item
      .source
      .as_deref()
      .and_then(|source| self.target_exports(db, source));
    let mut specifiers = ArenaVec::new_in(&self.builder);
    for (specifier, range) in item.specifiers.iter().zip(&item_map.specifiers) {
      let spec_span = span_of(*range);
      let local = if item.source.is_none() {
        if !self.local_is_value(db, tree, &specifier.name) {
          continue;
        }
        let already_exported = tree.items.iter().any(|decl| match decl {
          Item::Function(decl) =>
            decl.exported && decl.name == specifier.name && specifier.exported() == specifier.name,
          _ => false,
        });
        if already_exported {
          continue;
        }
        let js = self.lookup(&specifier.name);
        self.module_export_name(spec_span, &js)
      } else {
        if let Some(exports) = &target_exports
          && (!exports.exports_value(&specifier.name)
            || item
              .source
              .as_deref()
              .is_some_and(|source| self.export_is_operation(db, source, &specifier.name)))
        {
          continue;
        }
        if item
          .source
          .as_deref()
          .is_some_and(|source| self.bare_export_is_erased_type(db, source, &specifier.name))
        {
          continue;
        }
        self.module_export_name(spec_span, &specifier.name)
      };
      specifiers.push(ExportSpecifier::new(
        spec_span,
        local,
        self.module_export_name(spec_span, specifier.exported()),
        ImportOrExportKind::Value,
        &self.builder,
      ));
    }
    if specifiers.is_empty() {
      return None;
    }
    let declaration = match &item.source {
      Some(source) => {
        let source_span = item_map.source.map_or(span, span_of);
        ModuleDeclaration::new_export_from_declaration(
          span,
          specifiers,
          self.source_literal(source_span, source),
          ImportOrExportKind::Value,
          None,
          &self.builder,
        )
      },
      None => ModuleDeclaration::new_export_named_declaration(
        span,
        specifiers,
        ImportOrExportKind::Value,
        &self.builder,
      ),
    };
    Some(Statement::from(declaration))
  }

  /// `export * from '…'` / `export * as ns from '…'`: JavaScript repeats
  /// the re-export itself, so only the specifier is rewritten.
  pub fn lower_export_all(
    &self,
    item: &togi_hir::ExportAllItem,
    tree_map: &ModuleItemTreeSourceMap,
  ) -> Option<Statement<'a>> {
    let item_map = tree_map.item(item.id);
    let span = span_of(item_map.range);
    let source_span = item_map.source.map_or(span, span_of);
    let exported = item
      .name
      .as_deref()
      .map(|name| self.module_export_name(span, name));
    let declaration = ModuleDeclaration::new_export_all_declaration(
      span,
      exported,
      self.source_literal(source_span, item.source.as_ref()?),
      None,
      ImportOrExportKind::Value,
      &self.builder,
    );
    Some(Statement::from(declaration))
  }

  /// `export default expr`: flattening statements for a complex
  /// expression precede the export declaration.
  pub fn lower_export_default(
    &mut self,
    item: &togi_hir::ExportDefaultItem,
    body: &Body,
    map: &BodySourceMap,
    tree_map: &ModuleItemTreeSourceMap,
  ) -> Vec<Statement<'a>> {
    let Some(tail) = body.tail else {
      return Vec::new();
    };
    let span = span_of(tree_map.item(item.id).range);
    let mut sink = Vec::new();
    let expression = self.lower_expr(body, map, tail, &mut sink);
    sink.push(Statement::from(
      ModuleDeclaration::new_export_default_declaration(
        span,
        ExportDefaultDeclarationKind::from(expression),
        &self.builder,
      ),
    ));
    sink
  }
}
