//! ast-grep YAML rule wrapper over the rowan adapter (`crate::astgrep`).
//!
//! Canonical rule shape (ast-grep's YAML rule format, single-language
//! edition — a missing `language:` is injected as `Togi`):
//!
//! ```yaml
//! id: no-foo
//! language: Togi
//! message: "do not call foo($X)"
//! rule:
//!   pattern: foo($X)
//! ```
//!
//! plus an optional `fix:` (scalar template or object form) for
//! rewrites. The full `RuleConfig` is compiled, so relational rules
//! (`inside:`/`has:`/`all:`), constraints, transforms, labels and
//! string-or-object `fix:` forms all work as upstream defines them.
//! Files with parse errors are never diagnosed or rewritten (same
//! gate as the former hand-written engine). When `fix:` supplies
//! several alternative templates, only the first is applied,
//! matching the single-rewrite shape of a migration; a rule without
//! `fix:` leaves the source unchanged.

use std::rc::Rc;

use ast_grep_config::{GlobalRules, RuleConfig, SerializableRuleConfig};
use ast_grep_core::{AstGrep, matcher::MatcherExt, replacer::Replacer};
use togi_syntax::{FileKind, TextRange, TextSize};

use super::MigrationResult;
use crate::{
  RuleDiagnostic,
  astgrep::{TogiDoc, TogiLang},
};

/// A compiled ast-grep YAML rule for togi sources.
///
/// The rule is compiled once per file kind: patterns for `.tgx`
/// targets may spell JSX, which `.tg` patterns cannot. A kind whose
/// compilation fails keeps the error
/// ([`AstGrepRule::compile_error`]) instead of a config; a pattern
/// invalid in both kinds never constructs a rule (see
/// [`parse_astgrep_rule`]).
pub struct AstGrepRule {
  id: String,
  tg: Option<Rc<RuleConfig<TogiLang>>>,
  tgx: Option<Rc<RuleConfig<TogiLang>>>,
  tg_error: Option<String>,
  tgx_error: Option<String>,
  has_fix: bool,
}

impl Clone for AstGrepRule {
  fn clone(&self) -> Self {
    Self {
      id: self.id.clone(),
      tg: self.tg.clone(),
      tgx: self.tgx.clone(),
      tg_error: self.tg_error.clone(),
      tgx_error: self.tgx_error.clone(),
      has_fix: self.has_fix,
    }
  }
}

impl std::fmt::Debug for AstGrepRule {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.debug_struct("AstGrepRule")
      .field("id", &self.id)
      .finish_non_exhaustive()
  }
}

impl AstGrepRule {
  /// The rule's `id:` value, or an empty string when it has none.
  #[must_use]
  pub fn id(&self) -> &str {
    &self.id
  }

  fn config(&self, kind: FileKind) -> Option<&RuleConfig<TogiLang>> {
    match kind {
      FileKind::Tg => self.tg.as_deref(),
      FileKind::Tgx => self.tgx.as_deref(),
    }
  }

  /// Whether the rule carries a `fix:` template (in either compiled
  /// kind). `sumu migrate` requires one; lint rules legitimately
  /// diagnose-only and may omit it.
  #[must_use]
  pub const fn has_fix(&self) -> bool {
    self.has_fix
  }

  /// The compilation error for `kind`, when the rule's pattern does
  /// not compile for that kind (e.g. a JSX pattern asked to run on
  /// `.tg` files). `None` when the rule compiled for `kind`.
  /// Callers that run a rule over files (lint, migrate) must surface
  /// this instead of treating the kind as "no matches".
  #[must_use]
  pub fn compile_error(&self, kind: FileKind) -> Option<&str> {
    match kind {
      FileKind::Tg => self.tg_error.as_deref(),
      FileKind::Tgx => self.tgx_error.as_deref(),
    }
  }

