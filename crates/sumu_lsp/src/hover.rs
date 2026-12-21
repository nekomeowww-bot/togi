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
    // cursor is on the import binding itself).
    let expr = self.expr_hover(doc, word, offset);
    match (expr, self.imported_jsdoc(doc, word)) {
      (Some(base), Some(jsdoc)) => Some(format!("{jsdoc}\n\n{base}")),
      (None, Some(jsdoc)) => Some(format!("{jsdoc}\n\n{word}: Extern")),
      (base, None) => base,
    }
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
          return togi_dts::shadow::export_jsdoc(&root, source, &binding.imported);
        }
      }
    }
    None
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
