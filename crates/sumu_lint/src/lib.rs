//! Linter for `.tg` / `.tgx` sources (sumu).
//!
//! Rules (ADR-0002, ADR-0022, ADR-0031):
//!
//! - `sumu/naming`: `camelCase` for value/function/parameter/local bindings,
//!   `PascalCase` for types, enum variants and JSX components. Names starting
//!   with `_` and `self` are ignored.
//! - `sumu/unused-binding`: an unused local `let` binding not prefixed
//!   with `_`.
//! - `sumu/unused-import`: an imported name never referenced in the module.
//! - `sumu/unnecessary-mut`: a `let mut` binding that is never reassigned.
//! - `sumu/architecture`: violations of `togi.rules` from the nearest
//!   `package.json` (`denyImports` / `denyEffects`), reported as errors.
//! - `sumu/no-unwrap`: `.unwrap()`, `.expect(...)` or `panic(...)` outside
//!   `#[test]` functions.
//! - `sumu/swallowed-error`: `<expr>.try.unwrapOr(...)`, or an `Err(_)`
//!   arm (or an `Err(name)` arm that never uses `name`).
//! - `sumu/wildcard-match`: a bare `_` arm in a match whose sibling arms
//!   are variant patterns (literal/range matches are skipped).
//! - `sumu/empty-test`: a `#[test]` function with no `inspect`, `assert`,
//!   `assertEq` or `panic` call (parameterized property tests are exempt).
//! - `sumu/suspicious-op`: a binary operator whose two operands are the
//!   same identifier/member/index expression (`a.x == a.x`).
//! - `sumu/redundant-closure`: a single-parameter closure `x => f(x)` that
//!   only forwards its parameter to `f`.
//! - `sumu/unused-must-use`: a discarded `.try` / `Ok(...)` / `Err(...)` /
//!   `Some(...)` expression statement (not a block's tail expression).
//! - `sumu/placeholder-reason`: an `#[allow(...)]` whose `reason:` is a
//!   placeholder (`TODO`, `FIXME`, `...`, ...) instead of a concrete reason.
//!
//! A diagnostic can be suppressed with
//! `#[allow(<rule>, reason: '...')]` on the enclosing item; a non-empty
//! `reason:` is required (ADR-0002), in particular for error rules.
//!
//! Analysis is syntax-based on the lossless CST from `togi_syntax` via
//! the shared `togi_db` database; name uses are approximated by path and
//! type-name references in the same file, which is enough for these rules
//! and keeps the linter free of new dependencies.

use std::path::Path;

use togi_syntax::{
  AnyTogiAttributeArgument,
  AnyTogiPattern,
  AstNode as _,
  TextRange,
  TogiAttribute,
  TogiEffect,
  TogiIdentifierPattern,
  TogiImportDeclaration,
  TogiLetStatement,
  TogiName,
  TogiSyntaxKind,
  TogiSyntaxNode,
};

/// Crate name.
pub const NAME: &str = "sumu_lint";

/// The `sumu/naming` rule code (ADR-0022).
pub const NAMING_CODE: &str = "sumu/naming";
/// The `sumu/unused-binding` rule code.
pub const UNUSED_BINDING_CODE: &str = "sumu/unused-binding";
/// The `sumu/unused-import` rule code.
pub const UNUSED_IMPORT_CODE: &str = "sumu/unused-import";
/// The `sumu/unnecessary-mut` rule code.
pub const UNNECESSARY_MUT_CODE: &str = "sumu/unnecessary-mut";
/// The `sumu/architecture` rule code (ADR-0031).
pub const ARCHITECTURE_CODE: &str = "sumu/architecture";
/// The `sumu/no-unwrap` rule code.
pub const NO_UNWRAP_CODE: &str = "sumu/no-unwrap";
/// The `sumu/swallowed-error` rule code.
pub const SWALLOWED_ERROR_CODE: &str = "sumu/swallowed-error";
/// The `sumu/wildcard-match` rule code.
pub const WILDCARD_MATCH_CODE: &str = "sumu/wildcard-match";
/// The `sumu/empty-test` rule code.
pub const EMPTY_TEST_CODE: &str = "sumu/empty-test";
/// The `sumu/suspicious-op` rule code.
pub const SUSPICIOUS_OP_CODE: &str = "sumu/suspicious-op";
/// The `sumu/redundant-closure` rule code.
pub const REDUNDANT_CLOSURE_CODE: &str = "sumu/redundant-closure";
/// The `sumu/unused-must-use` rule code.
pub const UNUSED_MUST_USE_CODE: &str = "sumu/unused-must-use";
/// The `sumu/placeholder-reason` rule code (ADR-0002 reason hygiene).
pub const PLACEHOLDER_REASON_CODE: &str = "sumu/placeholder-reason";

/// Returns the crate name.
#[must_use]
pub const fn name() -> &'static str {
  NAME
}

/// Returns the name of the `togi_syntax` dependency.
#[must_use]
pub const fn togi_syntax_name() -> &'static str {
  togi_syntax::name()
}

/// Returns the name of the `togi_db` dependency.
#[must_use]
pub const fn togi_db_name() -> &'static str {
  togi_db::name()
}

/// How serious a lint diagnostic is. Architecture violations are errors;
/// every other rule is a warning.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Severity {
  /// A warning: reported, but `sumu lint` only fails on it with
  /// `--deny-warnings`.
  Warning,
  /// An error: `sumu lint` fails, and suppressing it needs a reason.
  Error,
}

impl Severity {
  /// The lowercase spelling used in `--json` output and human output.
  #[must_use]
  pub const fn as_str(self) -> &'static str {
    match self {
      Self::Warning => "warning",
      Self::Error => "error",
    }
  }
}

impl std::fmt::Display for Severity {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.write_str(self.as_str())
  }
}

/// One lint finding.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct LintDiagnostic {
  /// The rule code, e.g. `sumu/naming`.
  pub code: &'static str,
  /// Whether this is a warning or an error.
  pub severity: Severity,
  /// What is wrong, without location or code.
  pub message: String,
  /// Where in the file the problem is.
  pub range: TextRange,
  /// An optional hint, e.g. the suggested spelling or shape.
  pub hint: Option<String>,
}

impl LintDiagnostic {
  /// Builds a diagnostic.
  #[must_use]
  pub fn new(
    code: &'static str,
    severity: Severity,
    message: impl Into<String>,
    range: TextRange,
  ) -> Self {
    Self {
      code,
      severity,
      message: message.into(),
      range,
      hint: None,
    }
  }

  /// Adds a hint, for example a suggested new name.
  #[must_use]
  pub fn with_hint(mut self, hint: impl Into<String>) -> Self {
    self.hint = Some(hint.into());
    self
  }

  /// The rule code, e.g. `sumu/naming`.
  #[must_use]
  pub const fn code(&self) -> &'static str {
    self.code
  }

  /// Whether this is a warning or an error.
  #[must_use]
  pub const fn severity(&self) -> Severity {
    self.severity
  }

  /// What is wrong, without location or code.
  #[must_use]
  pub fn message(&self) -> &str {
    &self.message
  }

  /// Where in the file the problem is.
  #[must_use]
  pub const fn range(&self) -> TextRange {
    self.range
  }

  /// The optional hint.
  #[must_use]
  pub fn hint(&self) -> Option<&str> {
    self.hint.as_deref()
  }
}

/// One architecture rule from `togi.rules` in `package.json` (ADR-0031):
/// files matching `files` may not import `deny_imports` or use
/// `deny_effects`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct ArchitectureRule {
  /// Glob for the files the rule applies to, e.g. `src/domain/**`.
  pub files: String,
  /// Forbidden import specifiers or globs, e.g. `react` or `src/ui/**`.
  pub deny_imports: Vec<String>,
  /// Forbidden effect names, e.g. `Js` or `Async`.
  pub deny_effects: Vec<String>,
}

impl ArchitectureRule {
  /// Builds a rule from its three parts.
  #[must_use]
  pub fn new(
    files: impl Into<String>,
    deny_imports: Vec<String>,
    deny_effects: Vec<String>,
  ) -> Self {
    Self {
      files: files.into(),
      deny_imports,
      deny_effects,
    }
  }
}

/// Linter settings.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LintConfig {
  /// Architecture rules; when empty, the nearest `package.json` above the
  /// file (when it is on disk under `package.root`) is consulted.
  pub architecture_rules: Vec<ArchitectureRule>,
}

/// Lints one file against every rule.
///
/// `package` and `file` are the salsa inputs in `db`; the returned
/// diagnostics are in source order.
#[must_use]
pub fn lint_file(
  db: &togi_db::Database,
  package: togi_db::Package,
  file: togi_db::SourceFile,
  config: &LintConfig,
) -> Vec<LintDiagnostic> {
  let parsed = togi_db::parse(db, file);
  let Some(module) = parsed.module() else {
    return Vec::new();
  };
  let root = module.syntax().clone();
  let file_path = file.path(db).to_owned();
  let rules = if config.architecture_rules.is_empty() {
    architecture_rules_for_db_file(package.root(db), &file_path)
  } else {
    config.architecture_rules.clone()
  };
  let mut state = State {
    allows: collect_allows(&root),
    references: Vec::new(),
    assignments: Vec::new(),
    effects: Vec::new(),
    imports: Vec::new(),
    diagnostics: Vec::new(),
  };
  collect_usages(&root, &mut state);
  check_placeholder_reasons(&mut state);
  check_unused_must_use(&root, &mut state);
  check_naming(&root, &mut state);
  check_unused_bindings(&root, &mut state);
  check_unused_imports(&mut state);
  check_architecture(&root, &file_path, &rules, &mut state);
  check_anti_slop(&root, &mut state);
  state.diagnostics.sort_by(|a, b| {
    (u32::from(a.range.start()), a.code, &a.message).cmp(&(
      u32::from(b.range.start()),
      b.code,
      &b.message,
    ))
  });
  state.diagnostics.dedup();
  state.diagnostics
}

/// Reads architecture rules from the nearest `package.json` at or above
/// `path` (a file path, or a directory), walking up parent directories.
/// Returns an empty list when no such file has `togi.rules`.
#[must_use]
pub fn architecture_rules_for_path(path: &Path) -> Vec<ArchitectureRule> {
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
      return architecture_rules_from_package_json(&text);
    }
  }
  Vec::new()
}

fn architecture_rules_for_db_file(root: &str, file_path: &str) -> Vec<ArchitectureRule> {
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

fn json_get<'a>(fields: &'a [(String, Json)], key: &str) -> Option<&'a Json> {
  fields
    .iter()
    .find(|(name, _)| name == key)
    .map(|(_, value)| value)
}

// ---------------------------------------------------------------------------
// Minimal JSON reader (enough for package.json rules; no new dependency).
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
enum Json {
  Null,
  Str(String),
  Array(Vec<Self>),
  Object(Vec<(String, Self)>),
  Other,
}