  /// Diagnostics for every match of the rule, in source order, with
  /// `$VAR` references in the rule's `message:` rendered from the
  /// captures. A source with parse errors yields none, as does a
  /// kind the rule did not compile for (see
  /// [`AstGrepRule::compile_error`]; CLI callers surface that error).
  #[must_use]
  pub fn diagnose(&self, source: &str, kind: FileKind) -> Vec<RuleDiagnostic> {
    if has_parse_errors(source, kind) {
      return Vec::new();
    }
    let Some(config) = self.config(kind) else {
      return Vec::new();
    };
    let grep = AstGrep::doc(TogiDoc::new(source.to_owned(), kind));
    grep
      .root()
      .find_all(&config.matcher)
      .map(|matched| {
        let range = matched.range();
        RuleDiagnostic {
          message: config.get_message(&matched),
          range: TextRange::new(
            TextSize::from(u32::try_from(range.start).unwrap_or(u32::MAX)),
            TextSize::from(u32::try_from(range.end).unwrap_or(u32::MAX)),
          ),
        }
      })
      .collect()
  }

  /// Applies the rule's first `fix:` template to every match,
  /// bottom-up, without rescanning rendered replacements.
  /// Without a `fix:` (or for a source with parse errors) the result
  /// is the unchanged input.
  ///
  /// Each pass reparses and rewrites the innermost remaining
  /// matches. Ranges already rewritten are remembered: a later
  /// match that falls *inside* a rewritten range is skipped (its
  /// text is replacement output, which the former engine never
  /// rescanned — a self-inverse fix like swapping arguments must
  /// apply exactly once), while an original outer match that
  /// *contains* a rewritten range still rewrites, splicing the
  /// already-rewritten captures into its replacement — the former
  /// engine's recursive capture rewriting. Passes are capped
  /// ([`MAX_REWRITE_PASSES`], mirroring the old depth cap).
  #[must_use]
  pub fn apply(&self, source: &str, kind: FileKind) -> MigrationResult {
    let Some(config) = self.config(kind) else {
      return unchanged(source);
    };
    let Some(fix) = config.fixer.first() else {
      return unchanged(source);
    };
    if has_parse_errors(source, kind) {
      return unchanged(source);
    }
    let mut current = source.to_owned();
    let mut rewritten: Vec<std::ops::Range<usize>> = Vec::new();
    let mut total_edits = 0usize;
    for _ in 0 .. MAX_REWRITE_PASSES {
      let grep = AstGrep::doc(TogiDoc::new(current.clone(), kind));
      let matches: Vec<_> = grep
        .root()
        .dfs()
        .filter_map(|node| config.matcher.match_node(node))
        .filter(|matched| {
          let range = matched.range();
          !rewritten.iter().any(|done| {
            // Skip matches inside (or partially overlapping) an
            // already-rewritten range; allow strict containers.
            let overlaps = range.start < done.end && done.start < range.end;
            let strictly_contains =
              range.start <= done.start && done.end <= range.end && done.len() < range.len();
            overlaps && !strictly_contains
          })
        })
        .collect();
      // Innermost first: drop any match with another candidate
      // strictly inside it.
      let innermost: Vec<_> = matches
        .iter()
        .filter(|matched| {
          let range = matched.range();
          !matches.iter().any(|other| {
            let inner = other.range();
            inner.start >= range.start && inner.end <= range.end && inner.len() < range.len()
          })
        })
        .collect();
      if innermost.is_empty() {
        break;
      }
      let mut edits: Vec<(std::ops::Range<usize>, String)> = innermost
        .iter()
        .map(|matched| {
          (
            fix.get_replaced_range(matched, &config.matcher),
            String::from_utf8_lossy(&fix.generate_replacement(matched)).into_owned(),
          )
        })
        .collect();
      edits.sort_by_key(|(range, _)| std::cmp::Reverse(range.start));
      for (range, replacement) in edits {
        let delta = replacement.len().saturating_sub(range.end - range.start);
        let delta = if replacement.len() >= range.end - range.start {
          isize::try_from(delta).unwrap_or(isize::MAX)
        } else {
          -isize::try_from(range.end - range.start - replacement.len()).unwrap_or(isize::MAX)
        };
        rewritten.retain(|done| !(done.start >= range.start && done.end <= range.end));
        for done in &mut rewritten {
          if done.start >= range.end {
            done.start = shift(done.start, delta);
            done.end = shift(done.end, delta);
          }
        }
        current.replace_range(range.clone(), &replacement);
        rewritten.push(range.start .. range.start + replacement.len());
        total_edits += 1;
      }
    }
    MigrationResult {
      changed: current != source,
      edits: total_edits,
      output: current,
    }
  }
}

