//! The stdio LSP server: JSON-RPC framing over `Content-Length`
//! headers, the document lifecycle, and the v1 features (diagnostics,
//! formatting, hover, definition, references, rename, document symbols)
//! over the shared
//! salsa database (ADR-0002, ADR-0035).

use std::{
  collections::BTreeMap,
  fmt::Write as _,
  io::{self, BufRead, Write},
};

use togi_db::{Database, Package, SourceFile};
use togi_hir::{Expr, Item};
use togi_syntax::{
  FileKind,
  TextRange,
  TextSize,
  TogiSyntaxElement,
  TogiSyntaxKind,
  TogiSyntaxNode,
};

use crate::{
  json::{Json, object},
  position::{identifier_at, position_to_offset, range_positions},
};

/// One open document: its client URI, its package-relative path, the
/// current text and the salsa input holding that text.
struct Document {
  uri: String,
  path: String,
  text: String,
  file: SourceFile,
}

/// The server state: one salsa database kept alive between edits, the
/// open documents, and the package covering exactly those documents.
struct Server {
  db: Database,
  docs: BTreeMap<String, Document>,
  package: Package,
  shutdown: bool,
}

/// Runs the LSP server loop over `reader`/`writer` until an `exit`
/// notification or EOF, returning the process exit code the LSP
/// lifecycle prescribes: 0 when `shutdown` was received, 1 otherwise.
///
/// # Errors
///
/// Returns the first I/O error from the streams, or an `InvalidData`
/// error for a malformed header block or message body.
pub fn serve<R: BufRead, W: Write>(mut reader: R, mut writer: W) -> io::Result<i32> {
  let mut server = Server::new();
  loop {
    let Some(message) = read_message(&mut reader)? else {
      return Ok(i32::from(!server.shutdown));
    };
    if server.handle(&message, &mut writer)? {
      return Ok(i32::from(!server.shutdown));
    }
  }
}

/// Runs the server over stdin/stdout (the `sumu lsp` wiring).
///
/// # Errors
///
/// See [`serve`].
pub fn serve_stdio() -> io::Result<i32> {
  let stdin = io::stdin();
  let stdout = io::stdout();
  serve(stdin.lock(), stdout.lock())
}

impl Server {
  fn new() -> Self {
    let db = Database::default();
    let package = Package::new(&db, String::new(), Vec::new());
    Self {
      db,
      docs: BTreeMap::new(),
      package,
      shutdown: false,
    }
  }

  fn rebuild_package(&mut self) {
    let files: Vec<SourceFile> = self.docs.values().map(|doc| doc.file).collect();
    self.package = Package::new(&self.db, String::new(), files);
  }

