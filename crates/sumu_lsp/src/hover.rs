//! Hover, definition and references for `sumu_lsp`.

use std::{collections::BTreeSet, fmt::Write as _};

use togi_hir::{
  ArrayPatternElement,
  Body,
  CallArg,
  Expr,
  ExprId,
  ForIterable,
  HandlerClause,
  IfCondition,
  Item,
  JsxTag,
  Param,
  Pattern,
  PatternId,
  RecordField,
  Statement,
};
use togi_syntax::TextRange;

use super::{
  server::{Document, Server},
  util::{
    LocalDef,
    SymbolLocation,
    byte_range_usize,
    item_name,
    lsp_range,
    uri_parent_path,
    word_at_offset,
  },
};
use crate::{
  json::{Json, object},
  position::identifier_at,
};

/// A top-level togi symbol identified by its defining file
/// (package-relative path) and exported name there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CanonicalSymbol {
  pub path: String,
  pub name: String,
}

impl Server {
  pub fn hover(&self, params: &Json) -> Json {
    let Some((doc, offset)) = self.cursor_doc(params) else {
      return Json::Null;
    };
    let Some((word, start, end)) = identifier_at(&doc.text, offset) else {
      return Json::Null;
    };
    let Some(text) = self.hover_text(doc, &word, offset) else {
      return Json::Null;
    };
    let range = byte_range_usize(&doc.text, start, end);
    object(vec![
      (
        "contents",
        object(vec![
          ("kind", Json::String("markdown".to_owned())),
          ("value", Json::String(format!("```togi\n{text}\n```"))),
        ]),
      ),
      ("range", range),
    ])
  }

  pub fn definition(&self, params: &Json) -> Json {
    let Some((doc, offset)) = self.cursor_doc(params) else {
      return Json::Null;
    };
    let Some((word, _, _)) = identifier_at(&doc.text, offset) else {
      return Json::Null;
    };
    // Cross-file: an imported togi name (or a use of it) lands on
    // its declaration in the defining file, through re-exports.
    if self.local_at(doc, &word, offset).is_none()
      && let Some(canon) = self.canonical_symbol(doc, &word, offset)
      && let Some(target) = self.doc_for_path(&canon.path)
      && let Some((_, Some(name_range))) = self.top_level_item_named(target, &canon.name)
    {
      return object(vec![
        ("uri", Json::String(target.uri.clone())),
        ("range", lsp_range(&target.text, name_range)),
      ]);
    }
    let Some(range) = self.definition_range(doc, &word, offset) else {
      return Json::Null;
    };
    object(vec![
      ("uri", Json::String(doc.uri.clone())),
      ("range", lsp_range(&doc.text, range)),
    ])
  }

  /// `textDocument/references`: every occurrence of the symbol
  /// under the cursor — across indexed files for a top-level togi
  /// symbol (definition file plus every importer), within the one
  /// document otherwise. Comments and string literals are
  /// trivia/plain-string tokens in the CST, never `IDENT`, so they
  /// are skipped automatically.
  pub fn references(&self, params: &Json) -> Json {
    let Some((doc, offset)) = self.cursor_doc(params) else {
      return Json::Null;
    };
    let tokens = self.identifier_tokens(doc);
    let Some(word) = word_at_offset(&tokens, offset) else {
      return Json::Null;
    };
    let include_declaration = params
      .get("context")
      .and_then(|context| context.get("includeDeclaration"))
      .and_then(Json::as_bool)
      .unwrap_or(true);
    let locations = self.symbol_locations(doc, word, offset, include_declaration);
    if locations.is_empty() {
      return Json::Null;
    }
    Json::Array(
      locations
        .iter()
        .map(|location| {
          object(vec![
            ("uri", Json::String(location.uri.clone())),
            ("range", lsp_range(&location.text, location.range)),
          ])
        })
        .collect(),
    )
  }

  /// The hover text for `word` at `offset`: a local binding/parameter
  /// in scope, else a top-level item signature, else the inferred
  /// type of the name expression under the cursor.
  pub fn hover_text(&self, doc: &Document, word: &str, offset: usize) -> Option<String> {
    if let Some(local) = self.local_at(doc, word, offset) {
      return Some(local.hover);
    }
    let with = togi_hir::module_item_tree_with_source_map(&self.db, doc.file);
    for item in &with.tree.items {
      if item_name(item) == Some(word) {
        return self.top_level_hover(doc, item);
      }
    }
    // An imported togi name shows its declaration's signature from
    // the defining file.
    if let Some(canon) = self.canonical_symbol(doc, word, offset)
      && canon.path != doc.path
      && let Some(target) = self.doc_for_path(&canon.path)
      && let Some((item, _)) = self.top_level_item_named(target, &canon.name)
      && let Some(text) = self.top_level_hover(target, &item)
    {
      return Some(text);
    }
    // An imported JavaScript name carries its `.d.ts` JSDoc when
    // it has one (ADR-0010 row 10.3), above the inferred type the
    // cursor name expression resolves to (`Extern` when the
    // cursor is on the import binding itself). The JSDoc attaches
    // only to the import binding itself or to a name expression
    // that actually resolves to it (`name_expr_resolves_to_import`:
    // scope-aware, so a closure parameter or block-local `fn`
    // shadowing the import name does not qualify): a same-named
    // field, member selector or object key is neither, and locals
    // and top-level items returned above, so none of them ever
    // carry the import's JSDoc.
    let expr = self.expr_hover(doc, word, offset);
    let jsdoc = if self.on_import_binding(doc, word, offset)
      || self.name_expr_resolves_to_import(doc, word, offset)
    {
      self.imported_jsdoc(doc, word)
    } else {
      None
    };
    match (expr, jsdoc) {
      (Some(base), Some(jsdoc)) => Some(format!("{jsdoc}\n\n{base}")),
      (None, Some(jsdoc)) => Some(format!("{jsdoc}\n\n{word}: Extern")),
      (base, None) => base,
    }
  }

  /// Whether `offset` is on the local-name token of an import
  /// binding for `word` (its `imports` source range): the import
  /// binding itself, as opposed to a same-named field, member
  /// selector or object key elsewhere in the document.
  pub fn on_import_binding(&self, doc: &Document, word: &str, offset: usize) -> bool {
    let with = togi_hir::module_item_tree_with_source_map(&self.db, doc.file);
    for (item, item_map) in with.tree.items.iter().zip(&with.source_map.items) {
      let Item::Import(import) = item else {
        continue;
      };
      for (index, binding) in import.bindings.iter().enumerate() {
        if binding.local == word
          && let Some(range) = item_map.imports.get(index)
          && (u32::from(range.start()) as usize) <= offset
          && offset <= u32::from(range.end()) as usize
        {
          return true;
        }
      }
    }
    false
  }