/// Parses one ast-grep YAML rule document (see the module docs for
/// the supported shape).
///
/// # Errors
///
/// Returns an error string for invalid YAML, a missing `rule:`, a
/// pattern invalid in both `.tg` and `.tgx`, or a rule the
/// ast-grep-config compiler rejects in both kinds. A pattern valid
/// in exactly one kind constructs a rule whose other kind reports
/// the error via [`AstGrepRule::compile_error`].
pub fn parse_astgrep_rule(yaml: &str) -> Result<AstGrepRule, String> {
  // Pre-validate YAML syntax on the original text so syntax errors
  // report the user's line numbers, not the injected `language:`
  // line's. `IgnoredAny` consumes the whole document, surfacing
  // pure YAML syntax errors; semantic errors follow from the
  // (line-preserving) appended-language parse below.
  ast_grep_config::from_str::<serde::de::IgnoredAny>(yaml).map_err(|err| err.to_string())?;
  let with_language = with_language_injected(yaml);
  let compile = |kind: FileKind| -> Result<RuleConfig<TogiLang>, String> {
    let mut serializable: SerializableRuleConfig<TogiLang> =
      ast_grep_config::from_str(&with_language).map_err(|err| err.to_string())?;
    serializable.language = TogiLang::new(kind);
    RuleConfig::try_from(serializable, &GlobalRules::default()).map_err(|err| error_chain(&err))
  };
  // Per-kind compilation: a pattern valid in exactly one kind (JSX
  // in `.tgx`) yields a working config for that kind and a stored
  // error for the other; a pattern invalid in both is an error.
  let (plain, plain_error) = match compile(FileKind::Tg) {
    Ok(config) => (Some(Rc::new(config)), None),
    Err(error) => (None, Some(error)),
  };
  let (jsx, jsx_error) = match compile(FileKind::Tgx) {
    Ok(config) => (Some(Rc::new(config)), None),
    Err(error) => (None, Some(error)),
  };
  if plain.is_none() && jsx.is_none() {
    return Err(format!(
      "ast-grep rule pattern is invalid for both .tg and .tgx files: \
       .tg: {}; .tgx: {}",
      plain_error.as_deref().unwrap_or("unknown error"),
      jsx_error.as_deref().unwrap_or("unknown error"),
    ));
  }
  let has_fix = [plain.as_deref(), jsx.as_deref()]
    .into_iter()
    .flatten()
    .any(|config| !config.fixer.is_empty());
  let id = {
    let serializable: SerializableRuleConfig<TogiLang> =
      ast_grep_config::from_str(&with_language).map_err(|err| err.to_string())?;
    serializable.id
  };
  Ok(AstGrepRule {
    id,
    tg: plain,
    tgx: jsx,
    tg_error: plain_error,
    tgx_error: jsx_error,
    has_fix,
  })
}

/// ast-grep's rule format requires a top-level `language:` naming
/// the language the patterns are written in; this tool serves
/// exactly one language, so inject `language: Togi` when the rule
/// omits it (any explicit value deserializes to `TogiLang`).
/// Appended at the end (rather than prepended) so the original
/// lines keep their numbers in later error messages.
fn with_language_injected(yaml: &str) -> String {
  let has_language = yaml.lines().any(|line| line.starts_with("language:"));
  if has_language {
    yaml.to_owned()
  } else {
    format!("{yaml}\nlanguage: Togi\n")
  }
}

/// Bound on bottom-up rewrite passes in [`AstGrepRule::apply`],
/// mirroring the former engine's `MAX_REWRITE_DEPTH`.
const MAX_REWRITE_PASSES: usize = 64;

/// Shifts a byte offset by a signed edit delta, saturating at 0
/// (offsets before the edit are never passed here).
fn shift(offset: usize, delta: isize) -> usize {
  (isize::try_from(offset).unwrap_or(0) + delta)
    .max(0)
    .cast_unsigned()
}