fn parse_json(text: &str) -> Option<Json> {
  let mut parser = JsonParser {
    bytes: text.as_bytes(),
    pos: 0,
  };
  parser.skip_ws();
  let value = parser.value()?;
  parser.skip_ws();
  (parser.pos == parser.bytes.len()).then_some(value)
}

struct JsonParser<'a> {
  bytes: &'a [u8],
  pos: usize,
}

impl JsonParser<'_> {
  fn skip_ws(&mut self) {
    while self
      .bytes
      .get(self.pos)
      .is_some_and(u8::is_ascii_whitespace)
    {
      self.pos += 1;
    }
  }

  fn peek(&self) -> Option<u8> {
    self.bytes.get(self.pos).copied()
  }

  fn value(&mut self) -> Option<Json> {
    match self.peek()? {
      b'"' => self.string().map(Json::Str),
      b'{' => self.object(),
      b'[' => self.array(),
      b't' | b'f' | b'n' => self.literal(),
      _ => self.other_scalar(),
    }
  }

  fn literal(&mut self) -> Option<Json> {
    for word in ["true", "false", "null"] {
      if self.bytes[self.pos ..].starts_with(word.as_bytes()) {
        self.pos += word.len();
        return Some(if word == "null" {
          Json::Null
        } else {
          Json::Other
        });
      }
    }
    None
  }

  fn other_scalar(&mut self) -> Option<Json> {
    let start = self.pos;
    while self
      .peek()
      .is_some_and(|b| b.is_ascii_alphanumeric() || b"-+.eE".contains(&b))
    {
      self.pos += 1;
    }
    (self.pos > start).then_some(Json::Other)
  }

  fn string(&mut self) -> Option<String> {
    if self.peek()? != b'"' {
      return None;
    }
    self.pos += 1;
    let mut out = String::new();
    loop {
      let byte = self.peek()?;
      self.pos += 1;
      match byte {
        b'"' => return Some(out),
        b'\\' => {
          let escaped = self.peek()?;
          self.pos += 1;
          match escaped {
            b'n' => out.push('\n'),
            b't' => out.push('\t'),
            b'r' => out.push('\r'),
            b'u' => {
              let hex = self.bytes.get(self.pos .. self.pos + 4)?;
              let code = u32::from_str_radix(std::str::from_utf8(hex).ok()?, 16).ok()?;
              self.pos += 4;
              out.push(char::from_u32(code)?);
            },
            other => out.push(char::from(other)),
          }
        },
        _ => {
          // Reassemble the UTF-8 sequence starting at this byte.
          let start = self.pos - 1;
          let width = utf8_width(byte);
          let chunk = self.bytes.get(start .. start + width)?;
          out.push_str(std::str::from_utf8(chunk).ok()?);
          self.pos = start + width;
        },
      }
    }
  }

  fn object(&mut self) -> Option<Json> {
    self.pos += 1; // '{'
    let mut fields = Vec::new();
    self.skip_ws();
    if self.peek() == Some(b'}') {
      self.pos += 1;
      return Some(Json::Object(fields));
    }
    loop {
      self.skip_ws();
      let key = self.string()?;
      self.skip_ws();
      if self.peek()? != b':' {
        return None;
      }
      self.pos += 1;
      self.skip_ws();
      fields.push((key, self.value()?));
      self.skip_ws();
      match self.peek()? {
        b',' => self.pos += 1,
        b'}' => {
          self.pos += 1;
          return Some(Json::Object(fields));
        },
        _ => return None,
      }
    }
  }

  fn array(&mut self) -> Option<Json> {
    self.pos += 1; // '['
    let mut items = Vec::new();
    self.skip_ws();
    if self.peek() == Some(b']') {
      self.pos += 1;
      return Some(Json::Array(items));
    }
    loop {
      self.skip_ws();
      items.push(self.value()?);
      self.skip_ws();
      match self.peek()? {
        b',' => self.pos += 1,
        b']' => {
          self.pos += 1;
          return Some(Json::Array(items));
        },
        _ => return None,
      }
    }
  }
}

const fn utf8_width(first: u8) -> usize {
  if first < 0x80 {
    1
  } else if first >= 0xF0 {
    4
  } else if first >= 0xE0 {
    3
  } else {
    2
  }
}

// ---------------------------------------------------------------------------
// Shared analysis state
// ---------------------------------------------------------------------------

struct AllowDirective {
  /// Normalized rule spelling (`naming`, or `all`), without the `sumu`
  /// prefix and with `-` separators.
  code: String,
  has_reason: bool,
  /// The decoded `reason:` text, when the attribute carries one.
  reason_text: Option<String>,
  /// Range of the `reason:` value (or of the attribute when absent).
  reason_range: TextRange,
  range: TextRange,
}

#[derive(Clone)]
struct ImportBinding {
  local_name: String,
  range: TextRange,
}

struct State {
  allows: Vec<AllowDirective>,
  references: Vec<(String, TextRange)>,
  assignments: Vec<(String, TextRange)>,
  effects: Vec<(String, TextRange)>,
  imports: Vec<ImportBinding>,
  diagnostics: Vec<LintDiagnostic>,
}

impl State {
  fn push(&mut self, diagnostic: LintDiagnostic) {
    let short = diagnostic
      .code
      .strip_prefix("sumu/")
      .unwrap_or(diagnostic.code);
    let matching: Vec<&AllowDirective> = self
      .allows
      .iter()
      .filter(|allow| {
        allow_matches(&allow.code, short)
          && diagnostic.range.start() >= allow.range.start()
          && diagnostic.range.end() <= allow.range.end()
      })
      .collect();
    if matching.iter().any(|allow| allow.has_reason) {
      return;
    }
    let mut diagnostic = diagnostic;
    if !matching.is_empty() {
      let note = format!(
        "add a reason to the `#[allow(...)]`: `#[allow({}, reason: '...')]`",
        diagnostic.code
      );
      diagnostic.hint = Some(match diagnostic.hint.take() {
        Some(hint) => format!("{hint}; {note}"),
        None => note,
      });
    }
    self.diagnostics.push(diagnostic);
  }
}

fn allow_matches(allow_code: &str, short: &str) -> bool {
  allow_code == "all"
    || allow_code.is_empty()
    || allow_code == short
    || (allow_code == "unused" && short.starts_with("unused-"))
    || (allow_code == "dead-code" && short.starts_with("unused-"))
}

fn collect_allows(root: &TogiSyntaxNode) -> Vec<AllowDirective> {
  let mut allows = Vec::new();
  for node in root.descendants() {
    if node.kind() != TogiSyntaxKind::TOGI_ATTRIBUTE {
      continue;
    }
    let Some(attribute) = TogiAttribute::cast(node.clone()) else {
      continue;
    };
    let Ok(name_node) = attribute.name() else {
      continue;
    };
    let (name, _) = name_info(&name_node);
    if name != "allow" {
      continue;
    }
    // attribute -> list -> attributes -> the item it decorates.
    let Some(item) = node.ancestors().find(|ancestor| {
      !matches!(
        ancestor.kind(),
        TogiSyntaxKind::TOGI_ATTRIBUTE
          | TogiSyntaxKind::TOGI_ATTRIBUTE_LIST
          | TogiSyntaxKind::TOGI_ATTRIBUTES
      )
    }) else {
      continue;
    };
    let mut codes: Vec<String> = Vec::new();
    let mut has_reason = false;
    let mut reason_text: Option<String> = None;
    let mut reason_range = node.text_trimmed_range();
    if let Some(args) = attribute.arguments()
      && let Some(items) = Some(args.items())
    {
      for item_arg in &items {
        let Ok(item_arg) = item_arg else {
          continue;
        };
        match &item_arg {
          AnyTogiAttributeArgument::TogiAttributeAssignment(assignment) => {
            if let Ok(key) = assignment.name()
              && let Ok(value) = assignment.value()
            {
              let (key_text, _) = name_info(&key);
              if key_text == "reason" {
                let decoded = decode_string_token(&value.syntax().to_string());
                reason_range = value.syntax().text_trimmed_range();
                has_reason = !decoded.trim().is_empty() && !is_placeholder_reason(&decoded);
                reason_text = Some(decoded);
              }
            }
          },
          AnyTogiAttributeArgument::AnyTogiExpression(expr) => {
            let text: String = expr
              .syntax()
              .to_string()
              .chars()
              .filter(|c| !c.is_whitespace())
              .collect();
            codes.push(normalize_allow_code(&text));
          },
        }
      }
    }
    if codes.is_empty() {
      codes.push(String::new());
    }
    let range = item.text_range_with_trivia();
    // Trim leading trivia/newlines: use the node's trimmed range via a
    // throwaway cast through AstNode on the syntax node is unavailable, so
    // keep the trivia range; containment checks still work.
    for code in codes {
      allows.push(AllowDirective {
        code,
        has_reason,
        reason_text: reason_text.clone(),
        reason_range,
        range,
      });
    }
  }
  allows
}

/// Whether a decoded `reason:` text is a placeholder rather than a
/// concrete explanation (case-insensitive, trimmed).
fn is_placeholder_reason(text: &str) -> bool {
  matches!(
    text.trim().to_ascii_lowercase().as_str(),
    "todo" | "fixme" | "..." | "none" | "n/a"
  )
}

/// `sumu/placeholder-reason`: one diagnostic per placeholder `reason:`.
/// Pushed directly (not through `State::push`) so the placeholder
/// suppression itself can never silence it; `has_reason` is already
/// false for placeholders, so the suppressed rule still fires too.
fn check_placeholder_reasons(state: &mut State) {
  let placeholders: Vec<(String, TextRange)> = state
    .allows
    .iter()
    .filter_map(|allow| {
      allow
        .reason_text
        .as_ref()
        .filter(|text| is_placeholder_reason(text))
        .map(|text| (text.clone(), allow.reason_range))
    })
    .collect();
  for (reason, range) in placeholders {
    state.diagnostics.push(
      LintDiagnostic::new(
        PLACEHOLDER_REASON_CODE,
        Severity::Warning,
        format!(
          "placeholder `reason: '{reason}'` in `#[allow(...)]` does not explain this suppression"
        ),
        range,
      )
      .with_hint("replace the placeholder reason with a concrete explanation"),
    );
  }
}

