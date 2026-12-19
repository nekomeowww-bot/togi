//! Codemods and migrations for `.tg` / `.tgx` sources (sumu).
//!
//! A lossless-CST structural codemod engine over `togi_syntax`: every
//! migration parses the source, collects text edits anchored to CST
//! token/node ranges (trivia, comments and string contents are never
//! touched unless a migration explicitly rewrites that token), and
//! splices the edits back into the original source. Text outside an
//! edit range is preserved byte for byte.

/// Re-exported for migration callers.
pub use togi_syntax::FileKind as MigrationFileKind;
use togi_syntax::{
  AstNode as _,
  FileKind,
  TogiSyntaxElement,
  TogiSyntaxKind,
  TogiSyntaxNode,
  TogiSyntaxToken,
};

/// Crate name.
pub const NAME: &str = "sumu_migrate";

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

/// Options for migrations that take parameters (rename).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MigrationOptions {
  /// For `rename-ident`: the identifier to rename.
  pub from: Option<String>,
  /// For `rename-ident`: the replacement identifier.
  pub to: Option<String>,
}

/// The outcome of applying a migration to one source text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MigrationResult {
  /// Whether the output differs from the input.
  pub changed: bool,
  /// The migrated source (equal to the input when nothing changed).
  pub output: String,
  /// The number of text edits applied.
  pub edits: usize,
}

/// A built-in migration descriptor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Migration {
  /// The migration name (`sumu migrate <name>`).
  pub name: &'static str,
  /// One-line description for `sumu migrate --list` / `--help`.
  pub description: &'static str,
}

impl Migration {
  /// Applies this migration with default options.
  #[must_use]
  pub fn apply(&self, source: &str, kind: FileKind) -> MigrationResult {
    self.apply_with_options(source, kind, &MigrationOptions::default())
  }

  /// Applies this migration with explicit options.
  #[must_use]
  pub fn apply_with_options(
    &self,
    source: &str,
    kind: FileKind,
    options: &MigrationOptions,
  ) -> MigrationResult {
    let edits = match self.name {
      "double-quotes-to-single" => double_quotes_edits(source, kind),
      "rename-ident" => rename_edits(source, kind, options),
      "remove-redundant-closure" => redundant_closure_edits(source, kind),
      _ => Vec::new(),
    };
    finish(source, edits)
  }
}

/// The built-in migrations, in `--list` order.
pub const MIGRATIONS: &[Migration] = &[
  Migration {
    name: "double-quotes-to-single",
    description: "rewrite double-quoted string literals to single-quoted togi strings",
  },
  Migration {
    name: "rename-ident",
    description: "rename an identifier (requires --from <old> --to <new>; alias: rename)",
  },
  Migration {
    name: "remove-redundant-closure",
    description: "rewrite redundant forwarding closures `x => f(x)` to `f`",
  },
];

/// The available built-in migrations.
#[must_use]
pub fn available_migrations() -> Vec<Migration> {
  MIGRATIONS.to_vec()
}

/// Finds a built-in migration by name (`rename` aliases `rename-ident`).
#[must_use]
pub fn migration_by_name(name: &str) -> Option<Migration> {
  let canonical = if name == "rename" {
    "rename-ident"
  } else {
    name
  };
  MIGRATIONS.iter().copied().find(|m| m.name == canonical)
}

/// Applies the named migration with default options; `None` if unknown.
#[must_use]
pub fn apply_migration(name: &str, source: &str, kind: FileKind) -> Option<MigrationResult> {
  migration_by_name(name).map(|m| m.apply(source, kind))
}

/// Applies the named migration with explicit options; `None` if unknown.
#[must_use]
pub fn apply_migration_with_options(
  name: &str,
  source: &str,
  kind: FileKind,
  options: &MigrationOptions,
) -> Option<MigrationResult> {
  migration_by_name(name).map(|m| m.apply_with_options(source, kind, options))
}

// ---------------------------------------------------------------------------
// Edit plumbing
// ---------------------------------------------------------------------------

/// One replacement of `source[start..end]` (byte offsets, trimmed ranges).
struct Edit {
  start: usize,
  end: usize,
  replacement: String,
}

fn finish(source: &str, mut edits: Vec<Edit>) -> MigrationResult {
  edits.sort_by_key(|e| (e.start, e.end));
  let mut output = String::with_capacity(source.len());
  let mut cursor = 0usize;
  let mut applied = 0usize;
  for edit in edits {
    if edit.start < cursor || edit.end > source.len() {
      continue; // overlapping edit (e.g. nested closures): keep the first
    }
    output.push_str(&source[cursor .. edit.start]);
    output.push_str(&edit.replacement);
    cursor = edit.end;
    applied += 1;
  }
  output.push_str(&source[cursor ..]);
  let changed = applied > 0 && output != source;
  MigrationResult {
    changed,
    output: if changed { output } else { source.to_owned() },
    edits: applied,
  }
}