  /// The `.d.ts` `JSDoc` of `word` when it is a named/default import
  /// from a JavaScript (non-togi) module, resolved through the
  /// shadow checker from the document's directory.
  pub fn imported_jsdoc(&self, doc: &Document, word: &str) -> Option<String> {
    let with = togi_hir::module_item_tree_with_source_map(&self.db, doc.file);
    for item in &with.tree.items {
      let Item::Import(import) = item else {
        continue;
      };
      let Some(source) = import.source.as_deref() else {
        continue;
      };
      if togi_hir::is_togi_specifier(source) {
        continue;
      }
      for binding in &import.bindings {
        if binding.local == word
          && matches!(
            binding.kind,
            togi_hir::ImportBindingKind::Named | togi_hir::ImportBindingKind::Default
          )
        {
          let root = uri_parent_path(&doc.uri, &doc.path);
          return self.cached_imported_jsdoc(&root, source, &binding.imported);
        }
      }
    }
    None
  }

  /// The `.d.ts` `JSDoc` for one imported name, through the session
  /// cache: a fresh cached lookup (keyed by importing directory,
  /// specifier and exported name, `None` results included) is
  /// returned without rebuilding the tsrs program; a stale or
  /// missing entry is rebuilt and re-stamped. Freshness is the
  /// stamped files' length/mtime check in `JsdocLookup::is_fresh`.
  pub fn cached_imported_jsdoc(
    &self,
    root: &std::path::Path,
    specifier: &str,
    export_name: &str,
  ) -> Option<String> {
    let key = (
      root.to_path_buf(),
      specifier.to_owned(),
      export_name.to_owned(),
    );
    {
      let cache = self.jsdoc_cache.borrow();
      if let Some(hit) = cache.get(&key)
        && hit.is_fresh()
      {
        return hit.text.clone();
      }
    }
    #[cfg(test)]
    self.jsdoc_builds.set(self.jsdoc_builds.get() + 1);
    let lookup = togi_dts::shadow::export_jsdoc_lookup(root, specifier, export_name);
    let text = lookup.text.clone();
    self.jsdoc_cache.borrow_mut().insert(key, lookup);
    text
  }

  pub fn definition_range(&self, doc: &Document, word: &str, offset: usize) -> Option<TextRange> {
    if let Some(local) = self.local_at(doc, word, offset) {
      return Some(local.range);
    }
    let with = togi_hir::module_item_tree_with_source_map(&self.db, doc.file);
    for (item, item_map) in with.tree.items.iter().zip(&with.source_map.items) {
      if item_name(item) == Some(word) {
        return item_map.name;
      }
      if let Item::Import(import) = item {
        for (index, binding) in import.bindings.iter().enumerate() {
          if binding.local == word {
            return item_map.imports.get(index).copied();
          }
        }
      }
    }
    None
  }

  /// The top-level item named `name` in `doc` and its name-token
  /// range, if it has one.
  pub fn top_level_item_named(
    &self,
    doc: &Document,
    name: &str,
  ) -> Option<(Item, Option<TextRange>)> {
    let with = togi_hir::module_item_tree_with_source_map(&self.db, doc.file);
    for (item, item_map) in with.tree.items.iter().zip(&with.source_map.items) {
      if item_name(item) == Some(name) {
        return Some((item.clone(), item_map.name));
      }
    }
    None
  }

  /// The canonical top-level togi symbol `word` at `offset` in
  /// `doc` resolves to: its own top-level declaration, or the
  /// declaration an imported binding fetches (through re-exports).
  /// `None` for locals, JS imports and unresolved names.
  pub fn canonical_symbol(
    &self,
    doc: &Document,
    word: &str,
    offset: usize,
  ) -> Option<CanonicalSymbol> {
    if self.local_at(doc, word, offset).is_some() {
      return None;
    }
    let with = togi_hir::module_item_tree_with_source_map(&self.db, doc.file);
    for item in &with.tree.items {
      if item_name(item) == Some(word) {
        return Some(CanonicalSymbol {
          path: doc.path.clone(),
          name: word.to_owned(),
        });
      }
      if let Item::Import(import) = item {
        for binding in &import.bindings {
          if binding.local == word
            && let Some(canon) = self.import_canonical(doc, import, binding)
          {
            return Some(canon);
          }
        }
      }
    }
    None
  }

  /// The canonical symbol one import binding fetches, when its
  /// specifier is a togi path present in the package.
  pub fn import_canonical(
    &self,
    from_doc: &Document,
    import: &togi_hir::ImportItem,
    binding: &togi_hir::ImportBinding,
  ) -> Option<CanonicalSymbol> {
    let source = import.source.as_deref()?;
    let target = togi_hir::resolve_togi_specifier(&from_doc.path, source)?;
    self.chase_export(&target, &binding.imported, 0)
  }

  /// Follows `exported` from the file at `path` to its defining
  /// file: a top-level declaration, an `export { … } from '…'`
  /// forward, an `export { local }` of an imported binding, or an
  /// `export * from '…'`. Depth-capped; cycles resolve to `None`.
  pub fn chase_export(&self, path: &str, exported: &str, depth: usize) -> Option<CanonicalSymbol> {
    if depth > 16 {
      return None;
    }
    let doc = self.doc_for_path(path)?;
    if self.top_level_item_named(doc, exported).is_some() {
      return Some(CanonicalSymbol {
        path: doc.path.clone(),
        name: exported.to_owned(),
      });
    }
    let with = togi_hir::module_item_tree_with_source_map(&self.db, doc.file);
    for item in &with.tree.items {
      match item {
        Item::ExportNamed(forward) => {
          for spec in &forward.specifiers {
            if spec.exported() != exported {
              continue;
            }
            if let Some(source) = forward.source.as_deref()
              && let Some(target) = togi_hir::resolve_togi_specifier(&doc.path, source)
            {
              return self.chase_export(&target, &spec.name, depth + 1);
            }
            // `export { local }` where `local` is itself imported.
            for other in &with.tree.items {
              if let Item::Import(import) = other {
                for binding in &import.bindings {
                  if binding.local == spec.name {
                    return self.import_canonical(doc, import, binding);
                  }
                }
              }
            }
          }
        },
        Item::ExportAll(star) if star.name.is_none() => {
          if let Some(source) = star.source.as_deref()
            && let Some(target) = togi_hir::resolve_togi_specifier(&doc.path, source)
            && let Some(canon) = self.chase_export(&target, exported, depth + 1)
          {
            return Some(canon);
          }
        },
        _ => {},
      }
    }
    None
  }

