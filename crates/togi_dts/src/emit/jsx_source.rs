use std::path::{Path, PathBuf};

/// The `compilerOptions.jsxImportSource` of the nearest
/// `tsconfig.json` walking up from the file, stopping at a
/// `node_modules` boundary (ADR-0018). Unlike `togi_codegen` this
/// returns `None` when no such config exists, so declaration
/// emission can fall back to a self-contained `unknown`.
/// `togi_dts` cannot depend on `togi_codegen`, so the walk and the
/// structural JSONC extraction are mirrored here.
pub(super) fn resolve_jsx_import_source(package_root: &str, file_path: &str) -> Option<String> {
  let path = Path::new(file_path);
  // A relative file path with no package root has no anchor to
  // walk up from; resolving it against the process cwd could pick
  // up an unrelated tsconfig.
  if !path.is_absolute() && package_root.is_empty() {
    return None;
  }
  let resolved = if path.is_absolute() {
    path.to_path_buf()
  } else {
    Path::new(package_root).join(path)
  };
  let start_dir = resolved
    .parent()
    .map_or_else(|| PathBuf::from("."), Path::to_path_buf);
  for dir in start_dir.ancestors() {
    if dir.file_name().is_some_and(|name| name == "node_modules") {
      break;
    }
    let candidate = dir.join("tsconfig.json");
    if candidate.is_file() {
      let found = std::fs::read_to_string(&candidate)
        .ok()
        .and_then(|text| extract_jsx_import_source(&text))
        .map(|source| source.trim_end_matches('/').to_owned())
        .filter(|source| !source.is_empty());
      return found;
    }
  }
  None
}

/// The module specifier `JSX` should be imported from for a raw
/// `jsxImportSource` value: `solid-js` exports `JSX` from its root,
/// other runtimes from their `<source>/jsx-runtime` entry.
pub(super) fn jsx_module_specifier(source: &str) -> String {
  let source = source.trim_end_matches('/');
  if source == "solid-js" {
    source.to_owned()
  } else {
    format!("{source}/jsx-runtime")
  }
}

/// Extracts `compilerOptions.jsxImportSource` from `tsconfig.json`
/// text by parsing its structure (JSONC: comments and trailing
/// commas tolerated), so a `"jsxImportSource"` occurring inside a
/// string value elsewhere is never mistaken for the key.
fn extract_jsx_import_source(text: &str) -> Option<String> {
  let cleaned = strip_json_comments(text);
  let root = JsonParser::new(&cleaned).parse_value()?;
  let options = object_get(&root, "compilerOptions")?;
  match object_get(options, "jsxImportSource") {
    Some(JsonValue::Text(value)) => Some(value.clone()),
    _ => None,
  }
}

/// Removes `//` and `/* … */` comments outside string literals.
fn strip_json_comments(text: &str) -> String {
  let mut out = String::with_capacity(text.len());
  let mut chars = text.chars().peekable();
  let mut in_string = false;
  while let Some(ch) = chars.next() {
    if in_string {
      out.push(ch);
      if ch == '\\' {
        if let Some(escaped) = chars.next() {
          out.push(escaped);
        }
      } else if ch == '"' {
        in_string = false;
      }
      continue;
    }
    match ch {
      '"' => {
        in_string = true;
        out.push(ch);
      },
      '/' if chars.peek() == Some(&'/') => {
        for skipped in chars.by_ref().take_while(|c| *c != '\n') {
          let _ = skipped;
        }
        out.push('\n');
      },
      '/' if chars.peek() == Some(&'*') => {
        chars.next();
        let mut previous = '\0';
        for skipped in chars.by_ref() {
          if previous == '*' && skipped == '/' {
            break;
          }
          previous = skipped;
        }
        out.push(' ');
      },
      _ => out.push(ch),
    }
  }
  out
}

#[derive(Debug)]
enum JsonValue {
  Text(String),
  Object(Vec<(String, Self)>),
  Other,
}

fn object_get<'a>(value: &'a JsonValue, key: &str) -> Option<&'a JsonValue> {
  match value {
    JsonValue::Object(entries) => entries
      .iter()
      .rev()
      .find(|(name, _)| name == key)
      .map(|(_, value)| value),
    JsonValue::Text(_) | JsonValue::Other => None,
  }
}

/// A minimal structural JSONC reader: objects keep their entries,
/// strings their decoded value, everything else collapses to
/// `Other` (skipped structurally, strings inside stay strings).
struct JsonParser<'a> {
  chars: std::iter::Peekable<std::str::Chars<'a>>,
}

impl<'a> JsonParser<'a> {
  fn new(text: &'a str) -> Self {
    Self {
      chars: text.chars().peekable(),
    }
  }

  fn skip_ws(&mut self) {
    while self.chars.peek().is_some_and(|ch| ch.is_whitespace()) {
      self.chars.next();
    }
  }

  fn parse_value(&mut self) -> Option<JsonValue> {
    self.skip_ws();
    match self.chars.peek().copied()? {
      '{' => self.parse_object(),
      '[' => self.parse_array(),
      '"' => self.parse_string().map(JsonValue::Text),
      _ => {
        while let Some(&ch) = self.chars.peek() {
          if matches!(ch, ',' | '}' | ']') {
            break;
          }
          self.chars.next();
        }
        Some(JsonValue::Other)
      },
    }
  }

  fn parse_object(&mut self) -> Option<JsonValue> {
    self.chars.next();
    let mut entries = Vec::new();
    loop {
      self.skip_ws();
      match self.chars.peek().copied()? {
        '}' => {
          self.chars.next();
          return Some(JsonValue::Object(entries));
        },
        ',' => {
          self.chars.next();
        },
        '"' => {
          let key = self.parse_string()?;
          self.skip_ws();
          if self.chars.next() != Some(':') {
            return None;
          }
          let value = self.parse_value()?;
          entries.push((key, value));
        },
        _ => return None,
      }
    }
  }

  fn parse_array(&mut self) -> Option<JsonValue> {
    self.chars.next();
    loop {
      self.skip_ws();
      match self.chars.peek().copied()? {
        ']' => {
          self.chars.next();
          return Some(JsonValue::Other);
        },
        ',' => {
          self.chars.next();
        },
        _ => {
          self.parse_value()?;
        },
      }
    }
  }

  fn parse_string(&mut self) -> Option<String> {
    if self.chars.next() != Some('"') {
      return None;
    }
    let mut value = String::new();
    while let Some(ch) = self.chars.next() {
      match ch {
        '"' => return Some(value),
        '\\' => match self.chars.next()? {
          'n' => value.push('\n'),
          't' => value.push('\t'),
          'r' => value.push('\r'),
          'u' => {
            let hex: String = self.chars.by_ref().take(4).collect();
            value.push(char::from_u32(u32::from_str_radix(&hex, 16).ok()?)?);
          },
          other => value.push(other),
        },
        _ => value.push(ch),
      }
    }
    None
  }
}
