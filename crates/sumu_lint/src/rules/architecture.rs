//! The `sumu/architecture` rule and `package.json` rule loading.

use std::path::{Path, PathBuf};

use togi_syntax::{AstNode as _, TogiImportDeclaration, TogiSyntaxKind, TogiSyntaxNode};

use crate::{
  ARCHITECTURE_CODE,
  ArchitectureRule,
  LintDiagnostic,
  Severity,
  allow::State,
  decode_string_token,
  json::{Json, parse_json},
};

/// The nearest `package.json` at or above `path` (a file path, or a
/// directory), walking up parent directories: its directory and text.
pub(super) fn nearest_package_json(path: &Path) -> Option<(PathBuf, String)> {
  let start = if path.is_dir() {
    path.to_path_buf()
  } else {
    path
      .parent()
      .map_or_else(|| Path::new(".").to_path_buf(), Path::to_path_buf)
  };
  for dir in start.ancestors() {
    let candidate = dir.join("package.json");
    if let Ok(text) = std::fs::read_to_string(&candidate) {
      return Some((dir.to_path_buf(), text));
    }
  }
  None
}

/// Reads architecture rules from the nearest `package.json` at or above
/// `path` (a file path, or a directory), walking up parent directories.
/// Returns an empty list when no such file has `togi.rules`.
pub fn architecture_rules_for_path(path: &Path) -> Vec<ArchitectureRule> {
  nearest_package_json(path).map_or_else(Vec::new, |(_dir, text)| {
    architecture_rules_from_package_json(&text)
  })
}

pub fn architecture_rules_for_db_file(root: &str, file_path: &str) -> Vec<ArchitectureRule> {
  if root.is_empty() {
    return architecture_rules_for_path(Path::new(file_path));
  }
  architecture_rules_for_path(&Path::new(root).join(file_path))
}

/// Parses architecture rules out of `package.json` text.
///
/// Accepts the ADR-0031 shape and `snake_case` field spellings; a single
/// rule object instead of a list also works.
#[must_use]
pub fn architecture_rules_from_package_json(text: &str) -> Vec<ArchitectureRule> {
  let Some(Json::Object(root)) = parse_json(text) else {
    return Vec::new();
  };
  let mut rules = Vec::new();
  if let Some(togi) = json_get(&root, "togi") {
    match togi {
      Json::Object(fields) =>
        if let Some(rules_value) = json_get(fields, "rules") {
          rules.extend(rules_from_value(rules_value));
        } else {
          rules.extend(rule_from_object(fields));
        },
      Json::Array(_) => rules.extend(rules_from_value(togi)),
      _ => {},
    }
  }
  if rules.is_empty() {
    if let Some(rules_value) = json_get(&root, "rules") {
      rules.extend(rules_from_value(rules_value));
    } else {
      rules.extend(rule_from_object(&root));
    }
  }
  rules
}

fn rules_from_value(value: &Json) -> Vec<ArchitectureRule> {
  match value {
    Json::Array(items) => items
      .iter()
      .flat_map(|item| match item {
        Json::Object(fields) => rule_from_object(fields),
        _ => Vec::new(),
      })
      .collect(),
    Json::Object(fields) => rule_from_object(fields),
    _ => Vec::new(),
  }
}

fn rule_from_object(fields: &[(String, Json)]) -> Vec<ArchitectureRule> {
  let files_values: Vec<String> = match json_get(fields, "files") {
    Some(Json::Str(text)) => vec![text.clone()],
    Some(Json::Array(items)) => items
      .iter()
      .filter_map(|item| match item {
        Json::Str(text) => Some(text.clone()),
        _ => None,
      })
      .collect(),
    _ => return Vec::new(),
  };
  let deny_imports = json_string_list(fields, &["denyImports", "deny_imports"]);
  let deny_effects = json_string_list(fields, &["denyEffects", "deny_effects"]);
  files_values
    .into_iter()
    .map(|files| ArchitectureRule {
      files,
      deny_imports: deny_imports.clone(),
      deny_effects: deny_effects.clone(),
    })
    .collect()
}

fn json_string_list(fields: &[(String, Json)], keys: &[&str]) -> Vec<String> {
  for key in keys {
    match json_get(fields, key) {
      Some(Json::Str(text)) => return vec![text.clone()],
      Some(Json::Array(items)) => {
        return items
          .iter()
          .filter_map(|item| match item {
            Json::Str(text) => Some(text.clone()),
            _ => None,
          })
          .collect();
      },
      _ => {},
    }
  }
  Vec::new()
}

pub(super) fn json_get<'a>(fields: &'a [(String, Json)], key: &str) -> Option<&'a Json> {
  fields
    .iter()
    .find(|(name, _)| name == key)
    .map(|(_, value)| value)
}

