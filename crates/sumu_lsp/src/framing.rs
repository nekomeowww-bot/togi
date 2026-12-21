//! JSON-RPC framing and message helpers.

use std::io::{self, BufRead, Write};

use crate::json::{Json, object};

pub fn error_response(id: Json, code: i64, message: String) -> Json {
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

pub fn response(id: Json, result: Json) -> Json {
  Json::Object(vec![
    ("jsonrpc".to_owned(), Json::Str("2.0".to_owned())),
    ("id".to_owned(), id),
    ("result".to_owned(), result),
  ])
}

pub fn notification(method: &str, params: Json) -> Json {
  Json::Object(vec![
    ("jsonrpc".to_owned(), Json::Str("2.0".to_owned())),
    ("method".to_owned(), Json::Str(method.to_owned())),
    ("params".to_owned(), params),
  ])
}

pub fn write_message<W: Write>(writer: &mut W, message: &Json) -> io::Result<()> {
  let body = message.stringify();
  writer.write_all(format!("Content-Length: {}\r\n\r\n", body.len()).as_bytes())?;
  writer.write_all(body.as_bytes())?;
  writer.flush()
}

pub fn read_message<R: BufRead>(reader: &mut R) -> io::Result<Option<Json>> {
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