  /// Every occurrence of the symbol `word` at `offset` names, as
  /// [`SymbolLocation`]s. A canonical top-level togi symbol spans
  /// its defining file and every importer/re-exporter in the
  /// effective documents; a JS import spans same-specifier
  /// importers; anything else stays inside `doc` (the historical
  /// token match). `include_declaration` drops the defining name
  /// token in the canonical case.
  #[allow(
    clippy::too_many_lines,
    reason = "one branch per symbol kind (canonical togi, JS import, local fallback)"
  )]
  pub fn symbol_locations(
    &self,
    doc: &Document,
    word: &str,
    offset: usize,
    include_declaration: bool,
  ) -> Vec<SymbolLocation> {
    if let Some(canon) = self.canonical_symbol(doc, word, offset) {
      let mut locations: Vec<SymbolLocation> = Vec::new();
      let mut seen: BTreeSet<(String, u32, u32)> = BTreeSet::new();
      let push = |locations: &mut Vec<SymbolLocation>,
                  seen: &mut BTreeSet<(String, u32, u32)>,
                  other: &Document,
                  range: TextRange| {
        let key = (
          other.uri.clone(),
          u32::from(range.start()),
          u32::from(range.end()),
        );
        if seen.insert(key) {
          locations.push(SymbolLocation {
            uri: other.uri.clone(),
            text: other.text.clone(),
            range,
          });
        }
      };
      if let Some(def_doc) = self.doc_for_path(&canon.path) {
        let def_name_range = self
          .top_level_item_named(def_doc, &canon.name)
          .and_then(|(_, range)| range);
        for (text, range) in self.identifier_tokens(def_doc) {
          if text == canon.name && (include_declaration || Some(range) != def_name_range) {
            push(&mut locations, &mut seen, def_doc, range);
          }
        }
      }
      for other in self.effective_documents() {
        if other.path == canon.path {
          continue;
        }
        let with = togi_hir::module_item_tree_with_source_map(&self.db, other.file);
        let tokens = self.identifier_tokens(other);
        for (item, item_map) in with.tree.items.iter().zip(&with.source_map.items) {
          match item {
            Item::Import(import) => {
              for (index, binding) in import.bindings.iter().enumerate() {
                if self.import_canonical(other, import, binding).as_ref() != Some(&canon) {
                  continue;
                }
                for (text, range) in &tokens {
                  if text == &binding.local {
                    push(&mut locations, &mut seen, other, *range);
                  }
                }
                // Aliased import: the imported-name token (inside
                // the import item, not the local-name range) is
                // renamed/referenced alongside the local uses.
                if binding.imported != binding.local {
                  let local_range = item_map.imports.get(index).copied();
                  for (text, range) in &tokens {
                    let inside = (u32::from(item_map.range.start()) as usize)
                      <= u32::from(range.start()) as usize
                      && (u32::from(range.end()) as usize)
                        <= (u32::from(item_map.range.end()) as usize);
                    if text == &binding.imported && inside && Some(*range) != local_range {
                      push(&mut locations, &mut seen, other, *range);
                    }
                  }
                }
              }
            },
            Item::ExportNamed(forward) => {
              let Some(source) = forward.source.as_deref() else {
                continue;
              };
              let Some(target) = togi_hir::resolve_togi_specifier(&other.path, source) else {
                continue;
              };
              for (index, spec) in forward.specifiers.iter().enumerate() {
                if self.chase_export(&target, &spec.name, 0).as_ref() != Some(&canon) {
                  continue;
                }
                if let Some(range) = item_map.specifiers.get(index).copied() {
                  push(&mut locations, &mut seen, other, range);
                }
                if let Some(alias) = &spec.alias {
                  for (text, range) in &tokens {
                    let inside = (u32::from(item_map.range.start()) as usize)
                      <= u32::from(range.start()) as usize
                      && (u32::from(range.end()) as usize)
                        <= (u32::from(item_map.range.end()) as usize);
                    if text == alias && inside {
                      push(&mut locations, &mut seen, other, *range);
                    }
                  }
                }
              }
            },
            _ => {},
          }
        }
      }
      locations.sort_by(|a, b| {
        a.uri
          .cmp(&b.uri)
          .then_with(|| a.range.start().cmp(&b.range.start()))
      });
      return locations;
    }
    // A JS import: same specifier + imported name in other files.
    let js_import = {
      let with = togi_hir::module_item_tree_with_source_map(&self.db, doc.file);
      with.tree.items.iter().find_map(|item| {
        let Item::Import(import) = item else {
          return None;
        };
        let source = import.source.as_deref()?;
        if togi_hir::is_togi_specifier(source) {
          return None;
        }
        import
          .bindings
          .iter()
          .find(|binding| binding.local == word)
          .map(|binding| (source.to_owned(), binding.imported.clone()))
      })
    };
    if let Some((source, imported)) = js_import {
      let mut locations = Vec::new();
      for other in self.effective_documents() {
        let with = togi_hir::module_item_tree_with_source_map(&self.db, other.file);
        let locals: Vec<String> = with
          .tree
          .items
          .iter()
          .filter_map(|item| {
            let Item::Import(import) = item else {
              return None;
            };
            (import.source.as_deref() == Some(source.as_str())).then(|| import.bindings.clone())
          })
          .flatten()
          .filter(|binding| binding.imported == imported)
          .map(|binding| binding.local)
          .collect();
        if locals.is_empty() {
          continue;
        }
        for (text, range) in self.identifier_tokens(other) {
          if locals.contains(&text) {
            locations.push(SymbolLocation {
              uri: other.uri.clone(),
              text: other.text.clone(),
              range,
            });
          }
        }
      }
      return locations;
    }
    self
      .identifier_tokens(doc)
      .into_iter()
      .filter(|(text, _)| text == word)
      .map(|(_, range)| SymbolLocation {
        uri: doc.uri.clone(),
        text: doc.text.clone(),
        range,
      })
      .collect()
  }

  /// The nearest preceding local definition of `word` in the item
  /// containing `offset` (a parameter or a `let` binding), if any.
  pub fn local_at(&self, doc: &Document, word: &str, offset: usize) -> Option<LocalDef> {
    let with = togi_hir::module_item_tree_with_source_map(&self.db, doc.file);
    let item_id = with
      .source_map
      .items
      .iter()
      .zip(&with.tree.items)
      .filter(|(item_map, _)| {
        (u32::from(item_map.range.start()) as usize) <= offset
          && offset <= u32::from(item_map.range.end()) as usize
      })
      .map(|(_, item)| item.id())
      .next()?;
    let body_with = togi_hir::function_body_with_source_map(&self.db, doc.file, item_id);
    let inferred = togi_types::infer_body(&self.db, self.package, doc.file, item_id);
    let mut best: Option<LocalDef> = None;
    let mut consider = |candidate: LocalDef| {
      if (u32::from(candidate.range.start()) as usize) <= offset
        && best
          .as_ref()
          .is_none_or(|current| candidate.range.start() >= current.range.start())
      {
        best = Some(candidate);
      }
    };
    for (index, param) in body_with.body.params.iter().enumerate() {
      if param.name == word
        && !param.name.starts_with('$')
        && let Some(range) = body_with.source_map.param_ranges.get(index).copied()
      {
        let ty = inferred
          .param_types
          .get(index)
          .map_or_else(|| "Unknown".to_owned(), ToString::to_string);
        consider(LocalDef {
          range,
          hover: format!("{word}: {ty}"),
        });
      }
    }
    for binding in &inferred.bindings {
      if binding.name == word
        && let Some(range) = body_with
          .source_map
          .pattern_ranges
          .get(binding.pattern.index())
          .copied()
      {
        consider(LocalDef {
          range,
          hover: format!("let {}: {}", binding.name, binding.ty),
        });
      }
    }
    best
  }

  pub fn expr_hover(&self, doc: &Document, word: &str, offset: usize) -> Option<String> {
    let with = togi_hir::module_item_tree_with_source_map(&self.db, doc.file);
    for item in &with.tree.items {
      let item_id = item.id();
      let body_with = togi_hir::function_body_with_source_map(&self.db, doc.file, item_id);
      let inferred = togi_types::infer_body(&self.db, self.package, doc.file, item_id);
      for (expr_id, ty) in &inferred.expr_types {
        let range = body_with.source_map.expr_range(*expr_id);
        if (u32::from(range.start()) as usize) <= offset
          && offset <= u32::from(range.end()) as usize
          && matches!(body_with.body.expr(*expr_id), Expr::Name(name) if name == word)
        {
          return Some(format!("{word}: {ty}"));
        }
      }
    }
    None
  }

  /// Whether the name expression for `word` at `offset` actually
  /// resolves to the import binding of the same name: a name
  /// expression sits at the cursor (as in `expr_hover`) and no
  /// enclosing binder — a function or closure parameter, a
  /// `let`/`for`/match/if-let pattern binding, a handler-clause
  /// parameter, a hoisted block-local `fn`, a visible module-level
  /// `let`, or the synthetic `result` binder of an `ensures` clause
  /// — shadows `word` there. Merely having a name expression at
  /// the cursor is not proof of resolving to the import.
  pub fn name_expr_resolves_to_import(&self, doc: &Document, word: &str, offset: usize) -> bool {
    let with = togi_hir::module_item_tree_with_source_map(&self.db, doc.file);
    let has_import = with.tree.items.iter().any(|item| {
      matches!(item, Item::Import(import) if import.bindings.iter().any(|binding| binding.local == word))
    });
    if !has_import {
      return false;
    }
    for item in &with.tree.items {
      let item_id = item.id();
      let body_with = togi_hir::function_body_with_source_map(&self.db, doc.file, item_id);
      let inferred = togi_types::infer_body(&self.db, self.package, doc.file, item_id);
      let targets: BTreeSet<ExprId> = inferred
        .expr_types
        .iter()
        .filter_map(|(expr_id, _ty)| {
          let range = body_with.source_map.expr_range(*expr_id);
          ((u32::from(range.start()) as usize) <= offset
            && offset <= u32::from(range.end()) as usize
            && matches!(body_with.body.expr(*expr_id), Expr::Name(name) if name == word))
          .then_some(*expr_id)
        })
        .collect();
      if targets.is_empty() {
        continue;
      }
      let bound_patterns: BTreeSet<PatternId> = inferred
        .bindings
        .iter()
        .filter(|binding| binding.name == word)
        .map(|binding| binding.pattern)
        .collect();
      let module_shadowed = self.module_let_binds_word(doc, &with.tree.items, item, word);
      let mut search = ShadowSearch {
        word,
        targets: &targets,
        bound_patterns: &bound_patterns,
        module_shadowed,
        found_unshadowed: false,
      };
      search.search_body(&body_with.body);
      if search.found_unshadowed {
        return true;
      }
    }
    false
  }

  /// Whether a module-level `let` binding visible from `item`
  /// binds `word` (and so shadows a same-named import there),
  /// mirroring `togi_hir` resolution: a `fn` body sees every
  /// top-level `let` in the module, while a top-level statement
  /// body sees only the `let`s of earlier top-level items.
  fn module_let_binds_word(&self, doc: &Document, items: &[Item], item: &Item, word: &str) -> bool {
    let top_level = matches!(item, Item::TopLevel(_));
    for candidate in items {
      if top_level && candidate.id().index() >= item.id().index() {
        break;
      }
      if !matches!(candidate, Item::TopLevel(_)) {
        continue;
      }
      let top_with = togi_hir::function_body_with_source_map(&self.db, doc.file, candidate.id());
      let top_inferred = togi_types::infer_body(&self.db, self.package, doc.file, candidate.id());
      let bound_patterns: BTreeSet<PatternId> = top_inferred
        .bindings
        .iter()
        .filter(|binding| binding.name == word)
        .map(|binding| binding.pattern)
        .collect();
      for statement in &top_with.body.statements {
        if let Statement::Let { pattern, .. } = statement
          && pattern_binds_word(&top_with.body, &bound_patterns, word, *pattern, 0)
        {
          return true;
        }
      }
    }
    false
  }

  pub fn top_level_hover(&self, doc: &Document, item: &Item) -> Option<String> {
    match item {
      Item::Function(_) => self.function_hover(doc, item),
      Item::Struct(_) => self.struct_hover(doc, item),
      Item::Enum(_) => self.enum_hover(doc, item),
      Item::TypeAlias(_) => self.type_alias_hover(doc, item),
      Item::Effect(_) => self.effect_hover(doc, item),
      Item::EffectAlias(_) => Self::effect_alias_hover(doc, item),
      _ => None,
    }
  }

  fn function_hover(&self, doc: &Document, item: &Item) -> Option<String> {
    let Item::Function(fn_item) = item else {
      return None;
    };
    let sig = togi_types::item_signature(&self.db, self.package, doc.file, fn_item.id);
    let inferred = togi_types::infer_body(&self.db, self.package, doc.file, fn_item.id);
    let params: Vec<String> = sig
      .params
      .iter()
      .enumerate()
      .map(|(index, param)| {
        let display = param.pattern_text.as_deref().unwrap_or(&param.name);
        let ty = param
          .ty
          .clone()
          .or_else(|| inferred.param_types.get(index).cloned());
        ty.map_or_else(|| display.to_owned(), |ty| format!("{display}: {ty}"))
      })
      .collect();
    let ret = sig
      .return_type
      .clone()
      .or_else(|| inferred.return_type.clone())
      .unwrap_or_else(togi_types::Type::unknown);
    let generics = if sig.generic_params.is_empty() {
      String::new()
    } else {
      format!("<{}>", sig.generic_params.join(", "))
    };
    let display = sig.receiver_type_name.as_ref().map_or_else(
      || fn_item.name.clone(),
      |receiver| format!("{receiver}::{}", fn_item.name),
    );
    let row = sig
      .effects
      .or_else(|| inferred.effect_row.clone())
      .unwrap_or_default();
    let row_text = if row.is_empty() {
      String::new()
    } else {
      format!(" with {}", row.display())
    };
    Some(format!(
      "fn {display}{generics}({}) -> {ret}{row_text}",
      params.join(", ")
    ))
  }

  fn struct_hover(&self, doc: &Document, item: &Item) -> Option<String> {
    let Item::Struct(struct_item) = item else {
      return None;
    };
    let fields = togi_types::struct_fields(&self.db, self.package, doc.file, struct_item.id);
    let parts: Vec<String> = fields
      .fields
      .iter()
      .map(|field| {
        field.name.as_ref().map_or_else(
          || format!("{}", field.ty),
          |name| format!("{name}: {}", field.ty),
        )
      })
      .collect();
    Some(format!("struct {}({})", struct_item.name, parts.join(", ")))
  }

  fn enum_hover(&self, doc: &Document, item: &Item) -> Option<String> {
    let Item::Enum(enum_item) = item else {
      return None;
    };
    let variants = togi_types::enum_variants(&self.db, self.package, doc.file, enum_item.id);
    let mut out = format!("enum {} {{", enum_item.name);
    for variant in &variants.variants {
      out.push('\n');
      if variant.fields.is_empty() {
        let _ = write!(out, "  {},", variant.name);
      } else {
        let parts: Vec<String> = variant
          .fields
          .iter()
          .map(|field| {
            field.name.as_ref().map_or_else(
              || format!("{}", field.ty),
              |name| format!("{name}: {}", field.ty),
            )
          })
          .collect();
        let _ = write!(out, "  {}({}),", variant.name, parts.join(", "));
      }
    }
    out.push_str("\n}");
    Some(out)
  }

  fn type_alias_hover(&self, doc: &Document, item: &Item) -> Option<String> {
    let Item::TypeAlias(alias_item) = item else {
      return None;
    };
    let target = togi_types::type_alias_target(&self.db, self.package, doc.file, alias_item.id);
    let ty = target.ty.unwrap_or_else(togi_types::Type::unknown);
    Some(format!("type {} = {ty}", alias_item.name))
  }

  fn effect_hover(&self, doc: &Document, item: &Item) -> Option<String> {
    let Item::Effect(effect_item) = item else {
      return None;
    };
    let decl = togi_types::effect_decl(&self.db, self.package, doc.file, effect_item.id);
    let mut out = format!("effect {} {{", effect_item.name);
    for operation in &decl.operations {
      let kind = if operation.ctl { "ctl" } else { "fn" };
      let params: Vec<String> = operation.params.iter().map(ToString::to_string).collect();
      let _ = write!(
        out,
        "\n  {kind} {}({}) -> {}",
        operation.name,
        params.join(", "),
        operation.ret
      );
    }
    out.push_str("\n}");
    Some(out)
  }

  fn effect_alias_hover(_doc: &Document, item: &Item) -> Option<String> {
    let Item::EffectAlias(alias_item) = item else {
      return None;
    };
    let text = alias_item
      .effects
      .iter()
      .map(|term| term.name.clone())
      .collect::<Vec<_>>()
      .join(" + ");
    Some(format!("effect {} = {text}", alias_item.name))
  }
}