pub fn check_architecture(
  root: &TogiSyntaxNode,
  file_path: &str,
  rules: &[ArchitectureRule],
  state: &mut State,
) {
  if rules.is_empty() {
    return;
  }
  let applicable: Vec<&ArchitectureRule> = rules
    .iter()
    .filter(|rule| glob_matches(&rule.files, file_path))
    .collect();
  if applicable.is_empty() {
    return;
  }
  for node in root.descendants() {
    if node.kind() == TogiSyntaxKind::TOGI_IMPORT_DECLARATION
      && let Some(import) = TogiImportDeclaration::cast(node)
      && let Some(clause) = import.source_clause()
      && let Ok(source) = clause.source()
      && let Ok(token) = source.value()
    {
      let specifier = decode_string_token(token.text_trimmed());
      for rule in &applicable {
        if let Some(pattern) = rule
          .deny_imports
          .iter()
          .find(|pattern| import_matches(pattern, &specifier, file_path))
        {
          state.push(
            LintDiagnostic::new(
              ARCHITECTURE_CODE,
              Severity::Error,
              format!(
                "import `{specifier}` is forbidden in `{}` by architecture rule (denyImports: `{pattern}`)",
                rule.files
              ),
              token.text_trimmed_range(),
            )
            .with_hint("remove the import, or move this file out of the rule's `files` glob"),
          );
          break;
        }
      }
    }
  }
  let effects = state.effects.clone();
  for (effect_name, range) in &effects {
    for rule in &applicable {
      if rule.deny_effects.iter().any(|denied| denied == effect_name) {
        state.push(
          LintDiagnostic::new(
            ARCHITECTURE_CODE,
            Severity::Error,
            format!(
              "effect `{effect_name}` is forbidden in `{}` by architecture rule (denyEffects)",
              rule.files
            ),
            *range,
          )
          .with_hint("handle the effect locally or move this code out of the rule's `files` glob"),
        );
        break;
      }
    }
  }
}

fn import_matches(pattern: &str, specifier: &str, file_path: &str) -> bool {
  let mut candidates = vec![specifier.to_owned()];
  if specifier.starts_with('.') {
    candidates.push(resolve_relative(file_path, specifier));
  }
  for candidate in &candidates {
    let candidate = candidate.strip_prefix("./").unwrap_or(candidate);
    let pattern = pattern.strip_prefix("./").unwrap_or(pattern);
    if pattern.contains('*') || pattern.contains('?') {
      if glob_matches(pattern, candidate) {
        return true;
      }
    } else if candidate == pattern
      || candidate
        .strip_prefix(pattern)
        .is_some_and(|rest| rest.starts_with('/'))
    {
      return true;
    }
  }
  false
}

fn resolve_relative(file_path: &str, specifier: &str) -> String {
  let mut parts: Vec<&str> = file_path
    .rsplit_once('/')
    .map_or_else(Vec::new, |(dir, _)| dir.split('/').collect());
  for segment in specifier.split('/') {
    match segment {
      "" | "." => {},
      ".." => {
        parts.pop();
      },
      other => parts.push(other),
    }
  }
  parts.join("/")
}

/// Glob match with `**` (any number of whole segments), `*` (any run
/// inside a segment) and `?` (one character). A pattern without `/`
/// matches against the file's basename.
fn glob_matches(pattern: &str, path: &str) -> bool {
  let pattern = pattern.strip_prefix("./").unwrap_or(pattern);
  let path = path.strip_prefix("./").unwrap_or(path);
  if !pattern.contains('/') {
    let basename = path.rsplit('/').next().unwrap_or(path);
    return wildcard_matches(pattern, basename) || wildcard_matches(pattern, path);
  }
  let pattern_segments: Vec<&str> = pattern.split('/').filter(|s| !s.is_empty()).collect();
  let path_segments: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
  glob_segments(&pattern_segments, &path_segments)
}

fn glob_segments(pattern: &[&str], path: &[&str]) -> bool {
  if pattern.is_empty() {
    return path.is_empty();
  }
  if pattern[0] == "**" {
    // `**` matches zero or more segments.
    return (0 ..= path.len()).any(|skip| glob_segments(&pattern[1 ..], &path[skip ..]));
  }
  if path.is_empty() {
    return false;
  }
  if pattern[0].contains('*') && pattern[0].len() > 2 && pattern[0].starts_with("**") {
    // `**.tg` style: treat a segment starting with `**` as `*` plus a
    // zero-or-more-segments match by also trying the rest.
    if wildcard_matches(pattern[0], path[0]) && glob_segments(&pattern[1 ..], &path[1 ..]) {
      return true;
    }
    return glob_segments(pattern, &path[1 ..]);
  }
  wildcard_matches(pattern[0], path[0]) && glob_segments(&pattern[1 ..], &path[1 ..])
}

fn wildcard_matches(pattern: &str, text: &str) -> bool {
  let pattern: Vec<char> = pattern.chars().collect();
  let text: Vec<char> = text.chars().collect();
  wildcard_inner(&pattern, &text)
}

fn wildcard_inner(pattern: &[char], text: &[char]) -> bool {
  match pattern.first() {
    None => text.is_empty(),
    Some('*') => (0 ..= text.len()).any(|skip| wildcard_inner(&pattern[1 ..], &text[skip ..])),
    Some('?') => !text.is_empty() && wildcard_inner(&pattern[1 ..], &text[1 ..]),
    Some(expected) =>
      text.first().is_some_and(|actual| actual == expected)
        && wildcard_inner(&pattern[1 ..], &text[1 ..]),
  }
}
