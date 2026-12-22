//! Shared LSP helpers: JSON-RPC framing, positions, URIs and symbols.

use togi_hir::Item;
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
  position::{position_to_offset, range_positions},
};

/// One occurrence of a symbol: the document it is in (URI plus the
/// text ranges are computed against), and its byte range there.
pub struct SymbolLocation {
  pub uri: String,
  pub text: String,
  pub range: TextRange,
}

/// A local definition candidate found in a body.
pub struct LocalDef {
  pub range: TextRange,
  pub hover: String,
}

/// If `before` (the text before the current identifier prefix) ends
/// with `suffix`, the identifier immediately preceding it: the type
/// name in `Shape::` or the receiver in `point.`.
pub fn path_suffix(before: &str, suffix: &str) -> Option<String> {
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
pub fn item_name(item: &Item) -> Option<&str> {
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
pub fn symbol_name_kind(item: &Item) -> Option<(String, i64)> {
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
pub fn collect_identifier_tokens(node: &TogiSyntaxNode, out: &mut Vec<(String, TextRange)>) {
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
pub fn word_at_offset(tokens: &[(String, TextRange)], offset: usize) -> Option<&str> {
  tokens.iter().find_map(|(text, range)| {
    let start = u32::from(range.start()) as usize;
    let end = u32::from(range.end()) as usize;
    (start <= offset && offset <= end).then_some(text.as_str())
  })
}

/// Whether `name` can be written where an identifier is expected: a
/// valid identifier shape and not a reserved word.
pub fn is_valid_new_name(name: &str) -> bool {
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

pub fn text_document_uri(params: &Json) -> Option<String> {
  params
    .get("textDocument")?
    .get("uri")?
    .as_str()
    .map(ToOwned::to_owned)
}

pub fn position_u32(position: &Json, key: &str) -> Option<u32> {
  position
    .get(key)?
    .as_i64()
    .map(|value| u32::try_from(value.max(0)).unwrap_or(u32::MAX))
}

pub fn splice(text: &str, range: &Json, replacement: &str) -> String {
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

pub fn lsp_position((line, character): (u32, u32)) -> Json {
  object(vec![
    ("line", Json::Number(i64::from(line).into())),
    ("character", Json::Number(i64::from(character).into())),
  ])
}

pub fn lsp_range(text: &str, range: TextRange) -> Json {
  let (start, end) = range_positions(text, range);
  object(vec![
    ("start", lsp_position(start)),
    ("end", lsp_position(end)),
  ])
}

pub fn byte_range(text: &str, start: u32, end: u32) -> Json {
  lsp_range(
    text,
    TextRange::new(TextSize::from(start), TextSize::from(end)),
  )
}

pub fn byte_range_usize(text: &str, start: usize, end: usize) -> Json {
  byte_range(
    text,
    u32::try_from(start).unwrap_or(u32::MAX),
    u32::try_from(end).unwrap_or(u32::MAX),
  )
}

pub fn full_range(text: &str) -> TextRange {
  TextRange::new(
    TextSize::from(0),
    TextSize::from(u32::try_from(text.len()).unwrap_or(u32::MAX)),
  )
}

/// The on-disk directory containing a document (the extern
/// check's project root): from the URI when it is a `file://` URI,
/// else the package-relative path's parent.
pub fn uri_parent_path(uri: &str, path: &str) -> std::path::PathBuf {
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
pub fn uri_to_path(uri: &str) -> String {
  let path = uri.strip_prefix("file://").unwrap_or(uri);
  let decoded = percent_decode(path);
  let trimmed = decoded.trim_start_matches('/');
  if trimmed.is_empty() {
    uri.to_owned()
  } else {
    trimmed.to_owned()
  }
}

pub fn percent_decode(text: &str) -> String {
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

pub fn kind_for_path(path: &str) -> FileKind {
  path
    .rsplit('.')
    .next()
    .and_then(FileKind::from_extension)
    .unwrap_or(FileKind::Tg)
}