/// Whether pattern `id` in `body` binds `word`: `bound` holds the
/// leaf patterns inference recorded as binding `word` (a bare
/// identifier pattern may be a variant instead of a binding), and
/// a mutable identifier pattern always binds.
fn pattern_binds_word(
  body: &Body,
  bound: &BTreeSet<PatternId>,
  word: &str,
  id: PatternId,
  depth: usize,
) -> bool {
  if depth > 256 {
    return false;
  }
  let Some(pattern) = body.patterns.get(id.index()) else {
    return false;
  };
  match pattern {
    Pattern::Bind { name, .. } => name == word,
    Pattern::Identifier { name, mutable } => name == word && (*mutable || bound.contains(&id)),
    Pattern::Tuple(subs) | Pattern::Or(subs) => subs
      .iter()
      .any(|sub| pattern_binds_word(body, bound, word, *sub, depth + 1)),
    Pattern::Array(elems) => elems.iter().any(|elem| match elem {
      ArrayPatternElement::Pattern(sub) | ArrayPatternElement::Rest(Some(sub)) =>
        pattern_binds_word(body, bound, word, *sub, depth + 1),
      ArrayPatternElement::Rest(None) => false,
    }),
    Pattern::Record { fields, .. } => fields
      .iter()
      .any(|field| pattern_binds_word(body, bound, word, field.pattern, depth + 1)),
    Pattern::PathVariant { fields, .. } => fields
      .iter()
      .any(|field| pattern_binds_word(body, bound, word, field.pattern, depth + 1)),
    Pattern::Range { start, end, .. } =>
      pattern_binds_word(body, bound, word, *start, depth + 1)
        || pattern_binds_word(body, bound, word, *end, depth + 1),
    Pattern::Wildcard | Pattern::Rest | Pattern::Literal(_) | Pattern::Unsupported { .. } => false,
  }
}