  /// Handles one message; returns `true` when the loop should exit
  /// (an `exit` notification). Responses and publish-diagnostics
  /// notifications go to `writer`.
  #[allow(clippy::too_many_lines, reason = "one match over the v1 methods")]
  fn handle<W: Write>(&mut self, message: &Json, writer: &mut W) -> io::Result<bool> {
    let method = message.get("method").and_then(Json::as_str).unwrap_or("");
    let id = message.get("id").cloned();
    let params = message.get("params");
    match method {
      "exit" => return Ok(true),
      "initialize" =>
        if let Some(id) = id {
          write_message(writer, &response(id, initialize_result()))?;
        },
      "initialized" | "$/cancelRequest" => {},
      "shutdown" => {
        self.shutdown = true;
        if let Some(id) = id {
          write_message(writer, &response(id, Json::Null))?;
        }
      },
      "textDocument/didOpen" => {
        if let Some(params) = params
          && let Some(uri) = text_document_uri(params)
          && let Some(text) = params
            .get("textDocument")
            .and_then(|doc| doc.get("text"))
            .and_then(Json::as_str)
        {
          let text = text.to_owned();
          self.open_document(uri.clone(), text);
          self.publish(writer, &uri)?;
        }
      },
      "textDocument/didChange" => {
        if let Some(params) = params
          && let Some(uri) = text_document_uri(params)
        {
          self.change_document(params, &uri);
          self.publish(writer, &uri)?;
        }
      },
      "textDocument/didSave" => {
        if let Some(params) = params
          && let Some(uri) = text_document_uri(params)
        {
          if let Some(text) = params.get("text").and_then(Json::as_str) {
            let text = text.to_owned();
            self.open_document(uri.clone(), text);
          }
          self.publish(writer, &uri)?;
        }
      },
      "textDocument/didClose" => {
        if let Some(params) = params
          && let Some(uri) = text_document_uri(params)
        {
          self.docs.remove(&uri);
          self.rebuild_package();
          write_message(
            writer,
            &notification(
              "textDocument/publishDiagnostics",
              object(vec![
                ("uri", Json::Str(uri)),
                ("diagnostics", Json::Array(Vec::new())),
              ]),
            ),
          )?;
        }
      },
      "textDocument/formatting" =>
        if let Some(id) = id {
          let result = params
            .and_then(text_document_uri)
            .and_then(|uri| self.docs.get(&uri))
            .map_or(Json::Null, Self::formatting);
          write_message(writer, &response(id, result))?;
        },
      "textDocument/hover" =>
        if let Some(id) = id {
          let result = params.map_or(Json::Null, |params| self.hover(params));
          write_message(writer, &response(id, result))?;
        },
      "textDocument/definition" =>
        if let Some(id) = id {
          let result = params.map_or(Json::Null, |params| self.definition(params));
          write_message(writer, &response(id, result))?;
        },
      "textDocument/references" =>
        if let Some(id) = id {
          let result = params.map_or(Json::Null, |params| self.references(params));
          write_message(writer, &response(id, result))?;
        },
      "textDocument/rename" =>
        if let Some(id) = id {
          let response_json = match params.map_or_else(
            || Err("missing rename params".to_owned()),
            |params| self.rename(params),
          ) {
            Ok(result) => response(id, result),
            Err(message) => error_response(id, -32602, message),
          };
          write_message(writer, &response_json)?;
        },
      "textDocument/documentSymbol" =>
        if let Some(id) = id {
          let result = params.map_or(Json::Null, |params| self.document_symbols(params));
          write_message(writer, &response(id, result))?;
        },
      "textDocument/completion" =>
        if let Some(id) = id {
          let result = params.map_or(Json::Null, |params| self.completion(params));
          write_message(writer, &response(id, result))?;
        },
      other =>
        if let Some(id) = id {
          write_message(
            writer,
            &Json::Object(vec![
              ("jsonrpc".to_owned(), Json::Str("2.0".to_owned())),
              ("id".to_owned(), id),
              (
                "error".to_owned(),
                object(vec![
                  ("code", Json::Int(-32601)),
                  ("message", Json::Str(format!("method not found: {other}"))),
                ]),
              ),
            ]),
          )?;
        },
    }
    Ok(false)
  }

  fn open_document(&mut self, uri: String, text: String) {
    if let Some(doc) = self.docs.get_mut(&uri) {
      // A fresh salsa input replaces the old one: `set_text` would
      // need the `salsa` crate itself in scope, and recreating the
      // input (plus the package below) keeps every query correct
      // without a new dependency edge.
      let path = doc.path.clone();
      let kind = kind_for_path(&path);
      doc.file = SourceFile::new(&self.db, path, text.clone(), kind);
      doc.text = text;
      self.rebuild_package();
      return;
    }
    let path = uri_to_path(&uri);
    let kind = kind_for_path(&path);
    let file = SourceFile::new(&self.db, path.clone(), text.clone(), kind);
    self.docs.insert(uri.clone(), Document {
      uri,
      path,
      text,
      file,
    });
    self.rebuild_package();
  }

  /// Applies a full-sync change set: each entry either replaces the
  /// whole text or, when it carries a range, splices that range.
  fn change_document(&mut self, params: &Json, uri: &str) {
    let Some(changes) = params
      .get("contentChanges")
      .and_then(|changes| match changes {
        Json::Array(items) => Some(items),
        _ => None,
      })
    else {
      return;
    };
    let mut text = self
      .docs
      .get(uri)
      .map_or_else(String::new, |doc| doc.text.clone());
    for change in changes {
      let Some(new_text) = change.get("text").and_then(Json::as_str) else {
        continue;
      };
      text = change.get("range").map_or_else(
        || new_text.to_owned(),
        |range| splice(&text, range, new_text),
      );
    }
    self.open_document(uri.to_owned(), text);
  }

