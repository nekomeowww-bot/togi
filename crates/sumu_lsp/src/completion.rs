//! Completion for `sumu_lsp`.

use togi_hir::Item;
use togi_syntax::{TextRange, TextSize};

use super::{
  server::{Document, Server},
  util::{item_name, path_suffix, symbol_name_kind},
};
use crate::json::{Json, object};

impl Server {
  /// `textDocument/completion`: real completions for the document at
  /// the cursor — member access after `.`, variants/associated items
  /// after `::`, otherwise top-level items, in-scope locals, import
  /// bindings and keywords, filtered by the identifier prefix.
  pub fn completion(&self, params: &Json) -> Json {
    let Some((doc, offset)) = self.cursor_doc(params) else {
      return Json::Null;
    };
    Json::Array(self.completion_items(doc, offset))
  }

  pub fn completion_items(&self, doc: &Document, offset: usize) -> Vec<Json> {
    let offset = offset.min(doc.text.len());
    let mut prefix_start = offset;
    while prefix_start > 0 {
      let ch = doc.text[.. prefix_start]
        .chars()
        .next_back()
        .unwrap_or('\0');
      if ch.is_alphanumeric() || ch == '_' {
        prefix_start -= ch.len_utf8();
      } else {
        break;
      }
    }
    let prefix = &doc.text[prefix_start .. offset];
    let before = &doc.text[.. prefix_start];
    let mut items: Vec<(String, i64, Option<String>)> = Vec::new();
    if let Some(type_name) = path_suffix(before, "::") {
      self.completion_after_colons(doc, &type_name, prefix, &mut items);
    } else if let Some(receiver) = path_suffix(before, ".") {
      self.completion_after_dot(doc, &receiver, offset, prefix, &mut items);
    } else {
      self.completion_general(doc, offset, prefix, &mut items);
    }
    items
      .into_iter()
      .map(|(label, kind, detail)| {
        let mut fields = vec![
          ("label", Json::String(label)),
          ("kind", Json::Number(kind.into())),
        ];
        if let Some(detail) = detail {
          fields.push(("detail", Json::String(detail)));
        }
        object(fields)
      })
      .collect()
  }

  fn completion_after_colons(
    &self,
    doc: &Document,
    type_name: &str,
    prefix: &str,
    items: &mut Vec<(String, i64, Option<String>)>,
  ) {
    let with = togi_hir::module_item_tree_with_source_map(&self.db, doc.file);
    for item in &with.tree.items {
      if let Item::Enum(enum_item) = item
        && enum_item.name == type_name
      {
        let variants = togi_types::enum_variants(&self.db, self.package, doc.file, enum_item.id);
        for variant in &variants.variants {
          push_completion(items, prefix, &variant.name, 20, None);
        }
      }
      if let Item::Function(fn_item) = item
        && fn_item
          .receiver
          .as_ref()
          .is_some_and(|r| r.base_name() == type_name)
      {
        push_completion(items, prefix, &fn_item.name, 3, None);
      }
    }
    for helper in ["decode", "encode", "inspect", "new"] {
      push_completion(items, prefix, helper, 3, None);
    }
  }

  fn completion_after_dot(
    &self,
    doc: &Document,
    receiver: &str,
    offset: usize,
    prefix: &str,
    items: &mut Vec<(String, i64, Option<String>)>,
  ) {
    let with = togi_hir::module_item_tree_with_source_map(&self.db, doc.file);
    if let Some(type_name) = self.receiver_type_name(doc, receiver, offset) {
      for item in &with.tree.items {
        if let Item::Struct(struct_item) = item
          && struct_item.name == type_name
        {
          let fields = togi_types::struct_fields(&self.db, self.package, doc.file, struct_item.id);
          for field in &fields.fields {
            if let Some(field_name) = &field.name {
              push_completion(items, prefix, field_name, 5, Some(format!("{}", field.ty)));
            }
          }
        }
        if let Item::Function(fn_item) = item
          && fn_item
            .receiver
            .as_ref()
            .is_some_and(|r| r.base_name() == type_name)
        {
          push_completion(items, prefix, &fn_item.name, 2, None);
        }
      }
    }
    for method in [
      "map", "filter", "length", "isSome", "isNone", "isOk", "isErr", "unwrapOr", "unwrap",
      "inspect", "encode", "decode", "new", "push", "get", "keys", "values", "contains",
      "toString",
    ] {
      push_completion(items, prefix, method, 2, None);
    }
  }

  fn completion_general(
    &self,
    doc: &Document,
    offset: usize,
    prefix: &str,
    items: &mut Vec<(String, i64, Option<String>)>,
  ) {
    let with = togi_hir::module_item_tree_with_source_map(&self.db, doc.file);
    for (label, detail) in self.locals_in_scope(doc, offset) {
      push_completion(items, prefix, &label, 6, Some(detail));
    }
    for item in &with.tree.items {
      match item {
        Item::Import(import) =>
          for binding in &import.bindings {
            let detail = import
              .source
              .as_ref()
              .map(|source| format!("from '{source}'"));
            push_completion(items, prefix, &binding.local, 9, detail);
          },
        _ =>
          if let Some((label, kind)) = symbol_name_kind(item) {
            let detail = item_name(item).map(|name| {
              let _ = name;
              label.clone()
            });
            push_completion(items, prefix, &label, kind, detail);
          },
      }
    }
    for keyword in [
      "fn", "let", "mut", "struct", "enum", "effect", "handle", "match", "export", "import", "if",
      "else", "return", "with", "where",
    ] {
      push_completion(items, prefix, keyword, 14, Some("keyword".to_owned()));
    }
  }

