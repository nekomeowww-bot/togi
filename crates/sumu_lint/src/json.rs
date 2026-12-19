//! Minimal JSON reader for `package.json` architecture rules.

#[derive(Debug, Clone, PartialEq)]
pub enum Json {
  Null,
  Str(String),
  Array(Vec<Self>),
  Object(Vec<(String, Self)>),
  Other,
}

pub fn parse_json(text: &str) -> Option<Json> {
  let mut parser = JsonParser {
    bytes: text.as_bytes(),
    pos: 0,
  };
  parser.skip_ws();
  let value = parser.value()?;
  parser.skip_ws();
  (parser.pos == parser.bytes.len()).then_some(value)
}

struct JsonParser<'a> {
  bytes: &'a [u8],
  pos: usize,
}

impl JsonParser<'_> {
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
    match self.peek()? {
      b'"' => self.string().map(Json::Str),
      b'{' => self.object(),
      b'[' => self.array(),
      b't' | b'f' | b'n' => self.literal(),
      _ => self.other_scalar(),
    }
  }

  fn literal(&mut self) -> Option<Json> {
    for word in ["true", "false", "null"] {
      if self.bytes[self.pos ..].starts_with(word.as_bytes()) {
        self.pos += word.len();
        return Some(if word == "null" {
          Json::Null
        } else {
          Json::Other
        });
      }
    }
    None
  }

  fn other_scalar(&mut self) -> Option<Json> {
    let start = self.pos;
    while self
      .peek()
      .is_some_and(|b| b.is_ascii_alphanumeric() || b"-+.eE".contains(&b))
    {
      self.pos += 1;
    }
    (self.pos > start).then_some(Json::Other)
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
            b'u' => {
              let hex = self.bytes.get(self.pos .. self.pos + 4)?;
              let code = u32::from_str_radix(std::str::from_utf8(hex).ok()?, 16).ok()?;
              self.pos += 4;
              out.push(char::from_u32(code)?);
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
      self.skip_ws();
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

  fn array(&mut self) -> Option<Json> {
    self.pos += 1; // '['
    let mut items = Vec::new();
    self.skip_ws();
    if self.peek() == Some(b']') {
      self.pos += 1;
      return Some(Json::Array(items));
    }
    loop {
      self.skip_ws();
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
}

const fn utf8_width(first: u8) -> usize {
  if first < 0x80 {
    1
  } else if first >= 0xF0 {
    4
  } else if first >= 0xE0 {
    3
  } else {
    2
  }
}
