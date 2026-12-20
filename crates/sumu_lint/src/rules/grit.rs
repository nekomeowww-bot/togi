//! Project `GritQL` lint rules (ADR-0034): `.grit` files listed in
//! `togi.lint.rules` in the nearest `package.json` whose
//! `register_diagnostic` clauses become lint diagnostics.

use std::path::Path;

use crate::{
  GritRuleConfig,
  LintDiagnostic,
  Severity,
  allow::State,
  json::{Json, parse_json},
  rules::architecture::{json_get, nearest_package_json},
};

/// Reads project grit rules from the nearest `package.json` at or above
/// `path` (a file path, or a directory), walking up parent directories.
pub fn grit_rules_for_path(path: &Path) -> Vec<GritRuleConfig> {
  nearest_package_json(path).map_or_else(Vec::new, |(dir, text)| {
    grit_rules_from_package_json(&text, &dir)
  })
}

pub fn grit_rules_for_db_file(root: &str, file_path: &str) -> Vec<GritRuleConfig> {
  if root.is_empty() {
    grit_rules_for_path(Path::new(file_path))
  } else {
    grit_rules_for_path(&Path::new(root).join(file_path))
  }
}

fn default_code(relative: &str) -> String {
  let stem = Path::new(relative)
    .file_stem()
    .and_then(|stem| stem.to_str())
    .unwrap_or("rule");
  format!("custom/{stem}")
}

/// Parses project grit rules out of `package.json` text, loading each
/// listed `.grit` file relative to `dir` (the package.json directory).
///
/// `togi.lint.rules` is a list of entries: a path string
/// (`"./rules/no-panic.grit"`, code `custom/no-panic`, error severity)
/// or an object `{file, code?, severity?}` (`severity` is `"warning"`
/// or `"error"`, defaulting to error). Unreadable or unparseable rule
/// files are skipped.
#[must_use]
pub fn grit_rules_from_package_json(text: &str, dir: &Path) -> Vec<GritRuleConfig> {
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
    let Ok(rule) = sumu_migrate::parse_grit_rule(&rule_text) else {
      continue;
    };
    rules.push(GritRuleConfig {
      code,
      severity,
      rule,
    });
  }
  rules
}

pub fn check_grit_rules(
  db: &togi_db::Database,
  file: togi_db::SourceFile,
  rules: &[GritRuleConfig],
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
