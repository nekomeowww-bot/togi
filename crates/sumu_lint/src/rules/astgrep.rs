//! Project ast-grep lint rules: `.yaml` / `.yml` rule files listed in
//! `togi.lint.rules` in the nearest `package.json`.

use std::path::Path;

use crate::{
  AstGrepRuleConfig,
  LintDiagnostic,
  Severity,
  allow::State,
  json::{Json, parse_json},
  rules::architecture::{json_get, nearest_package_json},
};

/// Reads project ast-grep rules from the nearest `package.json` at or above
/// `path` (a file path, or a directory), walking up parent directories.
pub fn ast_grep_rules_for_path(path: &Path) -> Vec<AstGrepRuleConfig> {
  nearest_package_json(path).map_or_else(Vec::new, |(dir, text)| {
    ast_grep_rules_from_package_json(&text, &dir)
  })
}

pub fn ast_grep_rules_for_db_file(root: &str, file_path: &str) -> Vec<AstGrepRuleConfig> {
  if root.is_empty() {
    ast_grep_rules_for_path(Path::new(file_path))
  } else {
    ast_grep_rules_for_path(&Path::new(root).join(file_path))
  }
}

fn default_code(relative: &str) -> String {
  let stem = Path::new(relative)
    .file_stem()
    .and_then(|stem| stem.to_str())
    .unwrap_or("rule");
  format!("custom/{stem}")
}

/// Parses project ast-grep rules out of `package.json` text, loading each
/// listed `.yaml` / `.yml` file relative to `dir` (the package.json directory).
///
/// `togi.lint.rules` is a list of entries: a path string
/// (`"./rules/no-panic.yaml"`, code `custom/no-panic`, error severity)
/// or an object `{file, code?, severity?}` (`severity` is `"warning"`
/// or `"error"`, defaulting to error). Unreadable or unparseable rule
/// files are skipped.
#[must_use]
pub fn ast_grep_rules_from_package_json(text: &str, dir: &Path) -> Vec<AstGrepRuleConfig> {
  let Some(parsed) = parse_json(text) else {
    return Vec::new();
  };
  let Some(togi) = parsed
    .as_object()
    .and_then(|root| json_get(root, "togi"))
    .and_then(Json::as_object)
  else {
    return Vec::new();
  };
  let Some(lint) = json_get(togi, "lint").and_then(Json::as_object) else {
    return Vec::new();
  };
  let Some(items) = json_get(lint, "rules").and_then(Json::as_array) else {
    return Vec::new();
  };
  let mut rules = Vec::new();
  for item in items {
    let (relative, code, severity) = match item {
      Json::String(relative) => (relative.clone(), default_code(relative), Severity::Error),
      Json::Object(fields) => {
        let Some(Json::String(relative)) =
          json_get(fields, "file").or_else(|| json_get(fields, "path"))
        else {
          continue;
        };
        let code = match json_get(fields, "code") {
          Some(Json::String(code)) => code.clone(),
          _ => default_code(relative),
        };
        let severity = match json_get(fields, "severity") {
          Some(Json::String(text)) if text == "warning" => Severity::Warning,
          _ => Severity::Error,
        };
        (relative.clone(), code, severity)
      },
      _ => continue,
    };
    let Ok(rule_text) = std::fs::read_to_string(dir.join(&relative)) else {
      continue;
    };
    let Ok(rule) = sumu_migrate::parse_astgrep_rule(&rule_text) else {
      continue;
    };
    rules.push(AstGrepRuleConfig {
      code,
      severity,
      rule,
    });
  }
  rules
}

pub fn check_ast_grep_rules(
  db: &togi_db::Database,
  file: togi_db::SourceFile,
  rules: &[AstGrepRuleConfig],
  state: &mut State,
) {
  if rules.is_empty() {
    return;
  }
  let source = file.text(db);
  let kind = file.kind(db);
  for config in rules {
    for found in config.rule.diagnose(source, kind) {
      state.push(LintDiagnostic::new(
        config.code.clone(),
        config.severity,
        found.message,
        found.range,
      ));
    }
  }
}
