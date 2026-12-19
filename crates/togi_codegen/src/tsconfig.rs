use std::path::{Path, PathBuf};

/// The JSX runtime import source for a source file (ADR-0018):
/// `compilerOptions.jsxImportSource` of the nearest `tsconfig.json`
/// walking up from the file's directory, defaulting to `react`.
pub fn jsx_import_source_for(from_path: &str) -> String {
  let path = PathBuf::from(from_path);
  let mut dir = path
    .parent()
    .map_or_else(|| PathBuf::from("."), Path::to_path_buf);
  loop {
    let candidate = dir.join("tsconfig.json");
    if candidate.is_file() {
      if let Ok(text) = std::fs::read_to_string(&candidate)
        && let Some(source) = extract_jsx_import_source(&text)
      {
        let source = source.trim_end_matches('/');
        if !source.is_empty() {
          return source.to_owned();
        }
      }
      break;
    }
    match dir.parent() {
      Some(parent) if parent != dir => {
        dir = parent.to_path_buf();
      },
      _ => break,
    }
    if dir.as_os_str().is_empty() {
      dir = PathBuf::from(".");
    }
    if dir == Path::new(".") {
      let candidate = dir.join("tsconfig.json");
      if candidate.is_file()
        && let Ok(text) = std::fs::read_to_string(&candidate)
        && let Some(source) = extract_jsx_import_source(&text)
        && !source.trim_end_matches('/').is_empty()
      {
        return source.trim_end_matches('/').to_owned();
      }
      break;
    }
  }
  "react".to_owned()
}

/// Extracts `compilerOptions.jsxImportSource` from `tsconfig.json`
/// text, tolerating `//` and `/* … */` comments and trailing commas
/// (JSONC). Returns `None` when the key is absent or malformed.
pub fn extract_jsx_import_source(text: &str) -> Option<String> {
  let cleaned = strip_json_comments(text);
  let key_at = cleaned.find("\"jsxImportSource\"")?;
  let rest = &cleaned[key_at + "\"jsxImportSource\"".len() ..];
  let colon = rest.find(':')?;
  let mut chars = rest[colon + 1 ..].chars();
  let mut quote = chars.next()?;
  while quote.is_whitespace() {
    quote = chars.next()?;
  }
  if quote != '"' {
    return None;
  }
  let mut value = String::new();
  while let Some(ch) = chars.next() {
    match ch {
      '"' => return Some(value),
      '\\' => match chars.next()? {
        'n' => value.push('\n'),
        't' => value.push('\t'),
        'r' => value.push('\r'),
        'u' => {
          let hex: String = chars.by_ref().take(4).collect();
          value.push(char::from_u32(u32::from_str_radix(&hex, 16).ok()?)?);
        },
        other => value.push(other),
      },
      _ => value.push(ch),
    }
  }
  None
}

/// Removes `//` and `/* … */` comments outside string literals.
pub fn strip_json_comments(text: &str) -> String {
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