/// `sumu/unused-must-use`: expression statements that discard a
/// `.try` result or a bare `Ok(...)`/`Err(...)`/`Some(...)` value.
/// The tail expression of a block is its value, so it is not flagged.
fn check_unused_must_use(root: &TogiSyntaxNode, state: &mut State) {
  for node in root.descendants() {
    if node.kind() != TogiSyntaxKind::TOGI_EXPRESSION_STATEMENT {
      continue;
    }
    if is_tail_block_statement(&node) {
      continue;
    }
    let Some(stmt) = togi_syntax::TogiExpressionStatement::cast(node.clone()) else {
      continue;
    };
    let Ok(expression) = stmt.expression() else {
      continue;
    };
    let expr_node = unwrap_parenthesized(expression.syntax());
    let what: Option<String> = if spine_contains_try(&expr_node)
      && matches!(
        peeled_postfix_kind(&expr_node),
        Some(TogiSyntaxKind::TOGI_TRY_EXPRESSION)
      ) {
      Some("`.try` result".to_owned())
    } else if let Some(call) = togi_syntax::TogiCallExpression::cast(expr_node)
      && let Ok(callee) = call.callee()
      && ["Ok", "Err", "Some"].contains(&callee_path_name(&callee).as_str())
    {
      Some(format!("`{}()` value", callee_path_name(&callee)))
    } else {
      None
    };
    let Some(what) = what else {
      continue;
    };
    state.push(
      LintDiagnostic::new(
        UNUSED_MUST_USE_CODE,
        Severity::Warning,
        format!("discarded {what} must be used"),
        node.text_trimmed_range(),
      )
      .with_hint("assign, return, or match on the result instead of discarding it"),
    );
  }
}

/// Whether `node` is the last statement of its block (the block's
/// tail/value), as opposed to a statement in a module or mid-block.
fn is_tail_block_statement(node: &TogiSyntaxNode) -> bool {
  let Some(list) = node.parent() else {
    return false;
  };
  if list.kind() != TogiSyntaxKind::TOGI_STATEMENT_LIST {
    return false;
  }
  let Some(block) = list.parent() else {
    return false;
  };
  if block.kind() != TogiSyntaxKind::TOGI_BLOCK_EXPRESSION {
    return false;
  }
  list.children().last().is_some_and(|last| {
    last.kind() == node.kind()
      && last.text_trimmed_range().start() == node.text_trimmed_range().start()
      && last.text_trimmed_range().end() == node.text_trimmed_range().end()
  })
}

/// The kind reached by peeling `.await` / `?` postfix layers (and
/// parentheses) off `node`.
fn peeled_postfix_kind(node: &TogiSyntaxNode) -> Option<TogiSyntaxKind> {
  let mut current = unwrap_parenthesized(node);
  loop {
    match current.kind() {
      TogiSyntaxKind::TOGI_AWAIT_EXPRESSION | TogiSyntaxKind::TOGI_PROPAGATE_EXPRESSION => {
        let inner = current.children().next()?;
        current = unwrap_parenthesized(&inner);
      },
      kind => return Some(kind),
    }
  }
}

fn normalize_allow_code(text: &str) -> String {
  let mut code = text
    .trim()
    .trim_matches(|c| c == '\'' || c == '"')
    .to_owned();
  for prefix in ["sumu/", "sumu::", "sumu_", "sumu-"] {
    if let Some(rest) = code.strip_prefix(prefix) {
      code = rest.to_owned();
      break;
    }
  }
  code.replace('_', "-")
}

fn collect_usages(root: &TogiSyntaxNode, state: &mut State) {
  for node in root.descendants() {
    match node.kind() {
      TogiSyntaxKind::TOGI_PATH_EXPRESSION => {
        if let Some(path) = togi_syntax::TogiPathExpression::cast(node.clone())
          && let Some(first) = first_path_segment(&path)
          && let Some(name_node) = first.as_togi_name()
        {
          state.references.push(name_info(name_node));
        }
      },
      TogiSyntaxKind::TOGI_REFERENCE_TYPE => {
        if let Some(ty) = togi_syntax::TogiReferenceType::cast(node.clone())
          && let Some(Ok(name_node)) = first_type_name(&ty)
        {
          state.references.push(name_info(&name_node));
        }
      },
      TogiSyntaxKind::TOGI_SHORTHAND_RECORD_FIELD => {
        if let Some(field) = togi_syntax::TogiShorthandRecordField::cast(node.clone())
          && let Ok(name_node) = field.name()
        {
          state.references.push(name_info(&name_node));
        }
      },
      TogiSyntaxKind::TOGI_EXPORT_SPECIFIER => {
        if let Some(spec) = togi_syntax::TogiExportSpecifier::cast(node.clone())
          && let Ok(name_node) = spec.name()
        {
          state.references.push(name_info(&name_node));
        }
      },
      TogiSyntaxKind::TOGI_EFFECT => {
        if let Some(effect) = TogiEffect::cast(node.clone())
          && let Ok(name_node) = effect.name()
        {
          let info = name_info(&name_node);
          state.effects.push(info.clone());
          state.references.push(info);
        }
      },
      TogiSyntaxKind::TOGI_ASSIGNMENT_STATEMENT => {
        if let Some(assign) = togi_syntax::TogiAssignmentStatement::cast(node.clone())
          && let Ok(target) = assign.target()
          && let Some(root_name) = assignment_root_name(&target.syntax().clone())
        {
          state.assignments.push(root_name);
        }
      },
      TogiSyntaxKind::TOGI_IMPORT_DECLARATION => {
        collect_import(&node, state);
      },
      TogiSyntaxKind::TOGI_JSX_NAME => {
        if is_jsx_tag_name(&node)
          && let Some(jsx) = togi_syntax::TogiJsxName::cast(node.clone())
          && let Ok(token) = jsx.value_token()
        {
          state
            .references
            .push((token.text_trimmed().to_owned(), token.text_trimmed_range()));
        }
      },
      TogiSyntaxKind::TOGI_IDENTIFIER_PATTERN => {
        // A bare PascalCase pattern name refers to a variant/constant
        // rather than binding (ADR-0008), so it counts as a use.
        if let Some(pattern) = TogiIdentifierPattern::cast(node.clone())
          && let Ok(name_node) = pattern.name()
        {
          let (text, range) = name_info(&name_node);
          if text.chars().next().is_some_and(char::is_uppercase) {
            state.references.push((text, range));
          }
        }
      },
      _ => {},
    }
  }
}

fn collect_import(node: &TogiSyntaxNode, state: &mut State) {
  let Some(import) = TogiImportDeclaration::cast(node.clone()) else {
    return;
  };
  if let Some(default) = import.default_specifier()
    && let Ok(name_node) = default.name()
  {
    state.imports.push(ImportBinding {
      local_name: name_info(&name_node).0,
      range: name_info(&name_node).1,
    });
  }
  if let Some(any) = import.specifiers() {
    match any {
      togi_syntax::AnyTogiImportSpecifiers::TogiNamedImports(named) => {
        for spec in &named.specifiers() {
          let Ok(spec) = spec else {
            continue;
          };
          let local = spec.alias().or_else(|| spec.name().ok());
          if let Some(name_node) = local {
            let (local_name, range) = name_info(&name_node);
            state.imports.push(ImportBinding { local_name, range });
          }
        }
      },
      togi_syntax::AnyTogiImportSpecifiers::TogiNamespaceSpecifier(ns) => {
        if let Ok(name_node) = ns.name() {
          let (local_name, range) = name_info(&name_node);
          state.imports.push(ImportBinding { local_name, range });
        }
      },
    }
  }
}

fn first_path_segment(
  path: &togi_syntax::TogiPathExpression,
) -> Option<togi_syntax::AnyTogiPathSegment> {
  let segments = path.segments();
  (&segments).into_iter().next().and_then(Result::ok)
}

fn first_type_name(
  ty: &togi_syntax::TogiReferenceType,
) -> Option<togi_syntax::SyntaxResult<TogiName>> {
  let names = ty.names();
  (&names).into_iter().next()
}

fn assignment_root_name(target: &TogiSyntaxNode) -> Option<(String, TextRange)> {
  match target.kind() {
    TogiSyntaxKind::TOGI_PATH_EXPRESSION => {
      let path = togi_syntax::TogiPathExpression::cast(target.clone())?;
      let first = first_path_segment(&path)?;
      let name_node = first.as_togi_name()?;
      Some(name_info(name_node))
    },
    TogiSyntaxKind::TOGI_MEMBER_EXPRESSION => {
      let member = togi_syntax::TogiMemberExpression::cast(target.clone())?;
      assignment_root_name(&member.object().ok()?.syntax().clone())
    },
    TogiSyntaxKind::TOGI_INDEX_EXPRESSION => {
      let index = togi_syntax::TogiIndexExpression::cast(target.clone())?;
      assignment_root_name(&index.object().ok()?.syntax().clone())
    },
    TogiSyntaxKind::TOGI_PARENTHESIZED_EXPRESSION => {
      let paren = togi_syntax::TogiParenthesizedExpression::cast(target.clone())?;
      assignment_root_name(&paren.expression().ok()?.syntax().clone())
    },
    _ => None,
  }
}

fn is_jsx_tag_name(node: &TogiSyntaxNode) -> bool {
  let mut in_tag = false;
  for ancestor in node.ancestors() {
    match ancestor.kind() {
      TogiSyntaxKind::TOGI_JSX_ATTRIBUTE
      | TogiSyntaxKind::TOGI_JSX_ATTRIBUTE_LIST
      | TogiSyntaxKind::TOGI_JSX_ATTRIBUTE_INITIALIZER_CLAUSE => return false,
      TogiSyntaxKind::TOGI_JSX_OPENING_ELEMENT
      | TogiSyntaxKind::TOGI_JSX_CLOSING_ELEMENT
      | TogiSyntaxKind::TOGI_JSX_SELF_CLOSING_ELEMENT_EXPRESSION => in_tag = true,
      TogiSyntaxKind::TOGI_JSX_MEMBER_NAME | TogiSyntaxKind::TOGI_JSX_NAME => {},
      _ =>
        if in_tag {
          return true;
        },
    }
  }
  in_tag
}

