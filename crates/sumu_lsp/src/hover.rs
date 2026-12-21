//! Hover, definition and references for `sumu_lsp`.

use std::fmt::Write as _;

use togi_hir::{Expr, Item};
use togi_syntax::TextRange;

use super::{
  server::{Document, Server},
  util::{LocalDef, byte_range_usize, item_name, lsp_range, uri_parent_path, word_at_offset},
};
use crate::{
  json::{Json, object},
  position::identifier_at,
};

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
          ("kind", Json::Str("markdown".to_owned())),
          ("value", Json::Str(format!("```togi\n{text}\n```"))),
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
    let Some(range) = self.definition_range(doc, &word, offset) else {
      return Json::Null;
    };
    object(vec![
      ("uri", Json::Str(doc.uri.clone())),
      ("range", lsp_range(&doc.text, range)),
    ])
  }

  /// `textDocument/references`: every `IDENT` token in the document
  /// with the same text as the identifier under the cursor. Comments
  /// and string literals are trivia/plain-string tokens in the CST,
  /// never `IDENT`, so they are skipped automatically.
  pub fn references(&self, params: &Json) -> Json {
    let Some((doc, offset)) = self.cursor_doc(params) else {
      return Json::Null;
    };
    let tokens = self.identifier_tokens(doc);
    let Some(word) = word_at_offset(&tokens, offset) else {
      return Json::Null;
    };
    Json::Array(
      tokens
        .iter()
        .filter(|(text, _)| text == word)
        .map(|(_, range)| {
          object(vec![
            ("uri", Json::Str(doc.uri.clone())),
            ("range", lsp_range(&doc.text, *range)),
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
    // An imported JavaScript name carries its `.d.ts` JSDoc when
    // it has one (ADR-0010 row 10.3), above the inferred type the
    // cursor name expression resolves to (`Extern` when the
    // cursor is on the import binding itself). The JSDoc attaches
    // only to the import binding itself or to a name expression
    // resolving to it (`expr_hover` matched one at the cursor):
    // a same-named field, member selector or object key is
    // neither, and locals and top-level items returned above, so
    // none of them ever carry the import's JSDoc.
    let expr = self.expr_hover(doc, word, offset);
    let jsdoc = if expr.is_some() || self.on_import_binding(doc, word, offset) {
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
}