/// A scope-aware walk of one body (mirroring the binder semantics of
/// `togi_types`' reference walk) recording whether any target name
/// expression is reached unshadowed by `word`. Only `word` shadowing
/// matters here, so the scope state is a single boolean.
struct ShadowSearch<'a> {
  word: &'a str,
  targets: &'a BTreeSet<ExprId>,
  /// Leaf patterns inference recorded as binding `word` (a bare
  /// identifier pattern may be a variant instead of a binding).
  bound_patterns: &'a BTreeSet<PatternId>,
  /// A visible module-level `let` binds `word` underneath this
  /// body, shadowing the import in the whole body (contracts
  /// included) before any body-local binder is considered.
  module_shadowed: bool,
  found_unshadowed: bool,
}

impl ShadowSearch<'_> {
  fn search_body(&mut self, body: &Body) {
    let param_shadowed = body
      .params
      .iter()
      .any(|param| self.param_binds_word(body, param));
    // The module scope sits underneath the parameter scope.
    let contract_shadowed = param_shadowed || self.module_shadowed;
    let mut shadowed = contract_shadowed;
    self.walk_statements(body, &body.statements, &mut shadowed, 0);
    if let Some(tail) = body.tail {
      self.walk_expr(body, tail, shadowed, 0);
    }
    // Contracts and refinements resolve in the parameter scope.
    for clause in &body.requires {
      self.walk_expr(body, clause.expr, contract_shadowed, 0);
    }
    // `ensures` clauses additionally bind the synthetic return
    // value `result`, shadowing any same-named import (or
    // parameter) there — but nowhere else in the body.
    let ensures_shadowed = contract_shadowed || self.word == "result";
    for clause in &body.ensures {
      self.walk_expr(body, clause.expr, ensures_shadowed, 0);
    }
    for refinement in &body.refinements {
      self.walk_expr(body, refinement.expr, contract_shadowed, 0);
    }
    for invariant in &body.loop_invariants {
      match invariant.condition {
        IfCondition::Expr(id) => self.walk_expr(body, id, contract_shadowed, 0),
        IfCondition::Let { value, .. } => self.walk_expr(body, value, contract_shadowed, 0),
      }
      self.walk_expr(body, invariant.expr, contract_shadowed, 0);
      self.walk_expr(body, invariant.body, contract_shadowed, 0);
    }
  }

  fn param_binds_word(&self, body: &Body, param: &Param) -> bool {
    (param.name == self.word && !param.name.starts_with('$'))
      || param
        .pattern
        .is_some_and(|pattern| self.pattern_binds_word(body, pattern, 0))
  }

  fn pattern_binds_word(&self, body: &Body, id: PatternId, depth: usize) -> bool {
    pattern_binds_word(body, self.bound_patterns, self.word, id, depth)
  }

  fn walk_statements(
    &mut self,
    body: &Body,
    statements: &[Statement],
    shadowed: &mut bool,
    depth: usize,
  ) {
    if depth > 256 {
      return;
    }
    // Local `fn` names are hoisted over the whole statement list.
    for statement in statements {
      if let Statement::LocalFn { name, .. } = statement
        && name == self.word
      {
        *shadowed = true;
      }
    }
    for statement in statements {
      match statement {
        Statement::LocalFn { definition, .. } => {
          self.walk_expr(body, *definition, *shadowed, depth + 1);
        },
        Statement::Let {
          pattern,
          init,
          else_block,
          ..
        } => {
          self.walk_expr(body, *init, *shadowed, depth + 1);
          if let Some(else_id) = else_block {
            // The `else` block does not see the pattern's bindings.
            self.walk_expr(body, *else_id, *shadowed, depth + 1);
          }
          if self.pattern_binds_word(body, *pattern, 0) {
            *shadowed = true;
          }
        },
        Statement::Assign { target, value, .. } => {
          self.walk_expr(body, *target, *shadowed, depth + 1);
          self.walk_expr(body, *value, *shadowed, depth + 1);
        },
        Statement::Expr(id) => self.walk_expr(body, *id, *shadowed, depth + 1),
        Statement::Return(value) =>
          if let Some(id) = value {
            self.walk_expr(body, *id, *shadowed, depth + 1);
          },
        Statement::For {
          pattern,
          iterable,
          body: loop_body,
        } => {
          match iterable {
            ForIterable::Range { start, end, .. } => {
              self.walk_expr(body, *start, *shadowed, depth + 1);
              self.walk_expr(body, *end, *shadowed, depth + 1);
            },
            ForIterable::Expr(id) => self.walk_expr(body, *id, *shadowed, depth + 1),
          }
          let inner = *shadowed || self.pattern_binds_word(body, *pattern, 0);
          self.walk_expr(body, *loop_body, inner, depth + 1);
        },
        Statement::While {
          condition,
          body: loop_body,
        } => {
          let inner = match condition {
            IfCondition::Expr(id) => {
              self.walk_expr(body, *id, *shadowed, depth + 1);
              *shadowed
            },
            IfCondition::Let { pattern, value } => {
              self.walk_expr(body, *value, *shadowed, depth + 1);
              *shadowed || self.pattern_binds_word(body, *pattern, 0)
            },
          };
          self.walk_expr(body, *loop_body, inner, depth + 1);
        },
        Statement::Break | Statement::Continue | Statement::Unsupported { .. } => {},
      }
    }
  }

  #[allow(
    clippy::too_many_lines,
    reason = "one arm per expression kind in the shadow walk"
  )]
  fn walk_expr(&mut self, body: &Body, id: ExprId, shadowed: bool, depth: usize) {
    if depth > 256 {
      return;
    }
    if self.targets.contains(&id) {
      if !shadowed {
        self.found_unshadowed = true;
      }
      return;
    }
    let Some(expr) = body.exprs.get(id.index()) else {
      return;
    };
    match expr {
      Expr::Closure {
        params,
        body: inner,
        ..
      } => {
        let inner_shadowed = shadowed
          || params
            .iter()
            .any(|param| self.param_binds_word(body, param));
        self.walk_expr(body, *inner, inner_shadowed, depth + 1);
      },
      Expr::Block { statements, tail } => {
        let mut inner_shadowed = shadowed;
        self.walk_statements(body, statements, &mut inner_shadowed, depth + 1);
        if let Some(tail_id) = tail {
          self.walk_expr(body, *tail_id, inner_shadowed, depth + 1);
        }
      },
      Expr::If {
        condition,
        then_branch,
        else_branch,
      } => {
        let then_shadowed = match condition {
          IfCondition::Expr(cond) => {
            self.walk_expr(body, *cond, shadowed, depth + 1);
            shadowed
          },
          IfCondition::Let { pattern, value } => {
            self.walk_expr(body, *value, shadowed, depth + 1);
            shadowed || self.pattern_binds_word(body, *pattern, 0)
          },
        };
        self.walk_expr(body, *then_branch, then_shadowed, depth + 1);
        if let Some(else_id) = else_branch {
          self.walk_expr(body, *else_id, shadowed, depth + 1);
        }
      },
      Expr::Match { subject, arms } => {
        self.walk_expr(body, *subject, shadowed, depth + 1);
        for arm in arms {
          let arm_shadowed = shadowed || self.pattern_binds_word(body, arm.pattern, 0);
          if let Some(guard) = arm.guard {
            self.walk_expr(body, guard, arm_shadowed, depth + 1);
          }
          self.walk_expr(body, arm.body, arm_shadowed, depth + 1);
        }
      },
      Expr::Handle { expr, clauses } => {
        self.walk_expr(body, *expr, shadowed, depth + 1);
        for clause in clauses {
          let (params, clause_body) = match clause {
            HandlerClause::Operation { params, body, .. }
            | HandlerClause::Return { params, body } => (params, *body),
          };
          let inner_shadowed = shadowed
            || params
              .iter()
              .any(|param| self.param_binds_word(body, param));
          self.walk_expr(body, clause_body, inner_shadowed, depth + 1);
        }
      },
      Expr::Member { object, .. } => self.walk_expr(body, *object, shadowed, depth + 1),
      Expr::Call { callee, args, .. } => {
        self.walk_expr(body, *callee, shadowed, depth + 1);
        for arg in args {
          match arg {
            CallArg::Positional(arg_id)
            | CallArg::Spread(arg_id)
            | CallArg::Named { value: arg_id, .. } => {
              self.walk_expr(body, *arg_id, shadowed, depth + 1);
            },
          }
        }
      },
      Expr::Record { fields } =>
        for field in fields {
          match field {
            RecordField::Field { value, .. } => {
              self.walk_expr(body, *value, shadowed, depth + 1);
            },
            RecordField::Spread(spread) => {
              self.walk_expr(body, *spread, shadowed, depth + 1);
            },
          }
        },
      Expr::Jsx {
        tag,
        attributes,
        children,
      } => {
        if let JsxTag::Component(tag_expr) = tag {
          self.walk_expr(body, *tag_expr, shadowed, depth + 1);
        }
        for attribute in attributes {
          self.walk_expr(body, attribute.value(), shadowed, depth + 1);
        }
        for child in children {
          self.walk_expr(body, *child, shadowed, depth + 1);
        }
      },
      Expr::Array(elems) | Expr::Tuple(elems) | Expr::Template { exprs: elems, .. } => {
        for elem in elems {
          self.walk_expr(body, *elem, shadowed, depth + 1);
        }
      },
      Expr::Unary { arg, .. } => self.walk_expr(body, *arg, shadowed, depth + 1),
      Expr::Binary {
        left: a, right: b, ..
      }
      | Expr::Range {
        start: a, end: b, ..
      }
      | Expr::Index {
        object: a,
        index: b,
      }
      | Expr::Pipe { left: a, right: b } => {
        self.walk_expr(body, *a, shadowed, depth + 1);
        self.walk_expr(body, *b, shadowed, depth + 1);
      },
      Expr::New { callee, args } => {
        self.walk_expr(body, *callee, shadowed, depth + 1);
        for arg in args {
          self.walk_expr(body, *arg, shadowed, depth + 1);
        }
      },
      Expr::Propagate(inner)
      | Expr::Try(inner)
      | Expr::Await(inner)
      | Expr::Unsafe(inner)
      | Expr::Spread(inner) => self.walk_expr(body, *inner, shadowed, depth + 1),
      Expr::Return(value) =>
        if let Some(inner) = value {
          self.walk_expr(body, *inner, shadowed, depth + 1);
        },
      Expr::Name(_)
      | Expr::Path(_)
      | Expr::StringLiteral(_)
      | Expr::NumberLiteral(_)
      | Expr::BooleanLiteral(_)
      | Expr::Break
      | Expr::Continue
      | Expr::Unsupported { .. } => {},
    }
  }
}