// ---------------------------------------------------------------------------
// sumu/naming
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_lines, reason = "one arm per declaration kind")]
fn check_naming(root: &TogiSyntaxNode, state: &mut State) {
  for node in root.descendants() {
    match node.kind() {
      TogiSyntaxKind::TOGI_FN_DECLARATION => {
        if let Some(decl) = togi_syntax::TogiFnDeclaration::cast(node.clone())
          && let Ok(name_node) = decl.name()
        {
          let (text, range) = name_info(&name_node);
          // A PascalCase `fn` is a component definition, not a camelCase
          // value function (ADR-0022); its JSX uses are checked instead.
          if !text.chars().next().is_some_and(char::is_uppercase) {
            check_case(state, &text, range, Case::Camel, "function");
          }
        }
      },
      TogiSyntaxKind::TOGI_EFFECT_FN_OPERATION => {
        if let Some(op) = togi_syntax::TogiEffectFnOperation::cast(node.clone())
          && let Ok(name_node) = op.name()
        {
          let (text, range) = name_info(&name_node);
          check_case(state, &text, range, Case::Camel, "effect operation");
        }
      },
      TogiSyntaxKind::TOGI_EFFECT_CTL_OPERATION => {
        if let Some(op) = togi_syntax::TogiEffectCtlOperation::cast(node.clone())
          && let Ok(name_node) = op.name()
        {
          let (text, range) = name_info(&name_node);
          check_case(state, &text, range, Case::Camel, "effect operation");
        }
      },
      TogiSyntaxKind::TOGI_STRUCT_DECLARATION => {
        if let Some(decl) = togi_syntax::TogiStructDeclaration::cast(node.clone())
          && let Ok(name_node) = decl.name()
        {
          let (text, range) = name_info(&name_node);
          check_case(state, &text, range, Case::Pascal, "struct");
        }
      },
      TogiSyntaxKind::TOGI_ENUM_DECLARATION => {
        if let Some(decl) = togi_syntax::TogiEnumDeclaration::cast(node.clone())
          && let Ok(name_node) = decl.name()
        {
          let (text, range) = name_info(&name_node);
          check_case(state, &text, range, Case::Pascal, "enum");
        }
      },
      TogiSyntaxKind::TOGI_TYPE_ALIAS_DECLARATION => {
        if let Some(decl) = togi_syntax::TogiTypeAliasDeclaration::cast(node.clone())
          && let Ok(name_node) = decl.name()
        {
          let (text, range) = name_info(&name_node);
          check_case(state, &text, range, Case::Pascal, "type");
        }
      },
      TogiSyntaxKind::TOGI_EFFECT_DECLARATION => {
        if let Some(decl) = togi_syntax::TogiEffectDeclaration::cast(node.clone())
          && let Ok(name_node) = decl.name()
        {
          let (text, range) = name_info(&name_node);
          check_case(state, &text, range, Case::Pascal, "effect");
        }
      },
      TogiSyntaxKind::TOGI_EFFECT_ALIAS_DECLARATION => {
        if let Some(decl) = togi_syntax::TogiEffectAliasDeclaration::cast(node.clone())
          && let Ok(name_node) = decl.name()
        {
          let (text, range) = name_info(&name_node);
          check_case(state, &text, range, Case::Pascal, "effect");
        }
      },
      TogiSyntaxKind::TOGI_ENUM_VARIANT => {
        if let Some(variant) = togi_syntax::TogiEnumVariant::cast(node.clone())
          && let Ok(name_node) = variant.name()
        {
          let (text, range) = name_info(&name_node);
          check_case(state, &text, range, Case::Pascal, "enum variant");
        }
      },
      TogiSyntaxKind::TOGI_IDENTIFIER_PATTERN => {
        if let Some(pattern) = TogiIdentifierPattern::cast(node.clone())
          && let Ok(name_node) = pattern.name()
        {
          let (text, range) = name_info(&name_node);
          check_binding_pattern(state, &node, &text, range);
        }
      },
      TogiSyntaxKind::TOGI_PIPE_PARAMETER => {
        if let Some(param) = togi_syntax::TogiPipeParameter::cast(node.clone())
          && let Ok(name_node) = param.name()
        {
          let (text, range) = name_info(&name_node);
          check_case(state, &text, range, Case::Camel, "parameter");
        }
      },
      TogiSyntaxKind::TOGI_JSX_NAME => {
        if is_jsx_tag_name(&node)
          && let Some(jsx) = togi_syntax::TogiJsxName::cast(node.clone())
          && let Ok(token) = jsx.value_token()
        {
          let text = token.text_trimmed();
          if text.chars().next().is_some_and(char::is_uppercase) && !text.contains('-') {
            check_case(
              state,
              text,
              token.text_trimmed_range(),
              Case::Pascal,
              "component",
            );
          }
        }
      },
      _ => {},
    }
  }
}

#[derive(Clone, Copy)]
enum Case {
  Camel,
  Pascal,
}

fn check_case(state: &mut State, text: &str, range: TextRange, case: Case, what: &str) {
  if ignored_name(text) {
    return;
  }
  let (ok, expected) = match case {
    Case::Camel => (is_camel_case(text), "camelCase"),
    Case::Pascal => (is_pascal_case(text), "PascalCase"),
  };
  if ok {
    return;
  }
  let suggested = match case {
    Case::Camel => to_camel_case(text),
    Case::Pascal => to_pascal_case(text),
  };
  let mut diagnostic = LintDiagnostic::new(
    NAMING_CODE,
    Severity::Warning,
    format!("{what} `{text}` should be {expected}"),
    range,
  );
  if suggested != text && !suggested.is_empty() {
    diagnostic = diagnostic.with_hint(format!("rename it to `{suggested}`"));
  }
  state.push(diagnostic);
}

fn check_binding_pattern(state: &mut State, node: &TogiSyntaxNode, text: &str, range: TextRange) {
  if ignored_name(text) {
    return;
  }
  // Record-pattern shorthands name a field, not a chosen binding name.
  if node
    .parent()
    .is_some_and(|parent| parent.kind() == TogiSyntaxKind::TOGI_RECORD_PATTERN_FIELD_LIST)
  {
    return;
  }
  let in_match_arm = nearest_context_is_match_arm(node);
  if in_match_arm && text.chars().next().is_some_and(char::is_uppercase) && !text.contains('_') {
    // A bare PascalCase name in a match arm is a variant/constant
    // reference, not a binding (ADR-0008).
    return;
  }
  let (what, case) = if is_parameter_pattern(node) {
    ("parameter", Case::Camel)
  } else {
    ("binding", Case::Camel)
  };
  check_case(state, text, range, case, what);
}

fn nearest_context_is_match_arm(node: &TogiSyntaxNode) -> bool {
  for ancestor in node.ancestors() {
    match ancestor.kind() {
      TogiSyntaxKind::TOGI_MATCH_ARM => return true,
      TogiSyntaxKind::TOGI_LET_STATEMENT
      | TogiSyntaxKind::TOGI_PARAMETER
      | TogiSyntaxKind::TOGI_FOR_STATEMENT
      | TogiSyntaxKind::TOGI_LET_CONDITION
      | TogiSyntaxKind::TOGI_FN_DECLARATION
      | TogiSyntaxKind::TOGI_CLOSURE_EXPRESSION => return false,
      _ => {},
    }
  }
  false
}

fn is_parameter_pattern(node: &TogiSyntaxNode) -> bool {
  for ancestor in node.ancestors() {
    match ancestor.kind() {
      TogiSyntaxKind::TOGI_PARAMETER => return true,
      TogiSyntaxKind::TOGI_LET_STATEMENT
      | TogiSyntaxKind::TOGI_FN_DECLARATION
      | TogiSyntaxKind::TOGI_FOR_STATEMENT
      | TogiSyntaxKind::TOGI_LET_CONDITION => return false,
      _ => {},
    }
  }
  false
}

fn ignored_name(text: &str) -> bool {
  text == "_" || text == "self" || text.starts_with('_')
}

fn is_camel_case(text: &str) -> bool {
  !text.contains('_') && text.chars().next().is_some_and(char::is_lowercase)
}

fn is_pascal_case(text: &str) -> bool {
  !text.contains('_') && text.chars().next().is_some_and(char::is_uppercase)
}

fn split_words(text: &str) -> Vec<String> {
  text
    .split('_')
    .filter(|word| !word.is_empty())
    .map(ToOwned::to_owned)
    .collect()
}

fn lower_first(text: &str) -> String {
  let mut chars = text.chars();
  chars.next().map_or_else(String::new, |first| {
    first.to_lowercase().collect::<String>() + chars.as_str()
  })
}

fn upper_first(text: &str) -> String {
  let mut chars = text.chars();
  chars.next().map_or_else(String::new, |first| {
    first.to_uppercase().collect::<String>() + chars.as_str()
  })
}

fn to_camel_case(text: &str) -> String {
  let mut words = split_words(text).into_iter();
  words.next().map_or_else(
    || lower_first(text),
    |first| {
      let mut out = lower_first(&first);
      for word in words {
        out.push_str(&upper_first(&word));
      }
      out
    },
  )
}

fn to_pascal_case(text: &str) -> String {
  let joined: String = split_words(text)
    .iter()
    .map(|word| upper_first(word))
    .collect();
  if joined.is_empty() {
    text.to_owned()
  } else {
    joined
  }
}

// ---------------------------------------------------------------------------
// sumu/unused-binding and sumu/unnecessary-mut
// ---------------------------------------------------------------------------

struct Binding {
  name: String,
  range: TextRange,
  is_mut: bool,
}

fn pattern_bindings(pattern: &AnyTogiPattern) -> Vec<Binding> {
  let mut bindings = Vec::new();
  for node in pattern.syntax().descendants() {
    if node.kind() != TogiSyntaxKind::TOGI_IDENTIFIER_PATTERN {
      continue;
    }
    let Some(id) = TogiIdentifierPattern::cast(node) else {
      continue;
    };
    let Ok(name_node) = id.name() else {
      continue;
    };
    let (name, range) = name_info(&name_node);
    bindings.push(Binding {
      name,
      range,
      is_mut: id.mut_token().is_some(),
    });
  }
  bindings
}

fn enclosing_scope_range(node: &TogiSyntaxNode) -> TextRange {
  for ancestor in node.ancestors() {
    if matches!(
      ancestor.kind(),
      TogiSyntaxKind::TOGI_BLOCK_EXPRESSION
        | TogiSyntaxKind::TOGI_FN_DECLARATION
        | TogiSyntaxKind::TOGI_MODULE
        | TogiSyntaxKind::TOGI_CLOSURE_EXPRESSION
        | TogiSyntaxKind::TOGI_MATCH_ARM
    ) {
      return ancestor.text_range_with_trivia();
    }
  }
  node.text_range_with_trivia()
}

fn check_unused_bindings(root: &TogiSyntaxNode, state: &mut State) {
  for node in root.descendants() {
    if node.kind() != TogiSyntaxKind::TOGI_LET_STATEMENT {
      continue;
    }
    let Some(let_stmt) = TogiLetStatement::cast(node.clone()) else {
      continue;
    };
    let Ok(pattern) = let_stmt.pattern() else {
      continue;
    };
    let let_range = node.text_range_with_trivia();
    let scope = enclosing_scope_range(&node);
    for binding in pattern_bindings(&pattern) {
      if ignored_name(&binding.name) {
        continue;
      }
      // A bare PascalCase pattern name is a variant reference, not a
      // binding (see the naming rule); nested snake_case names from a
      // destructuring still count.
      if binding.name.chars().next().is_some_and(char::is_uppercase) && !binding.name.contains('_')
      {
        continue;
      }
      let after_let = let_range.end();
      let (scope_start, scope_end) = (scope.start(), scope.end());
      let used = state.references.iter().any(|(name, range)| {
        *name == binding.name
          && range.start() >= after_let
          && range.start() >= scope_start
          && range.end() <= scope_end
      });
      if !used {
        state.push(
          LintDiagnostic::new(
            UNUSED_BINDING_CODE,
            Severity::Warning,
            format!("unused binding `{}`", binding.name),
            binding.range,
          )
          .with_hint(format!(
            "remove it, or prefix it with `_` (`_{}`) if it is intentional",
            binding.name
          )),
        );
      }
      if binding.is_mut {
        let reassigned = state.assignments.iter().any(|(name, range)| {
          *name == binding.name
            && range.start() >= after_let
            && range.start() >= scope_start
            && range.end() <= scope_end
        });
        if !reassigned {
          state.push(
            LintDiagnostic::new(
              UNNECESSARY_MUT_CODE,
              Severity::Warning,
              format!(
                "binding `{}` is declared `mut` but never reassigned",
                binding.name
              ),
              binding.range,
            )
            .with_hint("remove `mut`"),
          );
        }
      }
    }
  }
}