  fn publish<W: Write>(&self, writer: &mut W, uri: &str) -> io::Result<()> {
    let diagnostics = self
      .docs
      .get(uri)
      .map_or_else(Vec::new, |doc| self.diagnostics(doc));
    write_message(
      writer,
      &notification(
        "textDocument/publishDiagnostics",
        object(vec![
          ("uri", Json::Str(uri.to_owned())),
          ("diagnostics", Json::Array(diagnostics)),
        ]),
      ),
    )
  }

  /// Compiler diagnostics (the whole-compiler gate of `togi_types`),
  /// shadow-TypeScript extern diagnostics when the core gate is
  /// clean (ADR-0019 slice B), plus `sumu_lint` findings, in source
  /// order, as LSP diagnostics.
  fn diagnostics(&self, doc: &Document) -> Vec<Json> {
    // (start, end, severity, code, message) so sorting/dedup is by value.
    let mut found: Vec<(u32, u32, i64, String, String)> = Vec::new();
    let mut core_has_error = false;
    for diagnostic in togi_types::module_diagnostics(&self.db, self.package, doc.file) {
      let (start, end) = diagnostic.range().map_or((0, 0), |range| {
        (u32::from(range.start()), u32::from(range.end()))
      });
      core_has_error |= !diagnostic.is_warning();
      let severity = if diagnostic.is_warning() { 2 } else { 1 };
      found.push((
        start,
        end,
        severity,
        diagnostic.code().to_owned(),
        diagnostic.message().to_owned(),
      ));
    }
    if !core_has_error {
      let root = uri_parent_path(&doc.uri, &doc.path);
      for diagnostic in togi_dts::check_module_externs(&self.db, self.package, doc.file, &root) {
        let (start, end) = diagnostic.range().map_or((0, 0), |range| {
          (u32::from(range.start()), u32::from(range.end()))
        });
        found.push((
          start,
          end,
          1,
          diagnostic.code().to_owned(),
          diagnostic.message().to_owned(),
        ));
      }
    }
    for diagnostic in sumu_lint::lint_file(
      &self.db,
      self.package,
      doc.file,
      &sumu_lint::LintConfig::default(),
    ) {
      let severity = match diagnostic.severity {
        sumu_lint::Severity::Warning => 2,
        sumu_lint::Severity::Error => 1,
      };
      found.push((
        u32::from(diagnostic.range.start()),
        u32::from(diagnostic.range.end()),
        severity,
        diagnostic.code.to_owned(),
        diagnostic.message,
      ));
    }
    found.sort();
    found.dedup();
    found
      .into_iter()
      .map(|(start, end, severity, code, message)| {
        object(vec![
          ("range", byte_range(&doc.text, start, end)),
          ("severity", Json::Int(severity)),
          ("code", Json::Str(code)),
          ("message", Json::Str(message)),
          ("source", Json::Str("togi/sumu".to_owned())),
        ])
      })
      .collect()
  }

  fn formatting(doc: &Document) -> Json {
    let kind = kind_for_path(&doc.path);
    match sumu_fmt::format_source(&doc.text, kind) {
      Ok(formatted) if formatted != doc.text => Json::Array(vec![object(vec![
        ("range", lsp_range(&doc.text, full_range(&doc.text))),
        ("newText", Json::Str(formatted)),
      ])]),
      _ => Json::Null,
    }
  }

