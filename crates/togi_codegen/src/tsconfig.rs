use std::path::{Path, PathBuf};

/// JSX configuration from the nearest `tsconfig.json` (ADR-0018):
/// the runtime import source, and whether `"jsx": "preserve"` asks
/// for native JSX in the output (SolidJS-style downstream compile).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct JsxConfig {
  /// `compilerOptions.jsxImportSource`, defaulting to `react`.
  pub import_source: String,
  /// Whether `compilerOptions.jsx` is `"preserve"`.
  pub preserve: bool,
}

impl Default for JsxConfig {
  fn default() -> Self {
    Self {
      import_source: "react".to_owned(),
      preserve: false,
    }
  }
}

/// The JSX configuration for a source file: the nearest
/// `tsconfig.json` walking up from the file's directory, stopping at
/// a `node_modules` boundary.
pub fn jsx_config_for(from_path: &str) -> JsxConfig {
  jsx_config_for_path(Path::new(from_path))
}

/// Like [`jsx_config_for`], but `file_path` may be package-relative
/// (ADR-0033): see [`jsx_import_source_for_file`].
pub fn jsx_config_for_file(package_root: &str, file_path: &str) -> JsxConfig {
  let path = Path::new(file_path);
  if path.is_absolute() || package_root.is_empty() {
    return jsx_config_for(file_path);
  }
  jsx_config_for_path(&Path::new(package_root).join(path))
}

fn jsx_config_for_path(path: &Path) -> JsxConfig {
  let start_dir = path
    .parent()
    .map_or_else(|| PathBuf::from("."), Path::to_path_buf);
  for dir in start_dir.ancestors() {
    if dir.file_name().is_some_and(|name| name == "node_modules") {
      break;
    }
    let candidate = dir.join("tsconfig.json");
    if candidate.is_file() {
      let mut visited = std::collections::BTreeSet::new();
      let mut config = resolve_jsx_config_chain(&candidate, &mut visited, 0);
      let source = config.import_source.trim_end_matches('/').to_owned();
      if source.is_empty() {
        "react".clone_into(&mut config.import_source);
      } else {
        config.import_source = source;
      }
      return config;
    }
  }
  JsxConfig::default()
}

struct PartialJsxConfig {
  import_source: Option<String>,
  preserve: Option<bool>,
  extends: Option<String>,
}

fn parse_partial_jsx_config(text: &str) -> PartialJsxConfig {
  let mut out = PartialJsxConfig {
    import_source: None,
    preserve: None,
    extends: None,
  };
  let cleaned = strip_json_comments(text);
  let Some(root) = JsonParser::new(&cleaned).parse_value() else {
    return out;
  };
  if let Some(JsonValue::Text(extends)) = object_get(&root, "extends")
    && !extends.trim().is_empty()
  {
    out.extends = Some(extends.clone());
  }
  if let Some(options) = object_get(&root, "compilerOptions") {
    if let Some(JsonValue::Text(value)) = object_get(options, "jsxImportSource")
      && !value.trim().is_empty()
    {
      out.import_source = Some(value.clone());
    }
    if let Some(JsonValue::Text(value)) = object_get(options, "jsx") {
      out.preserve = Some(value == "preserve");
    }
  }
  out
}

fn resolve_extends_path(from_config: &Path, extends: &str) -> Option<PathBuf> {
  if !extends.starts_with('.') && !Path::new(extends).is_absolute() {
    return None;
  }
  let base_dir = from_config.parent()?;
  let raw = base_dir.join(extends);
  if raw.is_file() {
    return Some(raw);
  }
  let with_json = base_dir.join(format!("{extends}.json"));
  if with_json.is_file() {
    return Some(with_json);
  }
  let dir_tsconfig = raw.join("tsconfig.json");
  if dir_tsconfig.is_file() {
    return Some(dir_tsconfig);
  }
  None
}

fn resolve_jsx_config_chain(
  config_path: &Path,
  visited: &mut std::collections::BTreeSet<PathBuf>,
  depth: usize,
) -> JsxConfig {
  if depth >= 16 {
    return JsxConfig::default();
  }
  let key = std::fs::canonicalize(config_path).unwrap_or_else(|_| config_path.to_path_buf());
  if !visited.insert(key) {
    return JsxConfig::default();
  }
  let Ok(text) = std::fs::read_to_string(config_path) else {
    return JsxConfig::default();
  };
  let partial = parse_partial_jsx_config(&text);
  let mut config = partial
    .extends
    .as_deref()
    .and_then(|ext| resolve_extends_path(config_path, ext))
    .map_or_else(JsxConfig::default, |parent| {
      resolve_jsx_config_chain(&parent, visited, depth + 1)
    });
  if let Some(source) = partial.import_source {
    config.import_source = source;
  }
  if let Some(preserve) = partial.preserve {
    config.preserve = preserve;
  }
  config
}

/// Extracts `compilerOptions.jsxImportSource` and `"jsx": "preserve"`
/// from `tsconfig.json` text (JSONC tolerated). Defaults apply when
/// the keys are absent or malformed.
#[allow(dead_code)]
pub fn extract_jsx_config(text: &str) -> JsxConfig {
  let partial = parse_partial_jsx_config(text);
  let mut config = JsxConfig::default();
  if let Some(source) = partial.import_source {
    config.import_source = source;
  }
  if let Some(preserve) = partial.preserve {
    config.preserve = preserve;
  }
  config
}

