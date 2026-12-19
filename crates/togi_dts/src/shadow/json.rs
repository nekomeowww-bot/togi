/// A JSON value, just enough of JSONC for `tsconfig.json` parsing.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum JsonValue {
  Null,
  Bool,
  Number,
  String(String),
  Array(Vec<Self>),
  Object(Vec<(String, Self)>),
}

impl JsonValue {
  pub(super) fn as_object(&self) -> Option<&[(String, Self)]> {
    match self {
      Self::Object(entries) => Some(entries),
      _ => None,
    }
  }

  pub(super) fn as_str(&self) -> Option<&str> {
    match self {
      Self::String(text) => Some(text),
      _ => None,
    }
  }

  pub(super) fn as_string_array(&self) -> Option<Vec<String>> {
    match self {
      Self::Array(items) => items
        .iter()
        .map(|item| item.as_str().map(ToOwned::to_owned))
        .collect(),
      _ => None,
    }
  }
}

pub(super) fn object_get<'a>(
  object: &'a [(String, JsonValue)],
  key: &str,
) -> Option<&'a JsonValue> {
  object
    .iter()
    .rev()
    .find(|(name, _)| name == key)
    .map(|(_, value)| value)
}

/// Parses JSONC text (comments and trailing commas tolerated).
pub(super) fn parse_jsonc(text: &str) -> Option<JsonValue> {
  let cleaned = strip_trailing_commas(&strip_jsonc_comments(text));
  let chars: Vec<char> = cleaned.chars().collect();
  let mut parser = JsonParser {
    chars: &chars,
    pos: 0,
  };
  let value = parser.parse_value()?;
  parser.skip_whitespace();
  (parser.pos == chars.len()).then_some(value)
}

/// Removes `//` and `/* … */` comments outside string literals.
pub(super) fn strip_jsonc_comments(text: &str) -> String {
  let chars: Vec<char> = text.chars().collect();
  let mut out = String::with_capacity(text.len());
  let mut index = 0_usize;
  let mut in_string = false;
  while index < chars.len() {
    let ch = chars[index];
    if in_string {
      out.push(ch);
      if ch == '\\' && index + 1 < chars.len() {
        out.push(chars[index + 1]);
        index += 2;
        continue;
      }
      if ch == '"' {
        in_string = false;
      }
      index += 1;
      continue;
    }
    if ch == '"' {
      in_string = true;
      out.push(ch);
      index += 1;
    } else if ch == '/' && chars.get(index + 1) == Some(&'/') {
      while index < chars.len() && chars[index] != '\n' {
        index += 1;
      }
    } else if ch == '/' && chars.get(index + 1) == Some(&'*') {
      index += 2;
      while index + 1 < chars.len() && !(chars[index] == '*' && chars[index + 1] == '/') {
        index += 1;
      }
      index = (index + 2).min(chars.len());
    } else {
      out.push(ch);
      index += 1;
    }
  }
  out
}

/// Removes commas that precede a closing `]` or `}` outside string
/// literals.
pub(super) fn strip_trailing_commas(text: &str) -> String {
  let chars: Vec<char> = text.chars().collect();
  let mut out = String::with_capacity(text.len());
  let mut in_string = false;
  let mut escaped = false;
  for index in 0 .. chars.len() {
    let ch = chars[index];
    if in_string {
      out.push(ch);
      if escaped {
        escaped = false;
      } else if ch == '\\' {
        escaped = true;
      } else if ch == '"' {
        in_string = false;
      }
      continue;
    }
    if ch == '"' {
      in_string = true;
      out.push(ch);
    } else if ch == ',' {
      let next = chars[index + 1 ..]
        .iter()
        .find(|next| !next.is_whitespace())
        .copied();
      if !matches!(next, Some(']' | '}')) {
        out.push(ch);
      }
    } else {
      out.push(ch);
    }
  }
  out
}

/// A tiny recursive-descent JSON parser over pre-cleaned text.
pub(super) struct JsonParser<'a> {
  chars: &'a [char],
  pos: usize,
}