// ---------------------------------------------------------------------------
// sumu/unused-import
// ---------------------------------------------------------------------------

fn check_unused_imports(state: &mut State) {
  let imports = state.imports.clone();
  for import in &imports {
    if ignored_name(&import.local_name) {
      continue;
    }
    let used = state
      .references
      .iter()
      .any(|(name, _)| *name == import.local_name);
    if !used {
      state.push(
        LintDiagnostic::new(
          UNUSED_IMPORT_CODE,
          Severity::Warning,
          format!("unused import `{}`", import.local_name),
          import.range,
        )
        .with_hint("remove the import"),
      );
    }
  }
}

// ---------------------------------------------------------------------------
// sumu/architecture
// ---------------------------------------------------------------------------

fn check_architecture(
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

// ---------------------------------------------------------------------------
// Anti-slop rules: no-unwrap, swallowed-error, wildcard-match, empty-test,
// suspicious-op, redundant-closure (all warnings).
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_lines, reason = "one match arm per rule")]
fn check_anti_slop(root: &TogiSyntaxNode, state: &mut State) {
  for node in root.descendants() {
    match node.kind() {
      TogiSyntaxKind::TOGI_CALL_EXPRESSION => check_call_anti_slop(&node, state),
      TogiSyntaxKind::TOGI_FN_DECLARATION => check_empty_test(&node, state),
      TogiSyntaxKind::TOGI_MATCH_EXPRESSION => check_match_anti_slop(&node, state),
      TogiSyntaxKind::TOGI_BINARY_EXPRESSION => check_suspicious_op(&node, state),
      TogiSyntaxKind::TOGI_CLOSURE_EXPRESSION => check_redundant_closure(&node, state),
      _ => {},
    }
  }
}

fn compact_text(node: &TogiSyntaxNode) -> String {
  node
    .to_string()
    .chars()
    .filter(|c| !c.is_whitespace())
    .collect()
}

fn trimmed_text(node: &TogiSyntaxNode) -> String {
  node.to_string().trim().to_owned()
}

/// Follows `( ... )` layers to the wrapped expression node.
fn unwrap_parenthesized(node: &TogiSyntaxNode) -> TogiSyntaxNode {
  let mut current = node.clone();
  while current.kind() == TogiSyntaxKind::TOGI_PARENTHESIZED_EXPRESSION {
    let Some(inner) = current.children().next() else {
      break;
    };
    current = inner;
  }
  current
}

fn is_test_fn(decl: &togi_syntax::TogiFnDeclaration) -> bool {
  decl.attributes().is_some_and(|attributes| {
    (&attributes.items()).into_iter().any(|attribute| {
      attribute
        .name()
        .is_ok_and(|name| name_info(&name).0 == "test")
    })
  })
}

fn enclosing_fn_is_test(node: &TogiSyntaxNode) -> bool {
  for ancestor in node.ancestors() {
    if ancestor.kind() == TogiSyntaxKind::TOGI_FN_DECLARATION {
      return togi_syntax::TogiFnDeclaration::cast(ancestor).is_some_and(|decl| is_test_fn(&decl));
    }
  }
  false
}

/// The last `::`-separated segment of a callee path (`a::panic` -> `panic`).
fn callee_path_name(callee: &togi_syntax::AnyTogiExpression) -> String {
  let syntax = callee.syntax();
  compact_text(syntax)
    .rsplit("::")
    .next()
    .map_or_else(String::new, ToOwned::to_owned)
}

/// Whether the receiver spine of a member call goes through a `.try`
/// (`<expr>.try`, `<expr>.await.try`, `(<expr>.try)`, ...).
fn spine_contains_try(node: &TogiSyntaxNode) -> bool {
  match node.kind() {
    TogiSyntaxKind::TOGI_TRY_EXPRESSION => true,
    TogiSyntaxKind::TOGI_MEMBER_EXPRESSION
    | TogiSyntaxKind::TOGI_CALL_EXPRESSION
    | TogiSyntaxKind::TOGI_PARENTHESIZED_EXPRESSION
    | TogiSyntaxKind::TOGI_PROPAGATE_EXPRESSION
    | TogiSyntaxKind::TOGI_AWAIT_EXPRESSION => node
      .children()
      .next()
      .is_some_and(|child| spine_contains_try(&child)),
    _ => false,
  }
}

fn check_call_anti_slop(node: &TogiSyntaxNode, state: &mut State) {
  let Some(call) = togi_syntax::TogiCallExpression::cast(node.clone()) else {
    return;
  };
  let Ok(callee) = call.callee() else {
    return;
  };
  let callee_syntax = callee.syntax().clone();
  let in_test = enclosing_fn_is_test(node);
  match callee_syntax.kind() {
    TogiSyntaxKind::TOGI_MEMBER_EXPRESSION => {
      let Some(member) = togi_syntax::TogiMemberExpression::cast(callee_syntax) else {
        return;
      };
      let Ok(member_name) = member.member() else {
        return;
      };
      let (name, name_range) = name_info(&member_name);
      if !in_test && (name == "unwrap" || name == "expect") {
        let (message, hint) = if name == "unwrap" {
          (
            "avoid `.unwrap()` outside `#[test]` functions".to_owned(),
            "handle the absent case with `match` or `.unwrapOr(...)`".to_owned(),
          )
        } else {
          (
            "avoid `.expect(...)` outside `#[test]` functions".to_owned(),
            "handle the absent case explicitly instead of panicking".to_owned(),
          )
        };
        state.push(
          LintDiagnostic::new(NO_UNWRAP_CODE, Severity::Warning, message, name_range)
            .with_hint(hint),
        );
      }
      if name == "unwrapOr"
        && let Ok(object) = member.object()
        && spine_contains_try(object.syntax())
      {
        state.push(
          LintDiagnostic::new(
            SWALLOWED_ERROR_CODE,
            Severity::Warning,
            "`.try.unwrapOr(...)` swallows the error and substitutes a fallback",
            node.text_trimmed_range(),
          )
          .with_hint("match on the `Result` or propagate the error instead"),
        );
      }
    },
    TogiSyntaxKind::TOGI_PATH_EXPRESSION if !in_test && callee_path_name(&callee) == "panic" => {
      state.push(
        LintDiagnostic::new(
          NO_UNWRAP_CODE,
          Severity::Warning,
          "avoid `panic(...)` outside `#[test]` functions",
          node.text_trimmed_range(),
        )
        .with_hint("return an error or handle the failure explicitly instead"),
      );
    },
    _ => {},
  }
}

fn check_empty_test(node: &TogiSyntaxNode, state: &mut State) {
  let Some(decl) = togi_syntax::TogiFnDeclaration::cast(node.clone()) else {
    return;
  };
  if !is_test_fn(&decl) {
    return;
  }
  // A `#[test]` function with parameters is a property test (ADR-0032):
  // the harness checks its `Bool` result, so it needs no assertion call.
  let has_parameters = decl
    .parameters()
    .is_ok_and(|parameters| (&parameters.items()).into_iter().count() > 0);
  if has_parameters {
    return;
  }
  let has_assertion = node.descendants().any(|descendant| {
    descendant.kind() == TogiSyntaxKind::TOGI_CALL_EXPRESSION
      && togi_syntax::TogiCallExpression::cast(descendant).is_some_and(|call| {
        call.callee().is_ok_and(|callee| {
          matches!(callee.syntax().kind(), TogiSyntaxKind::TOGI_PATH_EXPRESSION)
            && ["inspect", "assert", "assertEq", "panic"]
              .contains(&callee_path_name(&callee).as_str())
        })
      })
  });
  if has_assertion {
    return;
  }
  let (name, range) = decl.name().map_or_else(
    |_| (String::new(), node.text_trimmed_range()),
    |n| name_info(&n),
  );
  state.push(
    LintDiagnostic::new(
      EMPTY_TEST_CODE,
      Severity::Warning,
      format!("test `{name}` has no `inspect`, `assert`, `assertEq`, or `panic` call"),
      range,
    )
    .with_hint("add an assertion to the test body"),
  );
}

/// What an `Err(...)` pattern binds: nothing (`Err(_)`), or a name.
enum ErrPayload {
  Discarded,
  Named(String),
}

/// `Err(_)` -> `Some(Discarded)`, `Err(name)` -> `Some(Named(name))`.
fn err_payload(pattern_text: &str) -> Option<ErrPayload> {
  let compact: String = pattern_text
    .chars()
    .filter(|c| !c.is_whitespace())
    .collect();
  let inner = compact
    .strip_prefix("Err(")
    .and_then(|rest| rest.strip_suffix(')'))
    .or_else(|| {
      compact
        .rsplit_once("::Err(")
        .and_then(|(_, rest)| rest.strip_suffix(')'))
    })?;
  if inner == "_" {
    Some(ErrPayload::Discarded)
  } else if !inner.is_empty()
    && inner.chars().all(|c| c.is_alphanumeric() || c == '_')
    && inner
      .chars()
      .next()
      .is_some_and(|c| c.is_alphabetic() || c == '_')
  {
    Some(ErrPayload::Named(inner.to_owned()))
  } else {
    None
  }
}

fn body_references_name(body: &TogiSyntaxNode, name: &str) -> bool {
  body
    .descendants()
    .any(|descendant| match descendant.kind() {
      TogiSyntaxKind::TOGI_PATH_EXPRESSION => togi_syntax::TogiPathExpression::cast(descendant)
        .is_some_and(|path| {
          first_path_segment(&path)
            .and_then(|segment| segment.as_togi_name().cloned())
            .is_some_and(|name_node| name_info(&name_node).0 == name)
        }),
      TogiSyntaxKind::TOGI_SHORTHAND_RECORD_FIELD =>
        togi_syntax::TogiShorthandRecordField::cast(descendant).is_some_and(|field| {
          field
            .name()
            .is_ok_and(|name_node| name_info(&name_node).0 == name)
        }),
      _ => false,
    })
}