fn collect_tokens(node: &TogiSyntaxNode, out: &mut Vec<TogiSyntaxToken>) {
  for element in node.children_with_tokens() {
    match element {
      TogiSyntaxElement::Token(token) => out.push(token),
      TogiSyntaxElement::Node(child) => collect_tokens(&child, out),
    }
  }
}

fn all_tokens(root: &TogiSyntaxNode) -> Vec<TogiSyntaxToken> {
  let mut out = Vec::new();
  collect_tokens(root, &mut out);
  out
}

fn token_edit(token: &TogiSyntaxToken, replacement: String) -> Edit {
  let range = token.text_trimmed_range();
  Edit {
    start: u32::from(range.start()) as usize,
    end: u32::from(range.end()) as usize,
    replacement,
  }
}

// ---------------------------------------------------------------------------
// double-quotes-to-single
// ---------------------------------------------------------------------------

fn double_quotes_edits(source: &str, kind: FileKind) -> Vec<Edit> {
  let parsed = togi_syntax::parse(source, kind);
  let mut edits = Vec::new();
  for token in all_tokens(&parsed.syntax()) {
    if token.kind() != TogiSyntaxKind::TOGI_STRING_LITERAL {
      continue;
    }
    let text = token.text_trimmed();
    if text.len() >= 2
      && text.starts_with('"')
      && text.ends_with('"')
      && let Some(converted) = double_to_single(text)
    {
      edits.push(token_edit(&token, converted));
    }
  }
  edits
}

/// Converts one double-quoted literal (quotes included) to the single-quoted
/// togi form, escaping `'` and `{` (an interpolation opener there) and
/// unescaping `\"`.
fn double_to_single(text: &str) -> Option<String> {
  let inner = text.strip_prefix('"')?.strip_suffix('"')?;
  let mut out = String::with_capacity(text.len() + 2);
  out.push('\'');
  let mut chars = inner.chars();
  while let Some(ch) = chars.next() {
    match ch {
      '\\' => match chars.next() {
        Some('"') => out.push('"'),
        Some(other) => {
          out.push('\\');
          out.push(other);
        },
        None => out.push('\\'),
      },
      '\'' => out.push_str("\\'"),
      '{' => out.push_str("\\{"),
      other => out.push(other),
    }
  }
  out.push('\'');
  Some(out)
}

// ---------------------------------------------------------------------------
// rename-ident
// ---------------------------------------------------------------------------

fn rename_edits(source: &str, kind: FileKind, options: &MigrationOptions) -> Vec<Edit> {
  let (Some(from), Some(to)) = (&options.from, &options.to) else {
    return Vec::new();
  };
  if from.is_empty() || to.is_empty() || from == to {
    return Vec::new();
  }
  let parsed = togi_syntax::parse(source, kind);
  let mut edits = Vec::new();
  for token in all_tokens(&parsed.syntax()) {
    if matches!(
      token.kind(),
      TogiSyntaxKind::IDENT | TogiSyntaxKind::JSX_IDENT
    ) && token.text_trimmed() == from.as_str()
    {
      edits.push(token_edit(&token, to.clone()));
    }
  }
  edits
}

// ---------------------------------------------------------------------------
// remove-redundant-closure
// ---------------------------------------------------------------------------

fn redundant_closure_edits(source: &str, kind: FileKind) -> Vec<Edit> {
  let parsed = togi_syntax::parse(source, kind);
  let root = parsed.syntax();
  let mut edits = Vec::new();
  for node in root.descendants() {
    if node.kind() != TogiSyntaxKind::TOGI_CLOSURE_EXPRESSION {
      continue;
    }
    if let Some((range, callee_text)) = redundant_closure_replacement(&node) {
      edits.push(Edit {
        start: u32::from(range.start()) as usize,
        end: u32::from(range.end()) as usize,
        replacement: callee_text,
      });
    }
  }
  edits
}

/// If `node` is a closure `x => f(x)` (single identifier parameter used
/// exactly once as the sole call argument, callee not mentioning `x`),
/// returns the closure's trimmed range and the callee text.
fn redundant_closure_replacement(
  node: &TogiSyntaxNode,
) -> Option<(togi_syntax::TextRange, String)> {
  let closure = togi_syntax::TogiClosureExpression::cast(node.clone())?;
  let parameters = closure.parameters().ok()?;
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
    return None;
  };
  let Ok(name_node) = identifier.name() else {
    return None;
  };
  let parameter = name_node.value_token().map_or_else(
    |_| name_node.syntax().to_string().trim().to_owned(),
    |token| token.text_trimmed().to_owned(),
  );
  if parameter == "_" || parameter.is_empty() {
    return None;
  }
  let Ok(togi_syntax::AnyTogiArmBody::AnyTogiExpression(body)) = closure.body() else {
    return None;
  };
  let body_node = unwrap_parenthesized(body.syntax());
  let call = togi_syntax::TogiCallExpression::cast(body_node)?;
  let callee = call.callee().ok()?;
  // The callee must not reference the parameter (e.g. `x => x.f(x)`).
  if all_tokens(callee.syntax())
    .iter()
    .any(|t| t.kind() == TogiSyntaxKind::IDENT && t.text_trimmed() == parameter.as_str())
  {
    return None;
  }
  let arguments = call.arguments().ok()?;
  let mut items = (&arguments.items()).into_iter().filter_map(Result::ok);
  let (first, second) = (items.next(), items.next());
  let (Some(first), None) = (first, second) else {
    return None;
  };
  let argument = first.as_any_togi_expression()?;
  let argument_node = unwrap_parenthesized(argument.syntax());
  if argument_node.kind() != TogiSyntaxKind::TOGI_PATH_EXPRESSION
    || compact_text(&argument_node) != parameter
  {
    return None;
  }
  let callee_text: String = callee
    .syntax()
    .to_string()
    .split_whitespace()
    .collect::<Vec<_>>()
    .join(" ");
  if callee_text.is_empty() || callee_text.contains("//") || callee_text.contains("/*") {
    return None;
  }
  Some((node.text_trimmed_range(), callee_text))
}

