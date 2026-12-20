//! The `sumu/architecture` rule and `package.json` rule loading.

use std::path::{Path, PathBuf};

use globset::GlobBuilder;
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
  let Some(parsed) = parse_json(text) else {
    return Vec::new();
  };
  let Some(root) = parsed.as_object() else {
    return Vec::new();
  };
  let mut rules = Vec::new();
  if let Some(togi) = root.get("togi") {
    match togi {
      Json::Object(fields) =>
        if let Some(rules_value) = fields.get("rules") {
          rules.extend(rules_from_value(rules_value));
        } else {
          rules.extend(rule_from_object(fields));
        },
      Json::Array(_) => rules.extend(rules_from_value(togi)),
      _ => {},
    }
  }
  if rules.is_empty() {
    if let Some(rules_value) = root.get("rules") {
      rules.extend(rules_from_value(rules_value));
    } else {
      rules.extend(rule_from_object(root));
    }
  }
  rules
}

fn rules_from_value(value: &Json) -> Vec<ArchitectureRule> {
  match value {
    Json::Array(items) => items
      .iter()
      .flat_map(|item| item.as_object().map_or_else(Vec::new, rule_from_object))
      .collect(),
    Json::Object(fields) => rule_from_object(fields),
    _ => Vec::new(),
  }
}

fn rule_from_object(fields: &serde_json::Map<String, Json>) -> Vec<ArchitectureRule> {
  let files_values: Vec<String> = match fields.get("files") {
    Some(Json::String(text)) => vec![text.clone()],
    Some(Json::Array(items)) => items
      .iter()
      .filter_map(|item| item.as_str().map(ToOwned::to_owned))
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

fn json_string_list(fields: &serde_json::Map<String, Json>, keys: &[&str]) -> Vec<String> {
  for key in keys {
    match fields.get(*key) {
      Some(Json::String(text)) => return vec![text.clone()],
      Some(Json::Array(items)) => {
        return items
          .iter()
          .filter_map(|item| item.as_str().map(ToOwned::to_owned))
          .collect();
      },
      _ => {},
    }
  }
  Vec::new()
}

pub(super) fn json_get<'a>(
  fields: &'a serde_json::Map<String, Json>,
  key: &str,
) -> Option<&'a Json> {
  fields.get(key)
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
    // With `literal_separator`, a slash-less pattern cannot match a path
    // containing `/` (and `*`/`?` never cross it), so matching the basename
    // alone preserves the old basename-or-full-path behaviour.
    let basename = path.rsplit('/').next().unwrap_or(path);
    return globset_matches(pattern, basename);
  }
  let pattern = normalize_pattern(pattern);
  let path = path
    .split('/')
    .filter(|segment| !segment.is_empty())
    .collect::<Vec<_>>()
    .join("/");
  if globset_matches(&pattern, &path) {
    return true;
  }
  // The old matcher treated a trailing `**` as zero or more segments, so
  // `src/domain/**` also matched `src/domain`; globset requires the
  // separator, so retry with trailing `**` segments stripped.
  let mut stripped = pattern.as_str();
  while let Some(prefix) = stripped.strip_suffix("/**") {
    if globset_matches(prefix, &path) {
      return true;
    }
    stripped = prefix;
  }
  false
}

/// Rewrites a slash-containing pattern for globset, preserving the old
/// matcher's segment handling: empty segments are dropped, and a segment
/// starting with `**` (e.g. `**.tg`) becomes `**` plus a single-segment
/// wildcard (`**/*.tg`), so it still matches at any depth.
fn normalize_pattern(pattern: &str) -> String {
  let mut segments: Vec<String> = Vec::new();
  for segment in pattern.split('/').filter(|segment| !segment.is_empty()) {
    if segment.len() > 2 && segment.starts_with("**") {
      let rest = segment.trim_start_matches('*');
      segments.push("**".to_owned());
      segments.push(format!("*{rest}"));
    } else {
      segments.push(segment.to_owned());
    }
  }
  segments.join("/")
}

fn globset_matches(pattern: &str, path: &str) -> bool {
  // `literal_separator` keeps `*` (and `?`) inside a single segment, as the
  // old segment matcher did; `backslash_escape` stays off because the old
  // matcher had no escape mechanism and treated `\` literally. Invalid
  // patterns (unclosed character class, ...) simply do not match.
  let Ok(glob) = GlobBuilder::new(pattern)
    .literal_separator(true)
    .backslash_escape(false)
    .build()
  else {
    return false;
  };
  glob.compile_matcher().is_match(path)
}