  pub fn locals_in_scope(&self, doc: &Document, offset: usize) -> Vec<(String, String)> {
    let with = togi_hir::module_item_tree_with_source_map(&self.db, doc.file);
    let mut locals: Vec<(usize, String, String)> = Vec::new();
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
      .next();
    if let Some(item_id) = item_id {
      locals.extend(self.inferred_locals(doc, offset, item_id));
    }
    locals.extend(Self::textual_locals(doc, offset));
    locals.sort_by_key(|(start, _, _)| *start);
    let mut seen = std::collections::BTreeSet::new();
    let mut out = Vec::new();
    for (_, name, detail) in locals.into_iter().rev() {
      if seen.insert(name.clone()) {
        out.push((name, detail));
      }
    }
    out
  }

  fn inferred_locals(
    &self,
    doc: &Document,
    offset: usize,
    item_id: togi_hir::ItemId,
  ) -> Vec<(usize, String, String)> {
    let mut locals: Vec<(usize, String, String)> = Vec::new();
    let body_with = togi_hir::function_body_with_source_map(&self.db, doc.file, item_id);
    let inferred = togi_types::infer_body(&self.db, self.package, doc.file, item_id);
    for (index, param) in body_with.body.params.iter().enumerate() {
      if param.name.starts_with('$') {
        continue;
      }
      let range = body_with
        .source_map
        .param_ranges
        .get(index)
        .copied()
        .unwrap_or_else(|| TextRange::new(TextSize::from(0), TextSize::from(0)));
      let ty = inferred
        .param_types
        .get(index)
        .map_or_else(|| "Unknown".to_owned(), ToString::to_string);
      locals.push((u32::from(range.start()) as usize, param.name.clone(), ty));
    }
    for binding in &inferred.bindings {
      let Some(range) = body_with
        .source_map
        .pattern_ranges
        .get(binding.pattern.index())
        .copied()
      else {
        continue;
      };
      let start = u32::from(range.start()) as usize;
      if start <= offset {
        locals.push((
          start,
          binding.name.clone(),
          format!("let {}: {}", binding.name, binding.ty),
        ));
      }
    }
    locals
  }

  fn textual_locals(doc: &Document, offset: usize) -> Vec<(usize, String, String)> {
    let mut locals: Vec<(usize, String, String)> = Vec::new();
    let before = &doc.text[.. offset.min(doc.text.len())];
    let words: Vec<(usize, &str)> = {
      let mut words = Vec::new();
      let mut start: Option<usize> = None;
      for (index, ch) in before.char_indices() {
        if ch.is_alphanumeric() || ch == '_' {
          start.get_or_insert(index);
        } else if let Some(word_start) = start.take() {
          words.push((word_start, &before[word_start .. index]));
        }
      }
      if let Some(word_start) = start {
        words.push((word_start, &before[word_start ..]));
      }
      words
    };
    for (index, word) in words.iter().enumerate() {
      if word.1 == "let"
        && let Some(&(name_start, name)) = words.get(index + 1)
        && name != "_"
      {
        locals.push((name_start, (*name).to_owned(), format!("let {name}")));
      }
      if word.1 == "fn"
        && let Some(open) = before[word.0 ..].find('(')
      {
        let params_start = word.0 + open + 1;
        let params = before[params_start ..].split(')').next().unwrap_or("");
        for segment in params.split(',') {
          let name: String = segment
            .trim_start()
            .chars()
            .take_while(|c| c.is_alphanumeric() || *c == '_')
            .collect();
          if !name.is_empty() && name != "_" && !name.starts_with('$') {
            let at = before[.. word.0 + open + 1 + segment.len()]
              .rfind(&name)
              .unwrap_or(params_start);
            locals.push((at, name.clone(), name));
          }
        }
      }
    }
    locals
  }

  /// The type name of `receiver` at `offset`, when written nearby as
  /// `receiver: Type` (parameter or annotated `let`) or when the
  /// receiver itself names a declared struct.
  pub fn receiver_type_name(
    &self,
    doc: &Document,
    receiver: &str,
    offset: usize,
  ) -> Option<String> {
    let before = &doc.text[.. offset.min(doc.text.len())];
    let needle = format!("{receiver}:");
    let mut search_from = 0usize;
    let mut found = None;
    while let Some(at) = before[search_from ..].find(&needle) {
      let at = search_from + at;
      let after = before[at + needle.len() ..].trim_start();
      let type_name: String = after
        .chars()
        .take_while(|c| c.is_alphanumeric() || *c == '_')
        .collect();
      if !type_name.is_empty() {
        found = Some(type_name);
      }
      search_from = at + needle.len();
    }
    if found.is_some() {
      return found;
    }
    let with = togi_hir::module_item_tree_with_source_map(&self.db, doc.file);
    with.tree.items.iter().find_map(|item| match item {
      Item::Struct(s) if s.name == receiver => Some(s.name.clone()),
      _ => None,
    })
  }
}

fn push_completion(
  items: &mut Vec<(String, i64, Option<String>)>,
  prefix: &str,
  label: &str,
  kind: i64,
  detail: Option<String>,
) {
  if !prefix.is_empty() && !label.starts_with(prefix) {
    return;
  }
  if items.iter().any(|(l, _, _)| l == label) {
    return;
  }
  items.push((label.to_owned(), kind, detail));
}