fn check_match_anti_slop(node: &TogiSyntaxNode, state: &mut State) {
  let Some(match_expr) = togi_syntax::TogiMatchExpression::cast(node.clone()) else {
    return;
  };
  let arms = match_expr.arms();
  let mut patterns: Vec<togi_syntax::AnyTogiPattern> = Vec::new();
  let mut arm_bodies: Vec<(togi_syntax::AnyTogiPattern, TogiSyntaxNode)> = Vec::new();
  for arm_any in &arms {
    let Some(arm) = arm_any.as_togi_match_arm() else {
      continue;
    };
    let Ok(pattern) = arm.pattern() else {
      continue;
    };
    if let Ok(body) = arm.body() {
      arm_bodies.push((pattern.clone(), body.syntax().clone()));
    }
    patterns.push(pattern);
  }

  // sumu/swallowed-error: Err(_) arms, and Err(name) arms that ignore name.
  for (pattern, body) in &arm_bodies {
    let Some(payload) = err_payload(&trimmed_text(pattern.syntax())) else {
      continue;
    };
    let body_text = compact_text(body);
    if body_text.contains("panic(") {
      continue;
    }
    match &payload {
      ErrPayload::Discarded => {
        state.push(
          LintDiagnostic::new(
            SWALLOWED_ERROR_CODE,
            Severity::Warning,
            "error arm `Err(_)` discards the error",
            pattern.syntax().text_trimmed_range(),
          )
          .with_hint("log, return, or otherwise handle the error"),
        );
      },
      ErrPayload::Named(binding) if !body_references_name(body, binding) => {
        state.push(
          LintDiagnostic::new(
            SWALLOWED_ERROR_CODE,
            Severity::Warning,
            format!("error binding `{binding}` is never used in this arm"),
            pattern.syntax().text_trimmed_range(),
          )
          .with_hint("log, return, or otherwise handle the error"),
        );
      },
      ErrPayload::Named(_) => {},
    }
  }

  // sumu/wildcard-match: fire only when sibling arms are variant patterns
  // and no sibling pattern (even nested) is a literal/range pattern, where
  // the wildcard is required for exhaustiveness.
  let wildcard_arms: Vec<&togi_syntax::AnyTogiPattern> = patterns
    .iter()
    .filter(|pattern| pattern.syntax().kind() == TogiSyntaxKind::TOGI_WILDCARD_PATTERN)
    .collect();
  if wildcard_arms.is_empty() {
    return;
  }
  let mut has_literal = false;
  let mut has_variant = false;
  for pattern in &patterns {
    if pattern.syntax().kind() == TogiSyntaxKind::TOGI_WILDCARD_PATTERN {
      continue;
    }
    for descendant in pattern.syntax().descendants() {
      match descendant.kind() {
        TogiSyntaxKind::TOGI_LITERAL_PATTERN | TogiSyntaxKind::TOGI_RANGE_PATTERN => {
          has_literal = true;
        },
        TogiSyntaxKind::TOGI_VARIANT_PATTERN => {
          has_variant = true;
        },
        TogiSyntaxKind::TOGI_IDENTIFIER_PATTERN => {
          if let Some(id) = TogiIdentifierPattern::cast(descendant)
            && let Ok(name_node) = id.name()
          {
            let (text, _) = name_info(&name_node);
            if text.chars().next().is_some_and(char::is_uppercase) {
              has_variant = true;
            }
          }
        },
        _ => {},
      }
    }
  }
  if has_variant && !has_literal {
    for pattern in wildcard_arms {
      state.push(
        LintDiagnostic::new(
          WILDCARD_MATCH_CODE,
          Severity::Warning,
          "wildcard arm `_` may silently absorb new variants",
          pattern.syntax().text_trimmed_range(),
        )
        .with_hint("add explicit arms for each variant so new variants are caught"),
      );
    }
  }
}

fn check_suspicious_op(node: &TogiSyntaxNode, state: &mut State) {
  let Some(binary) = togi_syntax::TogiBinaryExpression::cast(node.clone()) else {
    return;
  };
  let Ok(operator) = binary.operator() else {
    return;
  };
  let operator = operator.text_trimmed();
  if !["==", "!=", "<", "<=", ">", ">=", "&&", "||", "-", "/"].contains(&operator) {
    return;
  }
  let (Ok(left), Ok(right)) = (binary.left(), binary.right()) else {
    return;
  };
  let left_node = unwrap_parenthesized(left.syntax());
  let right_node = unwrap_parenthesized(right.syntax());
  let operand_kinds = [
    TogiSyntaxKind::TOGI_PATH_EXPRESSION,
    TogiSyntaxKind::TOGI_MEMBER_EXPRESSION,
    TogiSyntaxKind::TOGI_INDEX_EXPRESSION,
  ];
  if !operand_kinds.contains(&left_node.kind()) || !operand_kinds.contains(&right_node.kind()) {
    return;
  }
  if compact_text(&left_node) != compact_text(&right_node) {
    return;
  }
  state.push(
    LintDiagnostic::new(
      SUSPICIOUS_OP_CODE,
      Severity::Warning,
      format!(
        "identical operands `{}` on both sides of `{operator}`",
        trimmed_text(&left_node)
      ),
      node.text_trimmed_range(),
    )
    .with_hint("this looks like a copy-paste mistake; check the intended operand"),
  );
}

fn check_redundant_closure(node: &TogiSyntaxNode, state: &mut State) {
  let Some(closure) = togi_syntax::TogiClosureExpression::cast(node.clone()) else {
    return;
  };
  let Ok(parameters) = closure.parameters() else {
    return;
  };
  let parameter_pattern = match &parameters {
    togi_syntax::AnyTogiClosureParameters::TogiParameter(param) => param.pattern().ok(),
    togi_syntax::AnyTogiClosureParameters::TogiParameters(params) => {
      let mut items = (&params.items()).into_iter().filter_map(Result::ok);
      let (first, second) = (items.next(), items.next());
      match (first, second) {
        (Some(param), None) => param.pattern().ok(),
        _ => None,
      }
    },
  };
  let Some(togi_syntax::AnyTogiPattern::TogiIdentifierPattern(identifier)) = parameter_pattern
  else {
    return;
  };
  let Ok(name_node) = identifier.name() else {
    return;
  };
  let (parameter, _) = name_info(&name_node);
  if parameter == "_" {
    return;
  }
  let Ok(togi_syntax::AnyTogiArmBody::AnyTogiExpression(body)) = closure.body() else {
    return;
  };
  let body_node = unwrap_parenthesized(body.syntax());
  let Some(call) = togi_syntax::TogiCallExpression::cast(body_node) else {
    return;
  };
  let Ok(callee) = call.callee() else {
    return;
  };
  if body_references_name(callee.syntax(), &parameter) {
    return;
  }
  let Ok(arguments) = call.arguments() else {
    return;
  };
  let mut items = (&arguments.items()).into_iter().filter_map(Result::ok);
  let (first, second) = (items.next(), items.next());
  let (Some(first), None) = (first, second) else {
    return;
  };
  let Some(argument) = first.as_any_togi_expression() else {
    return;
  };
  let argument_node = unwrap_parenthesized(argument.syntax());
  if argument_node.kind() != TogiSyntaxKind::TOGI_PATH_EXPRESSION
    || compact_text(&argument_node) != parameter
  {
    return;
  }
  let callee_text = trimmed_text(callee.syntax());
  state.push(
    LintDiagnostic::new(
      REDUNDANT_CLOSURE_CODE,
      Severity::Warning,
      format!("redundant closure forwarding `{parameter}` to `{callee_text}`"),
      node.text_trimmed_range(),
    )
    .with_hint(format!("use `{callee_text}` directly")),
  );
}

// ---------------------------------------------------------------------------
// Small syntax helpers
// ---------------------------------------------------------------------------

fn name_info(name: &TogiName) -> (String, TextRange) {
  name.value_token().map_or_else(
    |_| (name.syntax().to_string(), name.range()),
    |token| (token.text_trimmed().to_owned(), token.text_trimmed_range()),
  )
}

/// Decodes a togi / JSON-ish string token (`'...'`, `"..."`, raw forms)
/// to its contents, enough for import specifiers and `reason:` strings.
#[must_use]
pub fn decode_string_token(token: &str) -> String {
  let token = token.trim();
  let token = token.strip_prefix('r').unwrap_or(token);
  let hashes = token.bytes().take_while(|b| *b == b'#').count();
  let token = &token[hashes ..];
  let inner = token
    .strip_prefix('\'')
    .and_then(|rest| rest.strip_suffix('\''))
    .or_else(|| {
      token
        .strip_prefix('"')
        .and_then(|rest| rest.strip_suffix('"'))
    })
    .unwrap_or(token);
  inner
    .replace("\\'", "'")
    .replace("\\\"", "\"")
    .replace("\\n", "\n")
    .replace("\\t", "\t")
    .replace("\\r", "\r")
    .replace("\\\\", "\\")
}

#[cfg(test)]
mod tests {
  use std::path::PathBuf;

  use togi_syntax::FileKind;

  use super::{
    ARCHITECTURE_CODE,
    ArchitectureRule,
    EMPTY_TEST_CODE,
    LintConfig,
    NAMING_CODE,
    NO_UNWRAP_CODE,
    PLACEHOLDER_REASON_CODE,
    REDUNDANT_CLOSURE_CODE,
    SUSPICIOUS_OP_CODE,
    SWALLOWED_ERROR_CODE,
    Severity,
    UNNECESSARY_MUT_CODE,
    UNUSED_BINDING_CODE,
    UNUSED_IMPORT_CODE,
    UNUSED_MUST_USE_CODE,
    WILDCARD_MATCH_CODE,
    architecture_rules_from_package_json,
    lint_file,
    name,
  };

  fn lint(source: &str, path: &str) -> Vec<super::LintDiagnostic> {
    lint_with(source, path, LintConfig::default())
  }

