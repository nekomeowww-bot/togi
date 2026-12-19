use std::{
  collections::BTreeSet,
  path::{Path, PathBuf},
};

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
/// Relative `extends` chains are followed (up to 16 hops, with a
/// visited-path cycle guard) and merged with the child winning;
/// `baseUrl`/`paths` stay resolved against the file defining them.
pub(super) fn load_tsconfig(start: &Path) -> Option<TsconfigOptions> {
  let config_path = find_tsconfig(start)?;
  let mut visited = BTreeSet::new();
  let merged = load_tsconfig_chain(&config_path, &mut visited, 16)?;
  let config_dir = config_path.parent()?;
  merged.has_options.then(|| merged.into_options(config_dir))
}

/// One config file's honoured options, before `extends` merging.
/// `paths_base_path` is this file's origin for `paths` (its resolved
/// `baseUrl`, else its directory); absent when the file sets no
/// `compilerOptions`.
#[derive(Clone, Default)]
struct PartialOptions {
  lib: Option<Vec<String>>,
  types: Option<Vec<String>>,
  type_roots: Option<Vec<String>>,
  base_url: Option<String>,
  paths: Option<Vec<(String, Vec<String>)>>,
  paths_base_path: Option<String>,
  jsx: Option<String>,
  jsx_import_source: Option<String>,
  has_options: bool,
}

impl PartialOptions {
  fn into_options(self, config_dir: &Path) -> TsconfigOptions {
    TsconfigOptions {
      lib: self.lib,
      types: self.types,
      type_roots: self.type_roots,
      base_url: self.base_url.clone(),
      paths: self.paths,
      paths_base_path: self
        .paths_base_path
        .unwrap_or_else(|| self.base_url.unwrap_or_else(|| forward_slashes(config_dir))),
      jsx: self.jsx,
      jsx_import_source: self.jsx_import_source,
    }
  }
}

/// Child-over-parent merge of two partials.
fn merge_partial(child: PartialOptions, parent: PartialOptions) -> PartialOptions {
  let paths_base_path = if child.paths.is_some() {
    // Child's substitutions: its own `baseUrl` wins, then the
    // inherited `baseUrl`, then the child's directory.
    child
      .base_url
      .clone()
      .or_else(|| parent.base_url.clone())
      .or_else(|| child.paths_base_path.clone())
  } else if parent.paths.is_some() {
    // Inherited substitutions keep the parent file's origin.
    parent.paths_base_path.clone()
  } else {
    child
      .paths_base_path
      .clone()
      .or_else(|| parent.paths_base_path.clone())
  };
  PartialOptions {
    lib: child.lib.or(parent.lib),
    types: child.types.or(parent.types),
    type_roots: child.type_roots.or(parent.type_roots),
    base_url: child.base_url.or(parent.base_url),
    paths: child.paths.or(parent.paths),
    paths_base_path,
    jsx: child.jsx.or(parent.jsx),
    jsx_import_source: child.jsx_import_source.or(parent.jsx_import_source),
    has_options: child.has_options || parent.has_options,
  }
}

fn load_tsconfig_chain(
  config_path: &Path,
  visited: &mut BTreeSet<PathBuf>,
  hops_left: u32,
) -> Option<PartialOptions> {
  let key = std::fs::canonicalize(config_path).unwrap_or_else(|_| config_path.to_path_buf());
  if !visited.insert(key) {
    // Cycle: stop the chain here, keeping what was already merged.
    return Some(PartialOptions::default());
  }
  let text = std::fs::read_to_string(config_path).ok()?;
  let config_dir = config_path.parent()?;
  let value = parse_jsonc(&text)?;
  let root = value.as_object()?;
  let own = parse_partial(root, config_dir);
  if hops_left == 0 {
    return Some(own);
  }
  let mut merged_parent = PartialOptions::default();
  for parent_ref in extends_refs(root) {
    let Some(parent_path) = resolve_extends(config_dir, &parent_ref) else {
      continue;
    };
    let Some(parent) = load_tsconfig_chain(&parent_path, visited, hops_left - 1) else {
      continue;
    };
    // Later `extends` entries override earlier ones.
    merged_parent = merge_partial(parent, merged_parent);
  }
  Some(merge_partial(own, merged_parent))
}

/// The `extends` references of a config root (string or array form).
fn extends_refs(root: &[(String, JsonValue)]) -> Vec<String> {
  match object_get(root, "extends") {
    Some(JsonValue::String(text)) => vec![text.clone()],
    Some(value) => value.as_string_array().unwrap_or_default(),
    None => Vec::new(),
  }
}

/// Resolves a relative `extends` reference against `config_dir`:
/// the exact file, else with `.json` appended when missing, else
/// `<dir>/tsconfig.json`. Non-relative (package) references are
/// not followed.
fn resolve_extends(config_dir: &Path, reference: &str) -> Option<PathBuf> {
  let reference = reference.replace('\\', "/");
  let is_relative = reference.starts_with("./")
    || reference.starts_with("../")
    || reference == "."
    || reference == "..";
  if !is_relative {
    return None;
  }
  let candidate = config_dir.join(&reference);
  if candidate.is_file() {
    return Some(candidate);
  }
  let has_json_extension = Path::new(&reference)
    .extension()
    .is_some_and(|ext| ext.eq_ignore_ascii_case("json"));
  if !has_json_extension {
    // Append, never `with_extension`: `tsconfig.base` has a dot.
    let with_json = PathBuf::from(format!("{}.json", candidate.to_string_lossy()));
    if with_json.is_file() {
      return Some(with_json);
    }
  }
  let in_dir = candidate.join("tsconfig.json");
  if in_dir.is_file() {
    return Some(in_dir);
  }
  if !has_json_extension {
    let with_json_dir = PathBuf::from(format!("{}.json", candidate.to_string_lossy()));
    let nested = with_json_dir.join("tsconfig.json");
    if nested.is_file() {
      return Some(nested);
    }
  }
  None
}

/// Parses one file's honoured `compilerOptions` (absent options
/// yield an empty partial, so an `extends`-only child merges).
fn parse_partial(root: &[(String, JsonValue)], config_dir: &Path) -> PartialOptions {
  let Some(options) = object_get(root, "compilerOptions").and_then(JsonValue::as_object) else {
    return PartialOptions::default();
  };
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
  PartialOptions {
    lib: object_get(options, "lib").and_then(JsonValue::as_string_array),
    types: object_get(options, "types").and_then(JsonValue::as_string_array),
    type_roots,
    base_url,
    paths,
    paths_base_path: Some(paths_base_path),
    jsx: object_get(options, "jsx")
      .and_then(JsonValue::as_str)
      .map(ToOwned::to_owned),
    jsx_import_source: object_get(options, "jsxImportSource")
      .and_then(JsonValue::as_str)
      .map(ToOwned::to_owned),
    has_options: true,
  }
}

/// Parses the honoured `compilerOptions` fields out of `text`
/// (JSONC: comments and trailing commas tolerated), resolving
/// `typeRoots`/`baseUrl` against `config_dir`.
#[cfg(test)]
pub(super) fn parse_tsconfig_text(text: &str, config_dir: &Path) -> Option<TsconfigOptions> {
  let value = parse_jsonc(text)?;
  let root = value.as_object()?;
  let partial = parse_partial(root, config_dir);
  partial
    .has_options
    .then(|| partial.into_options(config_dir))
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
