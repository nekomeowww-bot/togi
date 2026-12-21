//! The stdio LSP server: JSON-RPC framing via `lsp-server`
//! (`Message::read`/`write`, handshake-free), the document
//! lifecycle, and the v1 features (diagnostics,
//! formatting, hover, definition, references, rename, document symbols)
//! over the shared
//! salsa database (ADR-0002, ADR-0035).

use std::{
  collections::BTreeMap,
  io::{self, BufRead, Write},
};

use lsp_server::{Message, RequestId};
use togi_db::{Database, Package, SourceFile};

use crate::{
  framing::{error_response, initialize_result, notification, response, write_message},
  json::{Json, object},
  position::position_to_offset,
  util::{
    full_range,
    kind_for_path,
    lsp_range,
    position_u32,
    splice,
    symbol_name_kind,
    text_document_uri,
    uri_to_path,
  },
};

/// One open document: its client URI, its package-relative path, the
/// current text and the salsa input holding that text.
pub struct Document {
  pub uri: String,
  pub path: String,
  pub text: String,
  pub file: SourceFile,
}

/// The server state: one salsa database kept alive between edits, the
/// open documents, and the package covering exactly those documents.
pub struct Server {
  pub db: Database,
  pub docs: BTreeMap<String, Document>,
  pub package: Package,
  pub shutdown: bool,
  /// Session cache of `.d.ts` `JSDoc` lookups for imported JS names,
  /// keyed by (importing directory, specifier, exported name):
  /// building a tsrs program per hover stalls the single-threaded
  /// server, so a lookup (a `None` included) is reused while its
  /// stamped files are unchanged — see `JsdocLookup::is_fresh` in
  /// `togi_dts`. Interior mutability because hover takes `&self`.
  pub jsdoc_cache: std::cell::RefCell<
    BTreeMap<(std::path::PathBuf, String, String), togi_dts::shadow::JsdocLookup>,
  >,
  /// Test seam: how many uncached `JSDoc` lookups (tsrs program
  /// builds) this session has performed.
  #[cfg(test)]
  pub(crate) jsdoc_builds: std::cell::Cell<usize>,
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
    let Some(message) = Message::read(&mut reader)? else {
      return Ok(i32::from(!server.shutdown));
    };
    if server.handle(message, &mut writer)? {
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
  pub fn new() -> Self {
    let db = Database::default();
    let package = Package::new(&db, String::new(), Vec::new());
    Self {
      db,
      docs: BTreeMap::new(),
      package,
      shutdown: false,
      jsdoc_cache: std::cell::RefCell::new(BTreeMap::new()),
      #[cfg(test)]
      jsdoc_builds: std::cell::Cell::new(0),
    }
  }

  pub fn rebuild_package(&mut self) {
    let files: Vec<SourceFile> = self.docs.values().map(|doc| doc.file).collect();
    self.package = Package::new(&self.db, String::new(), files);
  }

  /// Handles one message; returns `true` when the loop should exit
  /// (an `exit` notification). Responses and publish-diagnostics
  /// notifications go to `writer`.
  ///
  /// Dispatch stays lenient exactly as before the framing swap: a
  /// response-shaped message has no method and is answered as an
  /// unknown-method request, and absent (or explicit `null`) params
  /// behave as missing params. Params stay opaque: the wire `Value`
  /// converts to the internal [`Json`] only here, at the boundary.
  pub fn handle<W: Write>(&mut self, message: Message, writer: &mut W) -> io::Result<bool> {
    let (method, id, params) = match message {
      Message::Request(request) => {
        let params = Json::from_value(request.params);
        let params = (!matches!(params, Json::Null)).then_some(params);
        (request.method, Some(request.id), params)
      },
      Message::Notification(notification) => {
        let params = Json::from_value(notification.params);
        let params = (!matches!(params, Json::Null)).then_some(params);
        (notification.method, None, params)
      },
      Message::Response(response) => (String::new(), Some(response.id), None),
    };
    let method = method.as_str();
    let params = params.as_ref();
    match method {
      "exit" => return Ok(true),
      "initialized" | "$/cancelRequest" => return Ok(false),
      "textDocument/didOpen"
      | "textDocument/didChange"
      | "textDocument/didSave"
      | "textDocument/didClose" => self.handle_lifecycle(method, params, writer)?,
      _ => self.handle_request(method, id, params, writer)?,
    }
    Ok(false)
  }

  fn handle_lifecycle<W: Write>(
    &mut self,
    method: &str,
    params: Option<&Json>,
    writer: &mut W,
  ) -> io::Result<()> {
    let Some(params) = params else {
      return Ok(());
    };
    let Some(uri) = text_document_uri(params) else {
      return Ok(());
    };
    match method {
      "textDocument/didOpen" => {
        if let Some(text) = params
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
        self.change_document(params, &uri);
        self.publish(writer, &uri)?;
      },
      "textDocument/didSave" => {
        if let Some(text) = params.get("text").and_then(Json::as_str) {
          let text = text.to_owned();
          self.open_document(uri.clone(), text);
        }
        self.publish(writer, &uri)?;
      },
      "textDocument/didClose" => {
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
      },
      _ => {},
    }
    Ok(())
  }

  fn handle_request<W: Write>(
    &mut self,
    method: &str,
    id: Option<RequestId>,
    params: Option<&Json>,
    writer: &mut W,
  ) -> io::Result<()> {
    if method == "shutdown" {
      self.shutdown = true;
    }
    let Some(id) = id else {
      return Ok(());
    };
    match method {
      "initialize" => write_message(writer, &response(id, initialize_result()))?,
      "shutdown" => write_message(writer, &response(id, Json::Null))?,
      "textDocument/formatting" => {
        let result = params
          .and_then(text_document_uri)
          .and_then(|uri| self.docs.get(&uri))
          .map_or(Json::Null, Self::formatting);
        write_message(writer, &response(id, result))?;
      },
      "textDocument/hover" => {
        let result = params.map_or(Json::Null, |params| self.hover(params));
        write_message(writer, &response(id, result))?;
      },
      "textDocument/definition" => {
        let result = params.map_or(Json::Null, |params| self.definition(params));
        write_message(writer, &response(id, result))?;
      },
      "textDocument/references" => {
        let result = params.map_or(Json::Null, |params| self.references(params));
        write_message(writer, &response(id, result))?;
      },
      "textDocument/rename" => {
        let response_message = match params.map_or_else(
          || Err("missing rename params".to_owned()),
          |params| self.rename(params),
        ) {
          Ok(result) => response(id, result),
          Err(message) => error_response(id, -32602, message),
        };
        write_message(writer, &response_message)?;
      },
      "textDocument/documentSymbol" => {
        let result = params.map_or(Json::Null, |params| self.document_symbols(params));
        write_message(writer, &response(id, result))?;
      },
      "textDocument/completion" => {
        let result = params.map_or(Json::Null, |params| self.completion(params));
        write_message(writer, &response(id, result))?;
      },
      "textDocument/codeAction" => {
        let result = params.map_or(Json::Null, |params| self.code_action(params));
        write_message(writer, &response(id, result))?;
      },
      other => {
        write_message(
          writer,
          &error_response(id, -32601, format!("method not found: {other}")),
        )?;
      },
    }
    Ok(())
  }

  pub fn open_document(&mut self, uri: String, text: String) {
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
  pub fn change_document(&mut self, params: &Json, uri: &str) {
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

  pub fn formatting(doc: &Document) -> Json {
    let kind = kind_for_path(&doc.path);
    match sumu_fmt::format_source(&doc.text, kind) {
      Ok(formatted) if formatted != doc.text => Json::Array(vec![object(vec![
        ("range", lsp_range(&doc.text, full_range(&doc.text))),
        ("newText", Json::Str(formatted)),
      ])]),
      _ => Json::Null,
    }
  }

  pub fn document_symbols(&self, params: &Json) -> Json {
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

  pub fn cursor_doc(&self, params: &Json) -> Option<(&Document, usize)> {
    let uri = text_document_uri(params)?;
    let doc = self.docs.get(&uri)?;
    let position = params.get("position")?;
    let line = position_u32(position, "line")?;
    let character = position_u32(position, "character")?;
    Some((doc, position_to_offset(&doc.text, line, character)))
  }
}
