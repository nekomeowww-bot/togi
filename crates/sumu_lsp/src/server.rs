//! The stdio LSP server: JSON-RPC framing over `Content-Length`
//! headers, the document lifecycle, and the v1 features (diagnostics,
//! formatting, hover, definition, document symbols) over the shared
//! salsa database (ADR-0002, ADR-0035).

use std::{
  collections::BTreeMap,
  fmt::Write as _,
  io::{self, BufRead, Write},
};

use togi_db::{Database, Package, SourceFile};
use togi_hir::{Expr, Item};
use togi_syntax::{FileKind, TextRange, TextSize};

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
      "textDocument/documentSymbol" =>
        if let Some(id) = id {
          let result = params.map_or(Json::Null, |params| self.document_symbols(params));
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

fn initialize_result() -> Json {
  object(vec![
    (
      "capabilities",
      object(vec![
        ("textDocumentSync", Json::Int(1)), // Full
        ("documentFormattingProvider", Json::Bool(true)),
        ("hoverProvider", Json::Bool(true)),
        ("definitionProvider", Json::Bool(true)),
        ("documentSymbolProvider", Json::Bool(true)),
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
