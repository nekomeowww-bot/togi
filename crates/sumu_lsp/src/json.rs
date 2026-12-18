//! A minimal JSON value, parser and serializer.
//!
//! The LSP server speaks JSON-RPC over stdio with no new external crate
//! (the same approach `sumu_lint` uses for `package.json`): numbers are
//! kept as integers when written without a fraction/exponent so request
//! ids round-trip exactly.

/// One JSON value.
#[derive(Debug, Clone, PartialEq)]
pub enum Json {
  /// `null`.
  Null,
  /// `true` / `false`.
  Bool(bool),
  /// An integer number.
  Int(i64),
  /// A fractional/exponential number.
  Float(f64),
  /// A string.
  Str(String),
  /// An array.
  Array(Vec<Self>),
  /// An object, in insertion order.
  Object(Vec<(String, Self)>),
}

impl Json {
  /// The field `key` of an object value, if present.
  #[must_use]
  pub fn get(&self, key: &str) -> Option<&Self> {
    match self {
      Self::Object(fields) => fields
        .iter()
        .find(|(name, _)| name == key)
        .map(|(_, value)| value),
      _ => None,
    }
  }

  /// This value as a string, if it is one.
  #[must_use]
  pub fn as_str(&self) -> Option<&str> {
    match self {
      Self::Str(text) => Some(text),
      _ => None,
    }
  }

  /// This value as an integer, if it is a number without a fraction.
  #[must_use]
  pub const fn as_i64(&self) -> Option<i64> {
    match self {
      Self::Int(value) => Some(*value),
      _ => None,
    }
  }

  /// Parses one complete JSON text.
  pub fn parse(text: &str) -> Option<Self> {
    let mut parser = Parser {
      bytes: text.as_bytes(),
      pos: 0,
    };
    parser.skip_ws();
    let value = parser.value()?;
    parser.skip_ws();
    (parser.pos == parser.bytes.len()).then_some(value)
  }

  /// Serializes this value as compact JSON.
  #[must_use]
  pub fn stringify(&self) -> String {
    let mut out = String::new();
    self.write(&mut out);
    out
  }

  fn write(&self, out: &mut String) {
    use std::fmt::Write as _;
    match self {
      Self::Null => out.push_str("null"),
      Self::Bool(value) => out.push_str(if *value { "true" } else { "false" }),
      Self::Int(value) => {
        let _ = write!(out, "{value}");
      },
      Self::Float(value) => {
        let _ = write!(out, "{value}");
      },
      Self::Str(text) => escape_into(text, out),
      Self::Array(items) => {
        out.push('[');
        for (index, item) in items.iter().enumerate() {
          if index > 0 {
            out.push(',');
          }
          item.write(out);
        }
        out.push(']');
      },
      Self::Object(fields) => {
        out.push('{');
        for (index, (key, value)) in fields.iter().enumerate() {
          if index > 0 {
            out.push(',');
          }
          escape_into(key, out);
          out.push(':');
          value.write(out);
        }
        out.push('}');
      },
    }
  }
}

/// Builds an object value from `key`/`value` pairs.
pub fn object(fields: Vec<(&str, Json)>) -> Json {
  Json::Object(
    fields
      .into_iter()
      .map(|(key, value)| (key.to_owned(), value))
      .collect(),
  )
}

/// Escapes `text` as a JSON string (including the quotes) into `out`.
fn escape_into(text: &str, out: &mut String) {
  use std::fmt::Write as _;
  out.push('"');
  for ch in text.chars() {
    match ch {
      '"' => out.push_str("\\\""),
      '\\' => out.push_str("\\\\"),
      '\n' => out.push_str("\\n"),
      '\r' => out.push_str("\\r"),
      '\t' => out.push_str("\\t"),
      '\u{0008}' => out.push_str("\\b"),
      '\u{000c}' => out.push_str("\\f"),
      ch if (ch as u32) < 0x20 => {
        let _ = write!(out, "\\u{:04x}", ch as u32);
      },
      ch => out.push(ch),
    }
  }
  out.push('"');
}

struct Parser<'a> {
  bytes: &'a [u8],
  pos: usize,
}