#[cfg(test)]
mod tests {
  use crate::server::Server;

  #[test]
  fn repeated_hover_on_an_import_reuses_the_cached_jsdoc_lookup() {
    // Regression: every hover rebuilt a full tsrs program for the
    // imported name's JSDoc. The second hover on the same import
    // must come from the session cache (counted via the
    // `jsdoc_builds` test seam, not wall-clock), `None` results
    // cache too, and editing the `.d.ts` (length changes) must
    // invalidate and rebuild.
    static COUNTER: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let unique = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let root = std::env::temp_dir().join(format!(
      "sumu-lsp-jsdoc-cache-test-{}-{unique}",
      std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&root);
    let write = |rel: &str, text: &str| {
      let path = root.join(rel);
      std::fs::create_dir_all(path.parent().expect("parent")).expect("create dirs");
      std::fs::write(path, text).expect("write fixture");
    };
    write(
      "node_modules/libpkg/package.json",
      "{\"name\":\"libpkg\",\"type\":\"module\",\"exports\":{\".\":{\"types\":\"./index.d.ts\",\"import\":\"./index.js\"}}}",
    );
    write(
      "node_modules/libpkg/index.d.ts",
      "/** Adds two numbers. */\nexport declare function add(a: number, b: number): number;\n\
       export declare function undocumented(x: number): number;\n",
    );
    write(
      "node_modules/libpkg/index.js",
      "export function add(a, b) { return a + b }\n",
    );
    let source = "import { add, undocumented } from 'libpkg'\n\
                  export fn f() -> Int with Js {\n  add(1, 2)\n}\n";
    let uri = format!("file://{}/src/m.tg", root.display());

    let mut server = Server::new();
    server.open_document(uri, source.to_owned());
    let doc = server.docs.values().next().expect("open document");

    let first = server.imported_jsdoc(doc, "add").expect("JSDoc resolves");
    assert!(first.contains("Adds two numbers"), "{first}");
    assert_eq!(server.jsdoc_builds.get(), 1, "first hover builds once");
    let second = server.imported_jsdoc(doc, "add").expect("JSDoc resolves");
    assert_eq!(second, first);
    assert_eq!(server.jsdoc_builds.get(), 1, "second hover hits the cache");

    // A `None` (no JSDoc on the export) is a result and caches too.
    assert_eq!(server.imported_jsdoc(doc, "undocumented"), None);
    assert_eq!(server.jsdoc_builds.get(), 2);
    assert_eq!(server.imported_jsdoc(doc, "undocumented"), None);
    assert_eq!(
      server.jsdoc_builds.get(),
      2,
      "the None must come from cache"
    );

    // Editing the declaration file changes its length stamp: the
    // next hover rebuilds and sees the new comment.
    let dts = root.join("node_modules/libpkg/index.d.ts");
    let edited = std::fs::read_to_string(&dts)
      .expect("fixture readable")
      .replace("Adds two numbers.", "Adds two numbers, edited edition.");
    std::fs::write(&dts, edited).expect("rewrite fixture");
    let third = server.imported_jsdoc(doc, "add").expect("JSDoc resolves");
    assert!(third.contains("edited edition"), "{third}");
    assert_eq!(server.jsdoc_builds.get(), 3, "a changed .d.ts rebuilds");

    let _ = std::fs::remove_dir_all(&root);
  }

  #[test]
  fn jsdoc_attaches_only_to_the_import_binding_and_its_uses() {
    // Regression: JSDoc attached to any same-named identifier —
    // hovering a struct field, member selector or object key
    // named like a JS import returned that import's `.d.ts` JSDoc
    // plus a fabricated `add: Extern`. Only the import binding
    // itself and name expressions resolving to it may carry the
    // JSDoc; locals never do.
    static COUNTER: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let unique = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let root = std::env::temp_dir().join(format!(
      "sumu-lsp-jsdoc-binding-test-{}-{unique}",
      std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&root);
    let write = |rel: &str, text: &str| {
      let path = root.join(rel);
      std::fs::create_dir_all(path.parent().expect("parent")).expect("create dirs");
      std::fs::write(path, text).expect("write fixture");
    };
    write(
      "node_modules/libpkg/package.json",
      "{\"name\":\"libpkg\",\"type\":\"module\",\"exports\":{\".\":{\"types\":\"./index.d.ts\",\"import\":\"./index.js\"}}}",
    );
    write(
      "node_modules/libpkg/index.d.ts",
      "/** Adds two numbers. */\nexport declare function add(a: number, b: number): number;\n",
    );
    write(
      "node_modules/libpkg/index.js",
      "export function add(a, b) { return a + b }\n",
    );
    let source = "import { add } from 'libpkg'\n\
                  struct S { add: Int }\n\
                  fn paramUser(add: Int) -> Int = add\n\
                  fn letUser() -> Int {\n  \
                    let add = 3\n  \
                    add\n\
                  }\n\
                  export fn f(p: S) -> Int with Js {\n  \
                    let rec = { add: 1 }\n  \
                    p.add + rec.add + add(1, 2)\n\
                  }\n";
    let uri = format!("file://{}/src/m.tg", root.display());

    let mut server = Server::new();
    server.open_document(uri, source.to_owned());
    let doc = server.docs.values().next().expect("open document");
    let at = |needle: &str, delta: usize| source.find(needle).expect("fixture needle") + delta;
    let hover = |offset: usize| server.hover_text(doc, "add", offset);

    // The import binding itself and a call-site use carry the JSDoc.
    for (label, offset) in [
      ("import binding", at("{ add }", 2)),
      ("call site", at("add(1, 2)", 1)),
    ] {
      let got = hover(offset).unwrap_or_else(|| panic!("{label} hover missing"));
      assert!(got.contains("Adds two numbers"), "{label}: {got}");
      assert!(got.contains("add: Extern"), "{label}: {got}");
    }

    // A struct field, an object key and member selectors named
    // `add` are unrelated identifiers: no hover at all, and never
    // the import's JSDoc.
    for (label, offset) in [
      ("struct field", at("{ add: Int }", 2)),
      ("object key", at("{ add: 1 }", 2)),
      ("member selector", at("p.add", 3)),
      ("record member selector", at("rec.add", 5)),
    ] {
      let got = hover(offset);
      assert!(got.is_none(), "{label} must stay clean, got {got:?}");
    }

    // Locals named `add` (parameter and `let`, at declaration and
    // use) show their own type and never the import's JSDoc.
    for (label, offset, expected) in [
      ("parameter declaration", at("paramUser(add", 10), "add: Int"),
      ("parameter use", at("= add\n", 3), "add: Int"),
      ("let declaration", at("let add = 3", 5), "let add: Int"),
      ("let use", at("add\n}", 1), "let add: Int"),
    ] {
      let got = hover(offset).unwrap_or_else(|| panic!("{label} hover missing"));
      assert!(got.contains(expected), "{label}: {got}");
      assert!(!got.contains("Adds two numbers"), "{label}: {got}");
    }

    let _ = std::fs::remove_dir_all(&root);
  }

  #[test]
  fn jsdoc_skips_closure_param_and_local_fn_shadows_of_an_import() {
    // Regression: `expr.is_some()` proved only that *some* name
    // expression sat at the cursor, not that it resolved to the
    // import. A closure parameter or a block-local `fn` shadowing
    // the import name still carried the import's `.d.ts` JSDoc.
    // JSDoc may attach only when the name expression actually
    // resolves to the import binding (scope-aware lookup).
    static COUNTER: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let unique = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let root = std::env::temp_dir().join(format!(
      "sumu-lsp-jsdoc-shadow-test-{}-{unique}",
      std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&root);
    let write = |rel: &str, text: &str| {
      let path = root.join(rel);
      std::fs::create_dir_all(path.parent().expect("parent")).expect("create dirs");
      std::fs::write(path, text).expect("write fixture");
    };
    write(
      "node_modules/libpkg/package.json",
      "{\"name\":\"libpkg\",\"type\":\"module\",\"exports\":{\".\":{\"types\":\"./index.d.ts\",\"import\":\"./index.js\"}}}",
    );
    write(
      "node_modules/libpkg/index.d.ts",
      "/** Adds two numbers. */\nexport declare function add(a: number, b: number): number;\n",
    );
    write(
      "node_modules/libpkg/index.js",
      "export function add(a, b) { return a + b }\n",
    );
    let source = "import { add } from 'libpkg'\n\
                  export fn f() -> Int {\n  \
                    let g = (add: Int) => add + 1\n  \
                    g(2)\n\
                  }\n\
                  export fn h() -> Int {\n  \
                    fn add(x: Int) -> Int = x + 1\n  \
                    add(2)\n\
                  }\n\
                  export fn genuine() -> Int with Js {\n  \
                    add(1, 2)\n\
                  }\n";
    let uri = format!("file://{}/src/m.tg", root.display());

    let mut server = Server::new();
    server.open_document(uri, source.to_owned());
    let doc = server.docs.values().next().expect("open document");
    let at = |needle: &str, delta: usize| source.find(needle).expect("fixture needle") + delta;
    let hover = |offset: usize| server.hover_text(doc, "add", offset);

    // The closure-parameter shadow shows its own type, never the
    // import's JSDoc.
    let shadowed = hover(at("add + 1", 1)).expect("closure shadow hover");
    assert!(shadowed.contains("add: Int"), "closure shadow: {shadowed}");
    assert!(
      !shadowed.contains("Adds two numbers"),
      "closure shadow: {shadowed}"
    );

    // The block-local `fn add` call likewise stays clean.
    let local = hover(at("add(2)", 1));
    assert!(
      local
        .as_deref()
        .is_none_or(|got| !got.contains("Adds two numbers")),
      "local-fn shadow must stay clean, got {local:?}"
    );

    // A genuine use of the import still carries the JSDoc.
    let genuine = hover(at("add(1, 2)", 1)).expect("genuine import hover");
    assert!(genuine.contains("Adds two numbers"), "genuine: {genuine}");

    let _ = std::fs::remove_dir_all(&root);
  }

  #[test]
  fn jsdoc_skips_module_let_and_ensures_result_shadows_of_an_import() {
    // Regression: the shadow walk seeded only the body it was
    // searching. A module-level `let add = 3` shadows the imported
    // `add` in every `fn` body (a function body sees all top-level
    // `let`s, wherever the `let` sits), and the synthetic `result`
    // binder shadows an imported `result` inside `#[ensures(...)]`
    // — yet uses in those scopes still carried the import's JSDoc.
    static COUNTER: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let unique = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let root = std::env::temp_dir().join(format!(
      "sumu-lsp-jsdoc-module-shadow-test-{}-{unique}",
      std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&root);
    let write = |rel: &str, text: &str| {
      let path = root.join(rel);
      std::fs::create_dir_all(path.parent().expect("parent")).expect("create dirs");
      std::fs::write(path, text).expect("write fixture");
    };
    write(
      "node_modules/libpkg/package.json",
      "{\"name\":\"libpkg\",\"type\":\"module\",\"exports\":{\".\":{\"types\":\"./index.d.ts\",\"import\":\"./index.js\"}}}",
    );
    write(
      "node_modules/libpkg/index.d.ts",
      "/** Adds two numbers. */\nexport declare function add(a: number, b: number): number;\n\
       /** The imported result value. */\nexport declare const result: number;\n",
    );
    write(
      "node_modules/libpkg/index.js",
      "export function add(a, b) { return a + b }\nexport const result = 0\n",
    );
    // `user` precedes the module-level `let add` on purpose: a `fn`
    // body sees every top-level `let` regardless of order.
    let source = "import { add, result } from 'libpkg'\n\
                  export fn user() -> Int {\n  \
                    add + 1\n\
                  }\n\
                  let add = 3\n\
                  let doubled = add + add\n\
                  #[ensures(result > 0)]\n\
                  export fn positive(x: Int) -> Int = x + 1\n\
                  export fn genuine() -> Int with Js = result\n";
    let uri = format!("file://{}/src/m.tg", root.display());

    let mut server = Server::new();
    server.open_document(uri, source.to_owned());
    let doc = server.docs.values().next().expect("open document");
    let at = |needle: &str, delta: usize| source.find(needle).expect("fixture needle") + delta;

    // Inside `user`, `add` resolves to the module-level `let`, not
    // the import: its own type shows, never the import's JSDoc.
    let module_let = server.hover_text(doc, "add", at("add + 1", 1));
    assert!(
      module_let
        .as_deref()
        .is_some_and(|got| got.contains("add: Int") && !got.contains("Adds two numbers")),
      "module-let shadow must stay clean, got {module_let:?}"
    );

    // A later top-level statement also sees the earlier `let add`.
    let later_top = server.hover_text(doc, "add", at("let doubled = add", 15));
    assert!(
      later_top
        .as_deref()
        .is_none_or(|got| !got.contains("Adds two numbers")),
      "later top-level use must stay clean, got {later_top:?}"
    );

    // `result` in `#[ensures(...)]` is the synthetic return-value
    // binder, not the imported `result`.
    let ensures = server.hover_text(doc, "result", at("ensures(result", 9));
    assert!(
      ensures
        .as_deref()
        .is_none_or(|got| !got.contains("The imported result value")),
      "ensures result must stay clean, got {ensures:?}"
    );

    // A genuine use of the imported `result` in a body still
    // carries its JSDoc.
    let genuine = server
      .hover_text(doc, "result", at("= result\n", 3))
      .expect("genuine import hover");
    assert!(
      genuine.contains("The imported result value"),
      "genuine: {genuine}"
    );

    let _ = std::fs::remove_dir_all(&root);
  }
}