  #[allow(
    clippy::needless_pass_by_value,
    reason = "test helper; call sites pass owned configs"
  )]
  fn lint_with(source: &str, path: &str, config: LintConfig) -> Vec<super::LintDiagnostic> {
    let db = togi_db::Database::default();
    let is_tgx = std::path::Path::new(path)
      .extension()
      .is_some_and(|ext| ext.eq_ignore_ascii_case("tgx"));
    let kind = if is_tgx { FileKind::Tgx } else { FileKind::Tg };
    let file = togi_db::SourceFile::new(&db, path.to_owned(), source.to_owned(), kind);
    let package = togi_db::Package::new(&db, String::new(), vec![file]);
    lint_file(&db, package, file, &config)
  }

  fn codes(diagnostics: &[super::LintDiagnostic]) -> Vec<&'static str> {
    diagnostics.iter().map(|d| d.code).collect()
  }

  fn domain_rule() -> ArchitectureRule {
    ArchitectureRule::new(
      "src/domain/**",
      vec!["react".to_owned(), "src/ui/**".to_owned()],
      vec!["Js".to_owned(), "Async".to_owned()],
    )
  }

  #[test]
  fn name_is_stable() {
    assert_eq!(name(), "sumu_lint");
  }

  #[test]
  fn clean_code_has_no_diagnostics() {
    let source = "fn doubleValue(x: Int) -> Int = x * 2\n\
                  fn useIt() {\n  let total = doubleValue(2)\n  total\n}\n";
    assert!(
      lint(source, "main.tg").is_empty(),
      "{:?}",
      lint(source, "main.tg")
    );
  }

  #[test]
  fn naming_flags_snake_case_function_and_pascal_local() {
    let source = "fn bad_name(Bad_Param, okParam) {\n  let MyValue = okParam\n  MyValue\n}\n";
    let diags = lint(source, "main.tg");
    assert!(
      codes(&diags).iter().all(|code| *code == NAMING_CODE),
      "{diags:?}"
    );
    assert_eq!(diags.len(), 3, "{diags:?}");
    assert!(diags[0].message.contains("`bad_name`"), "{diags:?}");
    assert!(
      diags[0]
        .hint
        .as_deref()
        .is_some_and(|h| h.contains("badName")),
      "{diags:?}"
    );
  }

  #[test]
  fn naming_flags_camel_types_and_variants() {
    let source = "struct user_profile { name: String }\n\
                  enum shape { circle, Empty }\n\
                  type user_id = Int\n\
                  effect logger { fn log(message: String) }\n";
    let diags = lint(source, "main.tg");
    assert_eq!(diags.len(), 5, "{diags:?}");
    assert!(diags.iter().all(|d| d.code == NAMING_CODE), "{diags:?}");
  }

  #[test]
  fn naming_ignores_underscore_prefixed_and_self() {
    let source =
      "fn _helper(_unused_param) {\n  let _discarded = 1\n  let _ = 2\n  _unused_param\n}\n";
    let diags = lint(source, "main.tg");
    assert!(diags.iter().all(|d| d.code != NAMING_CODE), "{diags:?}");
  }

  #[test]
  fn naming_accepts_pascal_component_and_rejects_snake_tag() {
    let good = "fn Card() = <div />\nfn page() = <Card />\n";
    assert!(
      lint(good, "page.tgx").is_empty(),
      "{:?}",
      lint(good, "page.tgx")
    );
    let bad = "fn page() = <my_card />\nfn other() = <My_card />\n";
    let diags = lint(bad, "page.tgx");
    // Only the PascalCase-intended component tag is checked; the
    // lowercase dashed/underscore intrinsic tag is left alone.
    assert_eq!(
      diags
        .iter()
        .filter(|d| d.message.contains("My_card"))
        .count(),
      1,
      "{diags:?}"
    );
  }

  #[test]
  fn unused_binding_warns_and_underscore_is_silent() {
    let source = "fn f() {\n  let unusedValue = 1\n  let _alsoUnused = 2\n  let usedValue = 3\n  usedValue\n}\n";
    let diags = lint(source, "main.tg");
    assert_eq!(codes(&diags), vec![UNUSED_BINDING_CODE], "{diags:?}");
    assert!(diags[0].message.contains("unusedValue"), "{diags:?}");
    assert_eq!(diags[0].severity, Severity::Warning);
  }

  #[test]
  fn unused_import_warns_for_value_type_and_namespace() {
    let source = "import { clamp, usedHelper } from './math.tg'\n\
                  import DefaultThing from './thing.tg'\n\
                  import * as NS from './ns.tg'\n\
                  import { MyType } from './types.tg'\n\
                  fn f(x: MyType) = usedHelper(x)\n";
    let diags = lint(source, "main.tg");
    let names: Vec<String> = diags
      .iter()
      .filter(|d| d.code == UNUSED_IMPORT_CODE)
      .map(|d| d.message.clone())
      .collect();
    assert_eq!(names.len(), 3, "{diags:?}");
    assert!(names.iter().any(|m| m.contains("clamp")), "{names:?}");
    assert!(
      names.iter().any(|m| m.contains("DefaultThing")),
      "{names:?}"
    );
    assert!(names.iter().any(|m| m.contains("NS")), "{names:?}");
    assert!(!names.iter().any(|m| m.contains("MyType")), "{names:?}");
    assert!(!names.iter().any(|m| m.contains("usedHelper")), "{names:?}");
  }

  #[test]
  fn used_import_via_jsx_component_is_not_flagged() {
    let source = "import { Card } from './card.tgx'\nfn page() = <Card />\n";
    assert!(
      lint(source, "page.tgx").is_empty(),
      "{:?}",
      lint(source, "page.tgx")
    );
  }

  #[test]
  fn unnecessary_mut_warns_only_when_never_reassigned() {
    let source =
      "fn f() {\n  let mut total = 0\n  let mut count = 1\n  count = count + total\n  count\n}\n";
    let diags = lint(source, "main.tg");
    assert_eq!(codes(&diags), vec![UNNECESSARY_MUT_CODE], "{diags:?}");
    assert!(diags[0].message.contains("`total`"), "{diags:?}");
  }

  #[test]
  fn allow_with_reason_suppresses_warning_rule() {
    let source = "#[allow(sumu/naming, reason: 'legacy JS API')]\n\
                  fn bad_name() = 1\n";
    assert!(
      lint(source, "main.tg").is_empty(),
      "{:?}",
      lint(source, "main.tg")
    );
  }

  #[test]
  fn allow_without_reason_does_not_suppress_and_says_so() {
    let source = "#[allow(sumu/naming)]\nfn bad_name() = 1\n";
    let diags = lint(source, "main.tg");
    assert_eq!(codes(&diags), vec![NAMING_CODE], "{diags:?}");
    assert!(
      diags[0]
        .hint
        .as_deref()
        .is_some_and(|h| h.contains("reason:")),
      "{diags:?}"
    );
  }

  #[test]
  fn allow_with_empty_reason_does_not_suppress() {
    let source = "#[allow(naming, reason: '')]\nfn bad_name() = 1\n";
    assert_eq!(codes(&lint(source, "main.tg")), vec![NAMING_CODE]);
  }

  #[test]
  fn architecture_denies_imports_and_effects_as_errors() {
    let source = "import React from 'react'\n\
                  import { Panel } from '../ui/panel.tg'\n\
                  fn fetchData() -> String with Async + Js = [React, Panel]\n";
    let config = LintConfig {
      architecture_rules: vec![domain_rule()],
    };
    let diags = lint_with(source, "src/domain/main.tg", config);
    assert_eq!(diags.len(), 4, "{diags:?}");
    assert!(
      diags.iter().all(|d| d.code == ARCHITECTURE_CODE),
      "{diags:?}"
    );
    assert!(
      diags.iter().all(|d| d.severity == Severity::Error),
      "{diags:?}"
    );
  }

  #[test]
  fn architecture_ignores_files_outside_the_glob() {
    let source = "import React from 'react'\nfn fetchData() = React\n";
    let config = LintConfig {
      architecture_rules: vec![domain_rule()],
    };
    assert_eq!(lint_with(source, "src/ui/main.tg", config), Vec::new());
  }

  #[test]
  fn architecture_suppression_needs_a_reason() {
    let with_reason = "#[allow(sumu/architecture, reason: 'brief exception')]\n\
                       fn fetchData() -> String with Js = 'x'\n";
    let config = LintConfig {
      architecture_rules: vec![domain_rule()],
    };
    assert!(
      lint_with(with_reason, "src/domain/main.tg", config).is_empty(),
      "{:?}",
      lint_with(with_reason, "src/domain/main.tg", LintConfig {
        architecture_rules: vec![domain_rule()]
      })
    );

    let without = "#[allow(sumu/architecture)]\nfn fetchData() -> String with Js = 'x'\n";
    let config = LintConfig {
      architecture_rules: vec![domain_rule()],
    };
    let diags = lint_with(without, "src/domain/main.tg", config);
    assert_eq!(codes(&diags), vec![ARCHITECTURE_CODE], "{diags:?}");
  }

  #[test]
  fn package_json_rules_parse_list_and_object_forms() {
    let list = r#"{"name":"x","togi":{"rules":[{"files":"src/domain/**","denyImports":["react","src/ui/**"],"denyEffects":["Js","Async"]}]}}"#;
    let rules = architecture_rules_from_package_json(list);
    assert_eq!(rules, vec![domain_rule()]);

    let object = r#"{"togi":{"rules":{"files":"src/domain/**","denyImports":["react"],"denyEffects":["Js"]}}}"#;
    let rules = architecture_rules_from_package_json(object);
    assert_eq!(rules.len(), 1, "{rules:?}");
    assert_eq!(rules[0].files, "src/domain/**");
    assert_eq!(rules[0].deny_imports, vec!["react".to_owned()]);

    assert_eq!(
      architecture_rules_from_package_json(r#"{"name":"x"}"#),
      Vec::new()
    );
    assert_eq!(architecture_rules_from_package_json("not json"), Vec::new());
  }

  #[test]
  fn architecture_rules_are_found_from_nearest_package_json_on_disk() {
    let dir: PathBuf =
      std::env::temp_dir().join(format!("sumu-lint-pkgjson-{}", std::process::id()));
    let domain = dir.join("src/domain");
    std::fs::create_dir_all(&domain).expect("create domain dir");
    std::fs::write(
      dir.join("package.json"),
      r#"{"togi":{"rules":[{"files":"src/domain/**","denyImports":["react"],"denyEffects":[]}]}}"#,
    )
    .expect("write package.json");
    let root_arg = dir.to_string_lossy().into_owned();
    let db = togi_db::Database::default();
    let source = "import React from 'react'\nfn f() = React\n";
    let file = togi_db::SourceFile::new(
      &db,
      "src/domain/main.tg".to_owned(),
      source.to_owned(),
      FileKind::Tg,
    );
    let package = togi_db::Package::new(&db, root_arg, vec![file]);
    let diags = lint_file(&db, package, file, &LintConfig::default());
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(codes(&diags), vec![ARCHITECTURE_CODE], "{diags:?}");
  }

  fn count_code(diagnostics: &[super::LintDiagnostic], code: &str) -> usize {
    diagnostics.iter().filter(|d| d.code == code).count()
  }

  #[test]
  fn no_unwrap_flags_unwrap_expect_and_panic_outside_tests() {
    let source = "fn a(opt: Option<Int>) -> Int = opt.unwrap()\n\
                  fn b(opt: Option<Int>) -> Int = opt.expect('need a value')\n\
                  fn c() = panic('boom')\n";
    let diags = lint(source, "main.tg");
    assert_eq!(count_code(&diags, NO_UNWRAP_CODE), 3, "{diags:?}");
  }

  #[test]
  fn no_unwrap_allows_test_fns_and_unwrap_or() {
    let in_test = "#[test]\nfn t(opt: Option<Int>) {\n  inspect(opt.unwrap(), '1')\n}\n";
    assert_eq!(count_code(&lint(in_test, "main.tg"), NO_UNWRAP_CODE), 0);
    let fallback = "fn f(opt: Option<Int>) -> Int = opt.unwrapOr(0)\n";
    assert_eq!(count_code(&lint(fallback, "main.tg"), NO_UNWRAP_CODE), 0);
  }

  #[test]
  fn no_unwrap_allow_with_reason_suppresses() {
    let source = "#[allow(sumu/no-unwrap, reason: 'fixture')]\n\
                  fn f(opt: Option<Int>) -> Int = opt.unwrap()\n";
    assert!(
      lint(source, "main.tg").is_empty(),
      "{:?}",
      lint(source, "main.tg")
    );
  }

  #[test]
  fn swallowed_error_flags_try_unwrap_or_and_discarded_err() {
    let try_source = "fn f() = JSON.parse('{}').try.unwrapOr(0)\n";
    assert_eq!(
      count_code(&lint(try_source, "main.tg"), SWALLOWED_ERROR_CODE),
      1
    );
    let err_source = "fn f(result: Result<Int, String>) -> Int = match result {\n\
                      Ok(value) => value\n  Err(_) => 0\n}\n";
    assert_eq!(
      count_code(&lint(err_source, "main.tg"), SWALLOWED_ERROR_CODE),
      1
    );
    let unused_binding = "fn f(result: Result<Int, String>) -> Int = match result {\n\
                          Ok(value) => value\n  Err(error) => 0\n}\n";
    assert_eq!(
      count_code(&lint(unused_binding, "main.tg"), SWALLOWED_ERROR_CODE),
      1
    );
  }

  #[test]
  fn swallowed_error_allows_handled_try_and_used_err_binding() {
    let try_source = "fn f() = JSON.parse('{}').try\n";
    assert_eq!(
      count_code(&lint(try_source, "main.tg"), SWALLOWED_ERROR_CODE),
      0
    );
    let err_source = "fn f(result: Result<Int, String>) -> Int = match result {\n\
                      Ok(value) => value\n  Err(error) => error.length\n}\n";
    assert_eq!(
      count_code(&lint(err_source, "main.tg"), SWALLOWED_ERROR_CODE),
      0
    );
    let no_try = "fn f(opt: Option<Int>) -> Int = opt.unwrapOr(0)\n";
    assert_eq!(
      count_code(&lint(no_try, "main.tg"), SWALLOWED_ERROR_CODE),
      0
    );
  }

  #[test]
  fn swallowed_error_allow_with_reason_suppresses() {
    let source = "#[allow(sumu/swallowed-error, reason: 'fixture')]\n\
                  fn f() = JSON.parse('{}').try.unwrapOr(0)\n";
    assert!(
      lint(source, "main.tg").is_empty(),
      "{:?}",
      lint(source, "main.tg")
    );
  }

  #[test]
  fn wildcard_match_flags_wildcard_over_variant_arms() {
    let source = "fn f(shape) = match shape {\n\
                  Circle(radius) => radius\n  Rect { width, height } => width\n  _ => 0\n}\n";
    assert_eq!(count_code(&lint(source, "main.tg"), WILDCARD_MATCH_CODE), 1);
  }

  #[test]
  fn wildcard_match_skips_literal_and_range_matches() {
    let source = "fn f(x) = match x {\n  0 => 'zero'\n  1..3 => 'small'\n  _ => 'other'\n}\n";
    assert_eq!(count_code(&lint(source, "main.tg"), WILDCARD_MATCH_CODE), 0);
    let wrapped = "fn f(opt) = match opt {\n  Some(1) => 1\n  _ => 0\n}\n";
    assert_eq!(
      count_code(&lint(wrapped, "main.tg"), WILDCARD_MATCH_CODE),
      0
    );
  }

  #[test]
  fn wildcard_match_allow_with_reason_suppresses() {
    let source = "#[allow('sumu/wildcard-match', reason: 'fixture')]\n\
                  fn f(shape) = match shape {\n  Circle(radius) => radius\n  _ => 0\n}\n";
    assert_eq!(count_code(&lint(source, "main.tg"), WILDCARD_MATCH_CODE), 0);
  }

  #[test]
  fn empty_test_flags_tests_without_an_assertion_call() {
    let source = "#[test]\nfn nothingChecked() {\n}\n";
    assert_eq!(count_code(&lint(source, "main.tg"), EMPTY_TEST_CODE), 1);
  }

  #[test]
  fn empty_test_allows_assertions_and_property_tests() {
    let asserted = "#[test]\nfn checked() {\n  inspect(1, '1')\n}\n";
    assert_eq!(count_code(&lint(asserted, "main.tg"), EMPTY_TEST_CODE), 0);
    let panicking = "#[test]\nfn loud() {\n  panic('nope')\n}\n";
    assert_eq!(count_code(&lint(panicking, "main.tg"), EMPTY_TEST_CODE), 0);
    let property = "#[test]\nfn positive(x: Int) -> Bool = x > 0\n";
    assert_eq!(count_code(&lint(property, "main.tg"), EMPTY_TEST_CODE), 0);
  }

  #[test]
  fn empty_test_allow_with_reason_suppresses() {
    let source = "#[allow(sumu/empty-test, reason: 'fixture')]\n\
                  #[test]\nfn nothingChecked() {\n}\n";
    assert_eq!(count_code(&lint(source, "main.tg"), EMPTY_TEST_CODE), 0);
  }

  #[test]
  fn suspicious_op_flags_identical_operands() {
    let source = "fn f(a) = a.x == a.x\nfn g(flag: Bool) = flag && flag\nfn h(x: Int) = x - x\n";
    assert_eq!(count_code(&lint(source, "main.tg"), SUSPICIOUS_OP_CODE), 3);
  }

  #[test]
  fn suspicious_op_allows_different_operands_and_literals() {
    let source = "fn f(a) = a.x == a.y\nfn g() = 1 - 1\nfn h(x: Int) = x - 1\n";
    assert_eq!(count_code(&lint(source, "main.tg"), SUSPICIOUS_OP_CODE), 0);
  }

  #[test]
  fn suspicious_op_allow_with_reason_suppresses() {
    let source = "#[allow(sumu/suspicious-op, reason: 'fixture')]\n\
                  fn f(a) = a.x == a.x\n";
    assert_eq!(count_code(&lint(source, "main.tg"), SUSPICIOUS_OP_CODE), 0);
  }

  #[test]
  fn redundant_closure_flags_forwarding_closures() {
    let source = "fn f() {\n  let mapped = items.map(item => formatValue(item))\n  mapped\n}\n";
    assert_eq!(
      count_code(&lint(source, "main.tg"), REDUNDANT_CLOSURE_CODE),
      1
    );
  }

  #[test]
  fn redundant_closure_allows_transforming_or_self_using_closures() {
    let transformed =
      "fn f() {\n  let mapped = items.map(item => formatValue(item.length))\n  mapped\n}\n";
    assert_eq!(
      count_code(&lint(transformed, "main.tg"), REDUNDANT_CLOSURE_CODE),
      0
    );
    let self_using = "fn f() = items.map(item => item.format())\n";
    assert_eq!(
      count_code(&lint(self_using, "main.tg"), REDUNDANT_CLOSURE_CODE),
      0
    );
  }

  #[test]
  fn unused_must_use_flags_discarded_try_and_constructors() {
    let try_source = "fn f() {\n  loadValue().try\n  1\n}\n";
    assert_eq!(
      count_code(&lint(try_source, "main.tg"), UNUSED_MUST_USE_CODE),
      1,
      "{:?}",
      lint(try_source, "main.tg")
    );
    let ok_source = "fn f() {\n  Ok(1)\n  1\n}\n";
    assert_eq!(
      count_code(&lint(ok_source, "main.tg"), UNUSED_MUST_USE_CODE),
      1
    );
    let err_source = "fn f() {\n  Err('bad')\n  1\n}\n";
    assert_eq!(
      count_code(&lint(err_source, "main.tg"), UNUSED_MUST_USE_CODE),
      1
    );
    let some_source = "fn f() {\n  Some(1)\n  1\n}\n";
    assert_eq!(
      count_code(&lint(some_source, "main.tg"), UNUSED_MUST_USE_CODE),
      1
    );
  }

  #[test]
  fn unused_must_use_allows_used_and_tail_results() {
    let assigned = "fn f() {\n  let result = loadValue().try\n  result\n}\n";
    assert_eq!(
      count_code(&lint(assigned, "main.tg"), UNUSED_MUST_USE_CODE),
      0
    );
    let tail_try = "fn f() = loadValue().try\n";
    assert_eq!(
      count_code(&lint(tail_try, "main.tg"), UNUSED_MUST_USE_CODE),
      0
    );
    let tail_block = "fn f() {\n  loadValue().try\n}\n";
    assert_eq!(
      count_code(&lint(tail_block, "main.tg"), UNUSED_MUST_USE_CODE),
      0
    );
    let returned = "fn f() {\n  return Ok(1)\n}\n";
    assert_eq!(
      count_code(&lint(returned, "main.tg"), UNUSED_MUST_USE_CODE),
      0
    );
    let matched = "fn f() {\n  match loadValue().try {\n    Ok(v) => v\n    Err(_) => 0\n  }\n}\n";
    assert_eq!(
      count_code(&lint(matched, "main.tg"), UNUSED_MUST_USE_CODE),
      0
    );
  }

  #[test]
  fn unused_must_use_allow_with_reason_suppresses() {
    let source = "#[allow(sumu/unused-must-use, reason: 'side effect only')]\n\
                  fn f() {\n  loadValue().try\n  1\n}\n";
    assert_eq!(
      count_code(&lint(source, "main.tg"), UNUSED_MUST_USE_CODE),
      0
    );
  }

  #[test]
  fn placeholder_reason_is_reported_and_does_not_suppress() {
    for reason in ["TODO", "todo", "fixme", "...", "none", "n/a", " N/A "] {
      let source = format!("#[allow(sumu/naming, reason: '{reason}')]\nfn bad_name() = 1\n");
      let diags = lint(&source, "main.tg");
      assert_eq!(
        count_code(&diags, PLACEHOLDER_REASON_CODE),
        1,
        "reason {reason:?}: {diags:?}"
      );
      assert_eq!(
        count_code(&diags, NAMING_CODE),
        1,
        "reason {reason:?} must not suppress: {diags:?}"
      );
      assert_eq!(diags.len(), 2, "reason {reason:?}: {diags:?}");
    }
    let concrete = "#[allow(sumu/naming, reason: 'legacy JS API')]\nfn bad_name() = 1\n";
    assert_eq!(
      count_code(&lint(concrete, "main.tg"), PLACEHOLDER_REASON_CODE),
      0
    );
    assert_eq!(lint(concrete, "main.tg"), Vec::new());
  }

  #[test]
  fn redundant_closure_allow_with_reason_suppresses() {
    let source = "#[allow(sumu/redundant-closure, reason: 'fixture')]\n\
                  fn f() = items.map(item => formatValue(item))\n";
    assert_eq!(
      count_code(&lint(source, "main.tg"), REDUNDANT_CLOSURE_CODE),
      0
    );
  }
}