impl Parser<'_> {
  fn skip_ws(&mut self) {
    while self
      .bytes
      .get(self.pos)
      .is_some_and(u8::is_ascii_whitespace)
    {
      self.pos += 1;
    }
  }

  fn peek(&self) -> Option<u8> {
    self.bytes.get(self.pos).copied()
  }

  fn value(&mut self) -> Option<Json> {
    self.skip_ws();
    match self.peek()? {
      b'n' => self.literal("null", Json::Null),
      b't' => self.literal("true", Json::Bool(true)),
      b'f' => self.literal("false", Json::Bool(false)),
      b'"' => self.string().map(Json::Str),
      b'[' => self.array(),
      b'{' => self.object(),
      b'-' | b'0' ..= b'9' => self.number(),
      _ => None,
    }
  }

  fn literal(&mut self, word: &str, value: Json) -> Option<Json> {
    if self.bytes[self.pos ..].starts_with(word.as_bytes()) {
      self.pos += word.len();
      Some(value)
    } else {
      None
    }
  }

  fn number(&mut self) -> Option<Json> {
    let start = self.pos;
    if self.peek() == Some(b'-') {
      self.pos += 1;
    }
    while self.peek().is_some_and(|b| b.is_ascii_digit()) {
      self.pos += 1;
    }
    let mut is_float = false;
    if self.peek() == Some(b'.') {
      is_float = true;
      self.pos += 1;
      while self.peek().is_some_and(|b| b.is_ascii_digit()) {
        self.pos += 1;
      }
    }
    if matches!(self.peek(), Some(b'e' | b'E')) {
      is_float = true;
      self.pos += 1;
      if matches!(self.peek(), Some(b'-' | b'+')) {
        self.pos += 1;
      }
      while self.peek().is_some_and(|b| b.is_ascii_digit()) {
        self.pos += 1;
      }
    }
    let text = std::str::from_utf8(self.bytes.get(start .. self.pos)?).ok()?;
    if is_float {
      text.parse::<f64>().ok().map(Json::Float)
    } else if let Ok(value) = text.parse::<i64>() {
      Some(Json::Int(value))
    } else {
      text.parse::<f64>().ok().map(Json::Float)
    }
  }

  fn hex4(&mut self) -> Option<u32> {
    let hex = self.bytes.get(self.pos .. self.pos + 4)?;
    let value = u32::from_str_radix(std::str::from_utf8(hex).ok()?, 16).ok()?;
    self.pos += 4;
    Some(value)
  }

  fn string(&mut self) -> Option<String> {
    if self.peek()? != b'"' {
      return None;
    }
    self.pos += 1;
    let mut out = String::new();
    loop {
      let byte = self.peek()?;
      self.pos += 1;
      match byte {
        b'"' => return Some(out),
        b'\\' => {
          let escaped = self.peek()?;
          self.pos += 1;
          match escaped {
            b'n' => out.push('\n'),
            b't' => out.push('\t'),
            b'r' => out.push('\r'),
            b'b' => out.push('\u{0008}'),
            b'f' => out.push('\u{000c}'),
            b'u' => {
              let first = self.hex4()?;
              if (0xd800 .. 0xdc00).contains(&first) {
                // High surrogate: a `\uXXXX` low surrogate must follow.
                if self.bytes.get(self.pos) == Some(&b'\\')
                  && self.bytes.get(self.pos + 1) == Some(&b'u')
                {
                  self.pos += 2;
                  let second = self.hex4()?;
                  let combined = 0x1_0000 + ((first - 0xd800) << 10) + second.wrapping_sub(0xdc00);
                  out.push(char::from_u32(combined)?);
                } else {
                  return None;
                }
              } else if (0xdc00 .. 0xe000).contains(&first) {
                return None;
              } else {
                out.push(char::from_u32(first)?);
              }
            },
            other => out.push(char::from(other)),
          }
        },
        _ => {
          let start = self.pos - 1;
          let width = utf8_width(byte);
          let chunk = self.bytes.get(start .. start + width)?;
          out.push_str(std::str::from_utf8(chunk).ok()?);
          self.pos = start + width;
        },
      }
    }
  }

  fn array(&mut self) -> Option<Json> {
    self.pos += 1; // '['
    let mut items = Vec::new();
    self.skip_ws();
    if self.peek() == Some(b']') {
      self.pos += 1;
      return Some(Json::Array(items));
    }
    loop {
      items.push(self.value()?);
      self.skip_ws();
      match self.peek()? {
        b',' => self.pos += 1,
        b']' => {
          self.pos += 1;
          return Some(Json::Array(items));
        },
        _ => return None,
      }
    }
  }

  fn object(&mut self) -> Option<Json> {
    self.pos += 1; // '{'
    let mut fields = Vec::new();
    self.skip_ws();
    if self.peek() == Some(b'}') {
      self.pos += 1;
      return Some(Json::Object(fields));
    }
    loop {
      self.skip_ws();
      let key = self.string()?;
      self.skip_ws();
      if self.peek()? != b':' {
        return None;
      }
      self.pos += 1;
      fields.push((key, self.value()?));
      self.skip_ws();
      match self.peek()? {
        b',' => self.pos += 1,
        b'}' => {
          self.pos += 1;
          return Some(Json::Object(fields));
        },
        _ => return None,
      }
    }
  }
}

const fn utf8_width(first: u8) -> usize {
  if first < 0x80 {
    1
  } else if first >= 0xf0 {
    4
  } else if first >= 0xe0 {
    3
  } else {
    2
  }
}

#[cfg(test)]
mod tests {
  use super::Json;

  #[test]
  fn round_trips_nested_values_and_escapes() {
    let text =
      r#"{"id":1,"method":"initialize","params":{"s":"a\nbé\"x","n":-2.5,"a":[true,null]}}"#;
    let value = Json::parse(text).expect("parse");
    assert_eq!(value.get("id").and_then(Json::as_i64), Some(1));
    assert_eq!(
      value.stringify(),
      r#"{"id":1,"method":"initialize","params":{"s":"a\nbé\"x","n":-2.5,"a":[true,null]}}"#
    );
  }

  #[test]
  fn parses_surrogate_pairs() {
    let value = Json::parse(r#""\ud83d\ude00""#).expect("parse");
    assert_eq!(value.as_str(), Some("\u{1f600}"));
  }

  #[test]
  fn rejects_trailing_garbage() {
    assert_eq!(Json::parse("{} x"), None);
    assert_eq!(Json::parse("{"), None);
  }
}