impl JsonParser<'_> {
  pub(super) fn skip_whitespace(&mut self) {
    while self
      .chars
      .get(self.pos)
      .is_some_and(|ch| ch.is_whitespace())
    {
      self.pos += 1;
    }
  }

  pub(super) fn peek(&mut self) -> Option<char> {
    self.skip_whitespace();
    self.chars.get(self.pos).copied()
  }

  pub(super) fn expect(&mut self, ch: char) -> Option<()> {
    (self.peek()? == ch).then(|| self.pos += 1)
  }

  pub(super) fn parse_value(&mut self) -> Option<JsonValue> {
    match self.peek()? {
      '{' => self.parse_object(),
      '[' => self.parse_array(),
      '"' => self.parse_string().map(JsonValue::String),
      't' => self.parse_literal("true").map(|()| JsonValue::Bool),
      'f' => self.parse_literal("false").map(|()| JsonValue::Bool),
      'n' => self.parse_literal("null").map(|()| JsonValue::Null),
      _ => self.parse_number(),
    }
  }

  pub(super) fn parse_literal(&mut self, literal: &str) -> Option<()> {
    let width = literal.chars().count();
    let matched = self.chars[self.pos ..]
      .iter()
      .take(width)
      .copied()
      .collect::<String>()
      == literal;
    matched.then(|| self.pos += width)
  }

  pub(super) fn parse_number(&mut self) -> Option<JsonValue> {
    let start = self.pos;
    while self
      .chars
      .get(self.pos)
      .is_some_and(|ch| ch.is_ascii_digit() || matches!(ch, '-' | '+' | '.' | 'e' | 'E'))
    {
      self.pos += 1;
    }
    (self.pos > start).then_some(JsonValue::Number)
  }

  pub(super) fn parse_string(&mut self) -> Option<String> {
    self.expect('"')?;
    let mut out = String::new();
    loop {
      let ch = *self.chars.get(self.pos)?;
      self.pos += 1;
      match ch {
        '"' => return Some(out),
        '\\' => {
          let escaped = *self.chars.get(self.pos)?;
          self.pos += 1;
          match escaped {
            '"' => out.push('"'),
            '\\' => out.push('\\'),
            '/' => out.push('/'),
            'b' => out.push('\u{0008}'),
            'f' => out.push('\u{000C}'),
            'n' => out.push('\n'),
            'r' => out.push('\r'),
            't' => out.push('\t'),
            'u' => {
              let hex: String = self.chars.get(self.pos .. self.pos + 4)?.iter().collect();
              self.pos += 4;
              let mut code = u32::from_str_radix(&hex, 16).ok()?;
              // Combine a surrogate pair when one follows.
              if (0xD800 .. 0xDC00).contains(&code)
                && self.chars.get(self.pos) == Some(&'\\')
                && self.chars.get(self.pos + 1) == Some(&'u')
              {
                let low_hex: String = self
                  .chars
                  .get(self.pos + 2 .. self.pos + 6)?
                  .iter()
                  .collect();
                if let Ok(low) = u32::from_str_radix(&low_hex, 16)
                  && (0xDC00 .. 0xE000).contains(&low)
                {
                  code = 0x1_0000 + ((code - 0xD800) << 10) + (low - 0xDC00);
                  self.pos += 6;
                }
              }
              out.push(char::from_u32(code)?);
            },
            _ => return None,
          }
        },
        _ => out.push(ch),
      }
    }
  }

  pub(super) fn parse_array(&mut self) -> Option<JsonValue> {
    self.expect('[')?;
    let mut items = Vec::new();
    if self.expect(']').is_some() {
      return Some(JsonValue::Array(items));
    }
    loop {
      items.push(self.parse_value()?);
      if self.expect(']').is_some() {
        return Some(JsonValue::Array(items));
      }
      self.expect(',')?;
    }
  }

  pub(super) fn parse_object(&mut self) -> Option<JsonValue> {
    self.expect('{')?;
    let mut entries = Vec::new();
    if self.expect('}').is_some() {
      return Some(JsonValue::Object(entries));
    }
    loop {
      let key = self.parse_string()?;
      self.expect(':')?;
      let value = self.parse_value()?;
      entries.push((key, value));
      if self.expect('}').is_some() {
        return Some(JsonValue::Object(entries));
      }
      self.expect(',')?;
    }
  }
}