fn compact_text(node: &TogiSyntaxNode) -> String {
  node
    .to_string()
    .chars()
    .filter(|c| !c.is_whitespace())
    .collect()
}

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

#[cfg(test)]
mod tests {
  use super::{
    FileKind,
    MigrationOptions,
    apply_migration,
    apply_migration_with_options,
    available_migrations,
    name,
  };

  fn opts(from: &str, to: &str) -> MigrationOptions {
    MigrationOptions {
      from: Some(from.to_owned()),
      to: Some(to.to_owned()),
    }
  }

  #[test]
  fn name_is_stable() {
    assert_eq!(name(), "sumu_migrate");
  }

  #[test]
  fn lists_built_in_migrations() {
    let names: Vec<&str> = available_migrations().iter().map(|m| m.name).collect();
    assert_eq!(names, [
      "double-quotes-to-single",
      "rename-ident",
      "remove-redundant-closure"
    ]);
  }

  #[test]
  fn double_quotes_become_single_quotes() {
    let source = "fn f() -> String = \"hello\"\n";
    let result =
      apply_migration("double-quotes-to-single", source, FileKind::Tg).expect("known migration");
    assert!(result.changed);
    assert_eq!(result.edits, 1);
    assert_eq!(result.output, "fn f() -> String = 'hello'\n");

    // Escapes: `\"` unescapes, a bare `'` escapes, `{` escapes.
    let source = "fn f() -> String = \"it's \\\"x\\\" {y}\"\n";
    let result =
      apply_migration("double-quotes-to-single", source, FileKind::Tg).expect("known migration");
    assert_eq!(result.output, "fn f() -> String = 'it\\'s \"x\" \\{y}'\n");

    // Already single-quoted: no change.
    let result = apply_migration("double-quotes-to-single", "let s = 'x'\n", FileKind::Tg)
      .expect("known migration");
    assert!(!result.changed);
    assert_eq!(result.edits, 0);
  }

  #[test]
  fn rename_touches_identifiers_not_comments_or_strings() {
    let source = "// oldName in a comment\n\
                  fn oldName() = 'oldName'\n\
                  fn useIt() = oldName()\n";
    let result = apply_migration_with_options(
      "rename-ident",
      source,
      FileKind::Tg,
      &opts("oldName", "newName"),
    )
    .expect("known migration");
    assert!(result.changed);
    assert_eq!(result.edits, 2);
    assert_eq!(
      result.output,
      "// oldName in a comment\nfn newName() = 'oldName'\nfn useIt() = newName()\n"
    );

    // The `rename` alias resolves, and a missing option is a no-op.
    let alias =
      apply_migration_with_options("rename", source, FileKind::Tg, &opts("oldName", "newName"))
        .expect("alias resolves");
    assert_eq!(alias.output, result.output);
    let noop = apply_migration("rename-ident", source, FileKind::Tg).expect("known migration");
    assert!(!noop.changed);
  }

  #[test]
  fn redundant_closure_is_replaced_by_callee() {
    let source = "fn f() = items.map(item => formatValue(item))\n";
    let result =
      apply_migration("remove-redundant-closure", source, FileKind::Tg).expect("known migration");
    assert!(result.changed);
    assert_eq!(result.edits, 1);
    assert_eq!(result.output, "fn f() = items.map(formatValue)\n");

    // Transforming / self-using closures stay untouched.
    for source in [
      "fn f() = items.map(item => formatValue(item.length))\n",
      "fn f() = xs.map(x => x.twice(x))\n",
      "fn f() = xs.map(x => x + 1)\n",
    ] {
      let result =
        apply_migration("remove-redundant-closure", source, FileKind::Tg).expect("known migration");
      assert!(!result.changed, "{source}");
    }
  }

  #[test]
  fn unknown_migration_is_none() {
    assert!(apply_migration("nope", "let x = 1\n", FileKind::Tg).is_none());
  }
}