  fn hover(&self, params: &Json) -> Json {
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

  fn definition(&self, params: &Json) -> Json {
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
  fn references(&self, params: &Json) -> Json {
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

  /// `textDocument/rename`: a `WorkspaceEdit` replacing every
  /// matching identifier token (comments and strings untouched).
  ///
  /// # Errors
  ///
  /// Returns an error message when `newName` is missing or is not a
  /// valid non-keyword togi identifier.
  fn rename(&self, params: &Json) -> Result<Json, String> {
    let new_name = params
      .get("newName")
      .and_then(Json::as_str)
      .ok_or_else(|| "missing `newName`".to_owned())?;
    if !is_valid_new_name(new_name) {
      return Err(format!(
        "invalid new name `{new_name}`: not a valid non-keyword identifier"
      ));
    }
    let Some((doc, offset)) = self.cursor_doc(params) else {
      return Ok(Json::Null);
    };
    let tokens = self.identifier_tokens(doc);
    let Some(word) = word_at_offset(&tokens, offset) else {
      return Ok(Json::Null);
    };
    let edits: Vec<Json> = tokens
      .iter()
      .filter(|(text, _)| text == word)
      .map(|(_, range)| {
        object(vec![
          ("range", lsp_range(&doc.text, *range)),
          ("newText", Json::Str(new_name.to_owned())),
        ])
      })
      .collect();
    Ok(object(vec![(
      "changes",
      object(vec![(&doc.uri, Json::Array(edits))]),
    )]))
  }

  /// All `IDENT`/`JSX_IDENT` tokens of the document's CST, in source
  /// order, with their trimmed text and range.
  fn identifier_tokens(&self, doc: &Document) -> Vec<(String, TextRange)> {
    let parsed = togi_db::parse(&self.db, doc.file);
    let mut tokens = Vec::new();
    collect_identifier_tokens(&parsed.syntax(), &mut tokens);
    tokens
  }

  fn document_symbols(&self, params: &Json) -> Json {
    let Some(uri) = text_document_uri(params) else {
      return Json::Null;
    };
    let Some(doc) = self.docs.get(&uri) else {
      return Json::Null;
    };
    let with = togi_hir::module_item_tree_with_source_map(&self.db, doc.file);
    let mut symbols = Vec::new();
    for (item, item_map) in with.tree.items.iter().zip(&with.source_map.items) {
      let Some((name, kind)) = symbol_name_kind(item) else {
        continue;
      };
      symbols.push(object(vec![
        ("name", Json::Str(name)),
        ("kind", Json::Int(kind)),
        ("range", lsp_range(&doc.text, item_map.range)),
        (
          "selectionRange",
          lsp_range(&doc.text, item_map.name.unwrap_or(item_map.range)),
        ),
      ]));
    }
    Json::Array(symbols)
  }

  /// `textDocument/completion`: real completions for the document at
  /// the cursor — member access after `.`, variants/associated items
  /// after `::`, otherwise top-level items, in-scope locals, import
  /// bindings and keywords, filtered by the identifier prefix.
  fn completion(&self, params: &Json) -> Json {
    let Some((doc, offset)) = self.cursor_doc(params) else {
      return Json::Null;
    };
    Json::Array(self.completion_items(doc, offset))
  }

  #[allow(clippy::too_many_lines, reason = "one pass per completion context")]
  fn completion_items(&self, doc: &Document, offset: usize) -> Vec<Json> {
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
    let push = |label: &str,
                kind: i64,
                detail: Option<String>,
                items: &mut Vec<(String, i64, Option<String>)>| {
      if !prefix.is_empty() && !label.starts_with(prefix) {
        return;
      }
      if items.iter().any(|(l, _, _)| l == label) {
        return;
      }
      items.push((label.to_owned(), kind, detail));
    };

    let with = togi_hir::module_item_tree_with_source_map(&self.db, doc.file);

    if let Some(type_name) = path_suffix(before, "::") {
      // After `Type::`: enum variants, associated functions of the
      // type, and the conventional associated helpers.
      for item in &with.tree.items {
        if let Item::Enum(enum_item) = item
          && enum_item.name == type_name
        {
          let variants = togi_types::enum_variants(&self.db, self.package, doc.file, enum_item.id);
          for variant in &variants.variants {
            push(&variant.name, 20, None, &mut items);
          }
        }
        if let Item::Function(fn_item) = item
          && fn_item
            .receiver
            .as_ref()
            .is_some_and(|r| r.base_name() == type_name)
        {
          push(&fn_item.name, 3, None, &mut items);
        }
      }
      for helper in ["decode", "encode", "inspect", "new"] {
        push(helper, 3, None, &mut items);
      }
    } else if let Some(receiver) = path_suffix(before, ".") {
      // After `value.`: struct fields when the receiver's type is
      // identifiable, plus the common collection/string/option
      // method set.
      if let Some(type_name) = self.receiver_type_name(doc, &receiver, offset) {
        for item in &with.tree.items {
          if let Item::Struct(struct_item) = item
            && struct_item.name == type_name
          {
            let fields =
              togi_types::struct_fields(&self.db, self.package, doc.file, struct_item.id);
            for field in &fields.fields {
              if let Some(field_name) = &field.name {
                push(field_name, 5, Some(format!("{}", field.ty)), &mut items);
              }
            }
          }
          if let Item::Function(fn_item) = item
            && fn_item
              .receiver
              .as_ref()
              .is_some_and(|r| r.base_name() == type_name)
          {
            push(&fn_item.name, 2, None, &mut items);
          }
        }
      }
      for method in [
        "map", "filter", "length", "isSome", "isNone", "isOk", "isErr", "unwrapOr", "unwrap",
        "inspect", "encode", "decode", "new", "push", "get", "keys", "values", "contains",
        "toString",
      ] {
        push(method, 2, None, &mut items);
      }
    } else {
      // General position: locals in scope first, then top-level
      // declared items and import bindings, then keywords.
      for (label, detail) in self.locals_in_scope(doc, offset) {
        push(&label, 6, Some(detail), &mut items);
      }
      for item in &with.tree.items {
        match item {
          Item::Import(import) =>
            for binding in &import.bindings {
              let detail = import
                .source
                .as_ref()
                .map(|source| format!("from '{source}'"));
              push(&binding.local, 9, detail, &mut items);
            },
          _ =>
            if let Some((label, kind)) = symbol_name_kind(item) {
              let detail = item_name(item).map(|name| {
                let _ = name;
                label.clone()
              });
              push(&label, kind, detail, &mut items);
            },
        }
      }
      for keyword in [
        "fn", "let", "mut", "struct", "enum", "effect", "handle", "match", "export", "import",
        "if", "else", "return", "with", "where",
      ] {
        push(keyword, 14, Some("keyword".to_owned()), &mut items);
      }
    }

    items
      .into_iter()
      .map(|(label, kind, detail)| {
        let mut fields = vec![("label", Json::Str(label)), ("kind", Json::Int(kind))];
        if let Some(detail) = detail {
          fields.push(("detail", Json::Str(detail)));
        }
        object(fields)
      })
      .collect()
  }

  /// `(name, detail)` for parameters and `let` bindings declared
  /// before `offset` in the item containing it, nearest first.
  #[allow(
    clippy::too_many_lines,
    reason = "inferred locals plus textual fallback"
  )]
  fn locals_in_scope(&self, doc: &Document, offset: usize) -> Vec<(String, String)> {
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
    }
    // Textual fallback: inference yields nothing for a body that does
    // not lower (e.g. mid-typing `point.`), but `let` bindings and
    // parameter names written before the cursor are still in scope.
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

  /// The type name of `receiver` at `offset`, when written nearby as
  /// `receiver: Type` (parameter or annotated `let`) or when the
  /// receiver itself names a declared struct.
  fn receiver_type_name(&self, doc: &Document, receiver: &str, offset: usize) -> Option<String> {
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

  fn cursor_doc(&self, params: &Json) -> Option<(&Document, usize)> {
    let uri = text_document_uri(params)?;
    let doc = self.docs.get(&uri)?;
    let position = params.get("position")?;
    let line = position_u32(position, "line")?;
    let character = position_u32(position, "character")?;
    Some((doc, position_to_offset(&doc.text, line, character)))
  }

  /// The hover text for `word` at `offset`: a local binding/parameter
  /// in scope, else a top-level item signature, else the inferred
  /// type of the name expression under the cursor.
  fn hover_text(&self, doc: &Document, word: &str, offset: usize) -> Option<String> {
    if let Some(local) = self.local_at(doc, word, offset) {
      return Some(local.hover);
    }
    let with = togi_hir::module_item_tree_with_source_map(&self.db, doc.file);
    for item in &with.tree.items {
      if item_name(item) == Some(word) {
        return self.top_level_hover(doc, item);
      }
    }
    self.expr_hover(doc, word, offset)
  }

  fn definition_range(&self, doc: &Document, word: &str, offset: usize) -> Option<TextRange> {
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
  fn local_at(&self, doc: &Document, word: &str, offset: usize) -> Option<LocalDef> {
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

  fn expr_hover(&self, doc: &Document, word: &str, offset: usize) -> Option<String> {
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

  #[allow(clippy::too_many_lines, reason = "one arm per top-level item kind")]
  fn top_level_hover(&self, doc: &Document, item: &Item) -> Option<String> {
    match item {
      Item::Function(fn_item) => {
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
      },
      Item::Struct(struct_item) => {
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
      },
      Item::Enum(enum_item) => {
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
      },
      Item::TypeAlias(alias_item) => {
        let target = togi_types::type_alias_target(&self.db, self.package, doc.file, alias_item.id);
        let ty = target.ty.unwrap_or_else(togi_types::Type::unknown);
        Some(format!("type {} = {ty}", alias_item.name))
      },
      Item::Effect(effect_item) => {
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
      },
      Item::EffectAlias(alias_item) => {
        let text = alias_item
          .effects
          .iter()
          .map(|term| term.name.clone())
          .collect::<Vec<_>>()
          .join(" + ");
        Some(format!("effect {} = {text}", alias_item.name))
      },
      _ => None,
    }
  }
}

/// A local definition candidate found in a body.
struct LocalDef {
  range: TextRange,
  hover: String,
}

/// If `before` (the text before the current identifier prefix) ends
/// with `suffix`, the identifier immediately preceding it: the type
/// name in `Shape::` or the receiver in `point.`.
fn path_suffix(before: &str, suffix: &str) -> Option<String> {
  let head = before.trim_end_matches([' ', '\t']).strip_suffix(suffix)?;
  let name: String = head
    .chars()
    .rev()
    .take_while(|c| c.is_alphanumeric() || *c == '_')
    .collect::<Vec<_>>()
    .into_iter()
    .rev()
    .collect();
  if name.is_empty() { None } else { Some(name) }
}

/// The declared name of a top-level item, if it has one.
fn item_name(item: &Item) -> Option<&str> {
  match item {
    Item::Function(item) => Some(&item.name),
    Item::Struct(item) => Some(&item.name),
    Item::Enum(item) => Some(&item.name),
    Item::TypeAlias(item) => Some(&item.name),
    Item::Effect(item) => Some(&item.name),
    Item::EffectAlias(item) => Some(&item.name),
    _ => None,
  }
}

/// `(name, LSP SymbolKind)` for document symbols.
fn symbol_name_kind(item: &Item) -> Option<(String, i64)> {
  match item {
    Item::Function(item) => {
      let name = item.receiver.as_ref().map_or_else(
        || item.name.clone(),
        |receiver| {
          format!(
            "{}::{}",
            receiver.names.last().map_or("", String::as_str),
            item.name
          )
        },
      );
      Some((name, 12)) // Function
    },
    Item::Struct(item) => Some((item.name.clone(), 23)), // Struct
    Item::Enum(item) => Some((item.name.clone(), 10)),   // Enum
    Item::TypeAlias(item) => Some((item.name.clone(), 11)), // Interface (type)
    Item::Effect(item) => Some((item.name.clone(), 5)),  // Class (effect)
    Item::EffectAlias(item) => Some((item.name.clone(), 5)),
    _ => None,
  }
}

/// Collects `IDENT` (and JSX) tokens under `node` recursively.
fn collect_identifier_tokens(node: &TogiSyntaxNode, out: &mut Vec<(String, TextRange)>) {
  for element in node.children_with_tokens() {
    match element {
      TogiSyntaxElement::Token(token)
        if matches!(
          token.kind(),
          TogiSyntaxKind::IDENT | TogiSyntaxKind::JSX_IDENT
        ) =>
      {
        out.push((token.text_trimmed().to_owned(), token.text_trimmed_range()));
      },
      TogiSyntaxElement::Node(child) => collect_identifier_tokens(&child, out),
      TogiSyntaxElement::Token(_) => {},
    }
  }
}

/// The identifier text whose token range contains `offset` (the end
/// boundary also counts, for a cursor just past the last character).
fn word_at_offset(tokens: &[(String, TextRange)], offset: usize) -> Option<&str> {
  tokens.iter().find_map(|(text, range)| {
    let start = u32::from(range.start()) as usize;
    let end = u32::from(range.end()) as usize;
    (start <= offset && offset <= end).then_some(text.as_str())
  })
}

/// Whether `name` can be written where an identifier is expected: a
/// valid identifier shape and not a reserved word.
fn is_valid_new_name(name: &str) -> bool {
  let mut chars = name.chars();
  let Some(first) = chars.next() else {
    return false;
  };
  if !(first.is_alphabetic() || first == '_') {
    return false;
  }
  if name == "_" {
    return false;
  }
  if !chars.all(|ch| ch.is_alphanumeric() || ch == '_') {
    return false;
  }
  !TogiSyntaxKind::from_keyword(name).is_some_and(TogiSyntaxKind::is_keyword)
}

fn error_response(id: Json, code: i64, message: String) -> Json {
  Json::Object(vec![
    ("jsonrpc".to_owned(), Json::Str("2.0".to_owned())),
    ("id".to_owned(), id),
    (
      "error".to_owned(),
      object(vec![
        ("code", Json::Int(code)),
        ("message", Json::Str(message)),
      ]),
    ),
  ])
}

fn initialize_result() -> Json {
  object(vec![
    (
      "capabilities",
      object(vec![
        ("textDocumentSync", Json::Int(1)), // Full
        ("documentFormattingProvider", Json::Bool(true)),
        ("hoverProvider", Json::Bool(true)),
        ("definitionProvider", Json::Bool(true)),
        ("referencesProvider", Json::Bool(true)),
        ("renameProvider", Json::Bool(true)),
        ("documentSymbolProvider", Json::Bool(true)),
        (
          "completionProvider",
          object(vec![(
            "triggerCharacters",
            Json::Array(vec![Json::Str(".".to_owned()), Json::Str(":".to_owned())]),
          )]),
        ),
      ]),
    ),
    (
      "serverInfo",
      object(vec![
        ("name", Json::Str("sumu_lsp".to_owned())),
        ("version", Json::Str(env!("CARGO_PKG_VERSION").to_owned())),
      ]),
    ),
  ])
}

fn response(id: Json, result: Json) -> Json {
  Json::Object(vec![
    ("jsonrpc".to_owned(), Json::Str("2.0".to_owned())),
    ("id".to_owned(), id),
    ("result".to_owned(), result),
  ])
}

fn notification(method: &str, params: Json) -> Json {
  Json::Object(vec![
    ("jsonrpc".to_owned(), Json::Str("2.0".to_owned())),
    ("method".to_owned(), Json::Str(method.to_owned())),
    ("params".to_owned(), params),
  ])
}

fn write_message<W: Write>(writer: &mut W, message: &Json) -> io::Result<()> {
  let body = message.stringify();
  writer.write_all(format!("Content-Length: {}\r\n\r\n", body.len()).as_bytes())?;
  writer.write_all(body.as_bytes())?;
  writer.flush()
}

fn read_message<R: BufRead>(reader: &mut R) -> io::Result<Option<Json>> {
  let mut content_length: Option<usize> = None;
  loop {
    let mut line = String::new();
    let read = reader.read_line(&mut line)?;
    if read == 0 {
      return Ok(None);
    }
    let trimmed = line.trim_end_matches(['\r', '\n']);
    if trimmed.is_empty() {
      break;
    }
    if let Some((name, value)) = trimmed.split_once(':')
      && name.trim().eq_ignore_ascii_case("content-length")
    {
      content_length = value.trim().parse::<usize>().ok();
    }
  }
  let Some(length) = content_length else {
    return Err(io::Error::new(
      io::ErrorKind::InvalidData,
      "missing Content-Length header",
    ));
  };
  let mut body = vec![0u8; length];
  reader.read_exact(&mut body)?;
  let text = String::from_utf8(body)
    .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "message body is not UTF-8"))?;
  Json::parse(&text)
    .map(Some)
    .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "message body is not JSON"))
}

fn text_document_uri(params: &Json) -> Option<String> {
  params
    .get("textDocument")?
    .get("uri")?
    .as_str()
    .map(ToOwned::to_owned)
}

fn position_u32(position: &Json, key: &str) -> Option<u32> {
  position
    .get(key)?
    .as_i64()
    .map(|value| u32::try_from(value.max(0)).unwrap_or(u32::MAX))
}

fn splice(text: &str, range: &Json, replacement: &str) -> String {
  let start = range.get("start");
  let end = range.get("end");
  let (Some(start), Some(end)) = (start, end) else {
    return replacement.to_owned();
  };
  let Some(start_line) = position_u32(start, "line") else {
    return replacement.to_owned();
  };
  let Some(start_char) = position_u32(start, "character") else {
    return replacement.to_owned();
  };
  let Some(end_line) = position_u32(end, "line") else {
    return replacement.to_owned();
  };
  let Some(end_char) = position_u32(end, "character") else {
    return replacement.to_owned();
  };
  let start = position_to_offset(text, start_line, start_char);
  let end = position_to_offset(text, end_line, end_char).max(start);
  let mut out = String::with_capacity(text.len() + replacement.len());
  out.push_str(&text[.. start]);
  out.push_str(replacement);
  out.push_str(&text[end.min(text.len()) ..]);
  out
}

fn lsp_position((line, character): (u32, u32)) -> Json {
  object(vec![
    ("line", Json::Int(i64::from(line))),
    ("character", Json::Int(i64::from(character))),
  ])
}

fn lsp_range(text: &str, range: TextRange) -> Json {
  let (start, end) = range_positions(text, range);
  object(vec![
    ("start", lsp_position(start)),
    ("end", lsp_position(end)),
  ])
}

fn byte_range(text: &str, start: u32, end: u32) -> Json {
  lsp_range(
    text,
    TextRange::new(TextSize::from(start), TextSize::from(end)),
  )
}

fn byte_range_usize(text: &str, start: usize, end: usize) -> Json {
  byte_range(
    text,
    u32::try_from(start).unwrap_or(u32::MAX),
    u32::try_from(end).unwrap_or(u32::MAX),
  )
}

fn full_range(text: &str) -> TextRange {
  TextRange::new(
    TextSize::from(0),
    TextSize::from(u32::try_from(text.len()).unwrap_or(u32::MAX)),
  )
}

/// The on-disk directory containing a document (the extern
/// check's project root): from the URI when it is a `file://` URI,
/// else the package-relative path's parent.
fn uri_parent_path(uri: &str, path: &str) -> std::path::PathBuf {
  let candidate = if uri.starts_with("file://") {
    percent_decode(uri.strip_prefix("file://").unwrap_or(uri))
  } else {
    path.to_owned()
  };
  std::path::Path::new(&candidate).parent().map_or_else(
    || std::path::PathBuf::from("."),
    std::path::Path::to_path_buf,
  )
}

/// The package-relative path for a document URI: the decoded path with
/// the leading `/` removed, so relative specifiers resolve lexically.
fn uri_to_path(uri: &str) -> String {
  let path = uri.strip_prefix("file://").unwrap_or(uri);
  let decoded = percent_decode(path);
  let trimmed = decoded.trim_start_matches('/');
  if trimmed.is_empty() {
    uri.to_owned()
  } else {
    trimmed.to_owned()
  }
}

fn percent_decode(text: &str) -> String {
  let bytes = text.as_bytes();
  let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
  let mut index = 0;
  while index < bytes.len() {
    if bytes[index] == b'%'
      && index + 2 < bytes.len()
      && let Ok(byte) = u8::from_str_radix(
        std::str::from_utf8(&bytes[index + 1 .. index + 3]).unwrap_or("zz"),
        16,
      )
    {
      out.push(byte);
      index += 3;
    } else {
      out.push(bytes[index]);
      index += 1;
    }
  }
  String::from_utf8_lossy(&out).into_owned()
}

fn kind_for_path(path: &str) -> FileKind {
  path
    .rsplit('.')
    .next()
    .and_then(FileKind::from_extension)
    .unwrap_or(FileKind::Tg)
}