/// Renders an error with its `source()` chain: ast-grep-config's
/// top-level messages are generic ("Fail to parse yaml as Rule."),
/// and the actionable pattern error sits several sources deep.
fn error_chain(error: &(dyn std::error::Error + 'static)) -> String {
  let mut parts: Vec<String> = Vec::new();
  let mut current: Option<&(dyn std::error::Error + 'static)> = Some(error);
  while let Some(err) = current {
    let text = err.to_string();
    if parts.last() != Some(&text) {
      parts.push(text);
    }
    current = err.source();
  }
  parts.join(": ")
}

fn unchanged(source: &str) -> MigrationResult {
  MigrationResult {
    changed: false,
    output: source.to_owned(),
    edits: 0,
  }
}

fn has_parse_errors(source: &str, kind: FileKind) -> bool {
  !togi_syntax::parse(source, kind).diagnostics().is_empty()
}

#[cfg(test)]
mod tests {
  use togi_syntax::FileKind;

  use super::{AstGrepRule, parse_astgrep_rule};

  fn rule(yaml: &str) -> AstGrepRule {
    parse_astgrep_rule(yaml).expect("rule parses")
  }

  fn matched_text(source: &str, range: togi_syntax::TextRange) -> String {
    let start = u32::from(range.start()) as usize;
    let end = u32::from(range.end()) as usize;
    source[start .. end].to_owned()
  }

  #[test]
  fn diagnose_interpolates_message_vars() {
    let rule = rule("id: no-foo\nmessage: \"do not call foo($X)\"\nrule:\n  pattern: foo($X)\n");
    let source = "fn main() {\n  foo(42)\n}\n";
    let diagnostics = rule.diagnose(source, FileKind::Tg);
    assert_eq!(diagnostics.len(), 1);
    assert_eq!(diagnostics[0].message, "do not call foo(42)");
    assert_eq!(matched_text(source, diagnostics[0].range), "foo(42)");
    assert_eq!(rule.id(), "no-foo");
  }

  #[test]
  fn apply_rewrites_via_fix() {
    let rule = rule("id: bar-to-baz\nmessage: use baz\nrule:\n  pattern: bar($X)\nfix: baz($X)\n");
    let source = "fn main() {\n  bar(1)\n}\n";
    let result = rule.apply(source, FileKind::Tg);
    assert!(result.changed);
    assert_eq!(result.edits, 1);
    assert_eq!(result.output, "fn main() {\n  baz(1)\n}\n");
  }

  #[test]
  fn apply_object_form_fix_rewrites() {
    let rule = rule("id: bar-to-baz\nrule:\n  pattern: bar($X)\nfix:\n  template: baz($X)\n");
    let source = "fn main() {\n  bar(1)\n}\n";
    let result = rule.apply(source, FileKind::Tg);
    assert_eq!(result.output, "fn main() {\n  baz(1)\n}\n");
  }

  #[test]
  fn apply_rewrites_nested_same_pattern_bottom_up() {
    let rule = rule("id: wrap-to-box\nrule:\n  pattern: wrap($X)\nfix: box($X)\n");
    let source = "fn f() = wrap(wrap(42))\n";
    let result = rule.apply(source, FileKind::Tg);
    assert_eq!(result.output, "fn f() = box(box(42))\n");
  }

  #[test]
  fn apply_without_fix_leaves_source_unchanged() {
    let rule = rule("id: no-foo\nrule:\n  pattern: foo($X)\n");
    let source = "fn main() {\n  foo(1)\n}\n";
    let result = rule.apply(source, FileKind::Tg);
    assert!(!result.changed);
    assert_eq!(result.edits, 0);
    assert_eq!(result.output, source);
  }

  #[test]
  fn invalid_yaml_is_an_error() {
    assert!(parse_astgrep_rule("id: x\nrule: [unclosed\n").is_err());
    assert!(parse_astgrep_rule("").is_err());
    assert!(parse_astgrep_rule("id: x\nmessage: hi\n").is_err());
  }

  #[test]
  fn yaml_syntax_error_reports_original_line_1() {
    let err = parse_astgrep_rule("id: [unclosed\n").expect_err("invalid YAML must error");
    assert!(err.contains("line 1"), "{err}");
    assert!(!err.contains("language: Togi"), "{err}");
  }

  #[test]
  fn pattern_invalid_in_both_kinds_is_an_error() {
    let err = parse_astgrep_rule("id: bad\nrule:\n  pattern: \"if (((\"\n")
      .expect_err("pattern invalid in both kinds must error");
    assert!(err.contains("invalid for both"), "{err}");
    assert!(err.contains("if ((("), "{err}");
  }

  #[test]
  fn jsx_pattern_valid_only_for_tgx_still_diagnoses_tgx() {
    let rule =
      rule("id: no-old-box\nmessage: \"old box\"\nrule:\n  pattern: <OldBox>$X</OldBox>\n");
    let source = "let el = <OldBox>hi</OldBox>\n";
    let diagnostics = rule.diagnose(source, FileKind::Tgx);
    assert_eq!(diagnostics.len(), 1);
    assert_eq!(diagnostics[0].message, "old box");
    assert_eq!(rule.compile_error(FileKind::Tgx), None);
    let tg_error = rule
      .compile_error(FileKind::Tg)
      .expect("JSX pattern must not compile for .tg");
    assert!(tg_error.contains("does not parse"), "{tg_error}");
    assert_eq!(rule.diagnose(source, FileKind::Tg).len(), 0);
  }

  #[test]
  fn has_fix_reflects_fix_template() {
    let with_fix = rule("id: x\nrule:\n  pattern: foo($X)\nfix: bar($X)\n");
    assert!(with_fix.has_fix());
    let without = rule("id: x\nrule:\n  pattern: foo($X)\n");
    assert!(!without.has_fix());
  }

  #[test]
  fn s19_shape_captures_only_the_receiver() {
    let rule = rule("id: no-unwrap\nmessage: \"unwrap on $X\"\nrule:\n  pattern: $X.unwrap()\n");
    let source = "fn f() {\n  return foo.unwrap()\n}\n";
    let diagnostics = rule.diagnose(source, FileKind::Tg);
    assert_eq!(diagnostics.len(), 1);
    assert_eq!(diagnostics[0].message, "unwrap on foo");
  }

  #[test]
  fn relational_inside_rule_matches() {
    let rule = rule(
      "id: foo-in-bar\nmessage: \"foo($X) inside bar\"\nrule:\n  all:\n    \
       - pattern: foo($X)\n    - inside:\n        pattern: bar($Y)\n        \
       stopBy: end\n",
    );
    let inside = "fn main() {\n  bar(foo(1))\n}\n";
    let diagnostics = rule.diagnose(inside, FileKind::Tg);
    assert_eq!(diagnostics.len(), 1);
    assert_eq!(diagnostics[0].message, "foo(1) inside bar");
    let outside = "fn main() {\n  foo(1)\n}\n";
    assert_eq!(rule.diagnose(outside, FileKind::Tg).len(), 0);
  }

  #[test]
  fn hundred_item_argument_list_completes() {
    let rule = rule("id: any-foo\nmessage: \"call foo\"\nrule:\n  pattern: foo($$$ARGS)\n");
    let args: Vec<String> = (0 .. 100).map(|n| n.to_string()).collect();
    let source = format!("fn main() {{\n  foo({})\n}}\n", args.join(", "));
    let diagnostics = rule.diagnose(&source, FileKind::Tg);
    assert_eq!(diagnostics.len(), 1);
    assert_eq!(diagnostics[0].message, "call foo");
  }

  #[test]
  fn parse_error_source_is_never_rewritten() {
    let rule = rule("id: bar-to-baz\nrule:\n  pattern: bar($X)\nfix: baz($X)\n");
    let source = "fn main( {\n  bar(1)\n}\n";
    let result = rule.apply(source, FileKind::Tg);
    assert!(!result.changed);
    assert_eq!(result.output, source);
    assert_eq!(rule.diagnose(source, FileKind::Tg).len(), 0);
  }
}
