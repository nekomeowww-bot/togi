//! JSON-RPC framing and message helpers: the boundary between the
//! internal [`Json`] enum and the wire `lsp_server::Message`s.
//! Framing itself is `lsp-server`'s (`Message::read`/`write`);
//! this module only converts envelopes.

use std::io::{self, Write};

use lsp_server::{Message, Notification, RequestId, Response};

use crate::json::{Json, object};

/// Builds a success response envelope for `id` carrying `result`.
pub fn response(id: RequestId, result: Json) -> Message {
  Message::Response(Response::new_ok(id, result.into_value()))
}

/// Builds an error response envelope for `id`.
pub fn error_response(id: RequestId, code: i32, message: String) -> Message {
  Message::Response(Response::new_err(id, code, message))
}

/// Builds a notification envelope.
pub fn notification(method: &str, params: Json) -> Message {
  Message::Notification(Notification {
    method: method.to_owned(),
    params: params.into_value(),
  })
}

/// The `initialize` result: capabilities and server info.
pub fn initialize_result() -> Json {
  object(vec![
    (
      "capabilities",
      object(vec![
        ("textDocumentSync", Json::Int(2)), // Incremental
        ("documentFormattingProvider", Json::Bool(true)),
        ("hoverProvider", Json::Bool(true)),
        ("definitionProvider", Json::Bool(true)),
        ("referencesProvider", Json::Bool(true)),
        ("renameProvider", Json::Bool(true)),
        ("documentSymbolProvider", Json::Bool(true)),
        (
          "codeActionProvider",
          object(vec![("quickFix", Json::Bool(true))]),
        ),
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

/// Writes one framed message via `lsp-server`.
pub fn write_message<W: Write>(writer: &mut W, message: &Message) -> io::Result<()> {
  message.write(writer)
}