/// The JSX runtime import source for a source file (ADR-0018):
/// `compilerOptions.jsxImportSource` of the nearest `tsconfig.json`
/// walking up from the file's directory, stopping at a
/// `node_modules` boundary, defaulting to `react`.
#[allow(dead_code)]
pub fn jsx_import_source_for(from_path: &str) -> String {
  jsx_config_for_path(Path::new(from_path)).import_source
}

/// Like [`jsx_import_source_for`], but `file_path` may be
/// package-relative (ADR-0033): when it is relative and
/// `package_root` is non-empty, it is resolved under `package_root`
/// before walking up. Absolute file paths and an empty root keep
/// the plain behavior.
#[allow(dead_code)]
pub fn jsx_import_source_for_file(package_root: &str, file_path: &str) -> String {
  let path = Path::new(file_path);
  if path.is_absolute() || package_root.is_empty() {
    return jsx_import_source_for(file_path);
  }
  jsx_config_for_path(&Path::new(package_root).join(path)).import_source
}

/// Extracts `compilerOptions.jsxImportSource` from `tsconfig.json`
/// text by parsing its structure (JSONC: comments and trailing
/// commas tolerated), so a `"jsxImportSource"` occurring inside a
/// string value elsewhere is never mistaken for the key. Returns
/// `None` when the key is absent or malformed.
#[allow(dead_code)]
pub fn extract_jsx_import_source(text: &str) -> Option<String> {
  let cleaned = strip_json_comments(text);
  let root = JsonParser::new(&cleaned).parse_value()?;
  let options = object_get(&root, "compilerOptions")?;
  match object_get(options, "jsxImportSource") {
    Some(JsonValue::Text(value)) => Some(value.clone()),
    _ => None,
  }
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

#[cfg(test)]
mod tests {
  use super::{extract_jsx_import_source, jsx_import_source_for_file};

  #[test]
  fn jsx_import_source_is_structural() {
    // A `"jsxImportSource"` inside an unrelated string value must
    // not be mistaken for the compiler option.
    let text = r#"{
      "description": "set \"jsxImportSource\": \"bogus\" here",
      "compilerOptions": { "jsx": "react-jsx", "jsxImportSource": "preact" }
    }"#;
    assert_eq!(extract_jsx_import_source(text).as_deref(), Some("preact"));
    // Nested elsewhere, it is not the compiler option at all.
    let text = r#"{ "other": { "jsxImportSource": "bogus" } }"#;
    assert_eq!(extract_jsx_import_source(text), None);
    // JSONC comments and trailing commas still parse.
    let text = "{\n // c\n \"compilerOptions\": { \"jsxImportSource\": \"solid-js\", }\n}";
    assert_eq!(extract_jsx_import_source(text).as_deref(), Some("solid-js"));
  }

  #[test]
  fn jsx_import_source_for_file_resolves_package_relative_paths() {
    let dir = std::env::temp_dir().join(format!("togi-tsconfig-file-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::write(
      dir.join("tsconfig.json"),
      "{ \"compilerOptions\": { \"jsxImportSource\": \"hono/jsx\" } }\n",
    )
    .unwrap();
    let root = dir.to_string_lossy().into_owned();
    // Package-relative file paths resolve under the package root, so
    // the project tsconfig above `src/` is found.
    assert_eq!(jsx_import_source_for_file(&root, "main.tgx"), "hono/jsx");
    assert_eq!(
      jsx_import_source_for_file(&root, "src/view.tgx"),
      "hono/jsx"
    );
    // An already-absolute file path keeps the plain behavior.
    let abs = dir.join("src/view.tgx");
    assert_eq!(
      jsx_import_source_for_file(&root, &abs.to_string_lossy()),
      "hono/jsx"
    );
    // An empty root keeps the plain (relative) behavior: no tsconfig
    // is found walking up from a bare relative path.
    assert_eq!(jsx_import_source_for_file("", "nope/view.tgx"), "react");
    let _ = std::fs::remove_dir_all(&dir);
  }

  #[test]
  fn jsx_config_follows_tsconfig_extends_and_child_overrides() {
    let dir = std::env::temp_dir().join(format!("togi-tsconfig-extends-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("app/src")).unwrap();
    std::fs::write(
      dir.join("tsconfig.base.json"),
      "{ \"compilerOptions\": { \"jsx\": \"preserve\", \"jsxImportSource\": \"hono/jsx\" } }\n",
    )
    .unwrap();
    std::fs::write(
      dir.join("app/tsconfig.json"),
      "{ \"extends\": \"../tsconfig.base\" }\n",
    )
    .unwrap();
    let app_root = dir.join("app").to_string_lossy().into_owned();
    let inherited = super::jsx_config_for_file(&app_root, "src/view.tgx");
    assert_eq!(inherited.import_source, "hono/jsx");
    assert!(inherited.preserve);

    // Child overrides base while inheriting untouched fields.
    std::fs::write(
      dir.join("app/tsconfig.json"),
      "{ \"extends\": \"../tsconfig.base.json\", \"compilerOptions\": { \"jsx\": \"react-jsx\" } }\n",
    )
    .unwrap();
    let overridden = super::jsx_config_for_file(&app_root, "src/view.tgx");
    assert_eq!(overridden.import_source, "hono/jsx");
    assert!(!overridden.preserve);
    let _ = std::fs::remove_dir_all(&dir);
  }
}
