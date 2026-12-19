use std::path::{Path, PathBuf};

use super::json::{JsonValue, object_get, parse_jsonc};

/// The subset of a project's `tsconfig.json` `compilerOptions` the
/// shadow checker honors. Paths are resolved against the config
/// file's directory (forward slashes); `paths` substitutions stay
/// as written, resolved by tsrs against `paths_base_path`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct TsconfigOptions {
  pub(super) lib: Option<Vec<String>>,
  pub(super) types: Option<Vec<String>>,
  pub(super) type_roots: Option<Vec<String>>,
  pub(super) base_url: Option<String>,
  pub(super) paths: Option<Vec<(String, Vec<String>)>>,
  pub(super) paths_base_path: String,
  pub(super) jsx: Option<String>,
  pub(super) jsx_import_source: Option<String>,
}

/// Finds the nearest `tsconfig.json` at or above `start` (a
/// directory, or a file whose parent directory), stopping at the
/// filesystem root or a `node_modules` boundary.
pub(super) fn find_tsconfig(start: &Path) -> Option<PathBuf> {
  let start_dir: &Path = if start.is_file() {
    start.parent()?
  } else {
    start
  };
  for dir in start_dir.ancestors() {
    if dir.file_name().is_some_and(|name| name == "node_modules") {
      break;
    }
    let candidate = dir.join("tsconfig.json");
    if candidate.is_file() {
      return Some(candidate);
    }
  }
  None
}

/// Loads the nearest `tsconfig.json` at or above `start`, if any
/// parses. An unreadable or malformed config is ignored (the
/// hardcoded defaults then apply, as before tsconfig support).
pub(super) fn load_tsconfig(start: &Path) -> Option<TsconfigOptions> {
  let config_path = find_tsconfig(start)?;
  let text = std::fs::read_to_string(&config_path).ok()?;
  let config_dir = config_path.parent()?;
  parse_tsconfig_text(&text, config_dir)
}

/// Parses the honoured `compilerOptions` fields out of `text`
/// (JSONC: comments and trailing commas tolerated), resolving
/// `typeRoots`/`baseUrl` against `config_dir`.
pub(super) fn parse_tsconfig_text(text: &str, config_dir: &Path) -> Option<TsconfigOptions> {
  let value = parse_jsonc(text)?;
  let root = value.as_object()?;
  let options = object_get(root, "compilerOptions")?.as_object()?;
  let resolve = |candidate: &str| resolve_config_path(config_dir, candidate);
  let type_roots = object_get(options, "typeRoots")
    .and_then(JsonValue::as_string_array)
    .map(|roots| roots.iter().map(|root| resolve(root)).collect::<Vec<_>>());
  let base_url = object_get(options, "baseUrl")
    .and_then(JsonValue::as_str)
    .map(resolve);
  let paths = object_get(options, "paths")
    .and_then(JsonValue::as_object)
    .map(|entries| {
      entries
        .iter()
        .filter_map(|(pattern, substitutions)| {
          substitutions
            .as_string_array()
            .map(|subs| (pattern.clone(), subs))
        })
        .collect()
    });
  // `paths` substitutions are relative to `baseUrl` when set, and
  // to the config file's directory otherwise (TypeScript semantics,
  // which tsrs applies via `paths_base_path`).
  let paths_base_path = base_url
    .clone()
    .unwrap_or_else(|| forward_slashes(config_dir));
  Some(TsconfigOptions {
    lib: object_get(options, "lib").and_then(JsonValue::as_string_array),
    types: object_get(options, "types").and_then(JsonValue::as_string_array),
    type_roots,
    base_url,
    paths,
    paths_base_path,
    jsx: object_get(options, "jsx")
      .and_then(JsonValue::as_str)
      .map(ToOwned::to_owned),
    jsx_import_source: object_get(options, "jsxImportSource")
      .and_then(JsonValue::as_str)
      .map(ToOwned::to_owned),
  })
}

/// `value` resolved against `dir` when relative, as a forward-slash
/// path string.
pub(super) fn resolve_config_path(dir: &Path, value: &str) -> String {
  let value = value.replace('\\', "/");
  if value.starts_with('/')
    || value
      .get(1 .. 3)
      .is_some_and(|drive| drive == ":/" || drive == ":\\")
  {
    return value;
  }
  let mut relative = value.as_str();
  while let Some(rest) = relative.strip_prefix("./") {
    relative = rest;
  }
  if relative.is_empty() || relative == "." {
    return forward_slashes(dir);
  }
  forward_slashes(&dir.join(relative))
}

pub(super) fn forward_slashes(path: &Path) -> String {
  path.to_string_lossy().replace('\\', "/")
}
