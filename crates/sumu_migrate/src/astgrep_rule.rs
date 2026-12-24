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

/// A compiled ast-grep YAML rule for togi sources. The rule is
/// compiled once per file kind: patterns for `.tgx` targets may
/// spell JSX, which `.tg` patterns cannot.
pub struct AstGrepRule {
  id: String,
  tg: Rc<RuleConfig<TogiLang>>,
  tgx: Rc<RuleConfig<TogiLang>>,
}

impl Clone for AstGrepRule {
  fn clone(&self) -> Self {
    Self {
      id: self.id.clone(),
      tg: Rc::clone(&self.tg),
      tgx: Rc::clone(&self.tgx),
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

  fn config(&self, kind: FileKind) -> &RuleConfig<TogiLang> {
    match kind {
      FileKind::Tg => &self.tg,
      FileKind::Tgx => &self.tgx,
    }
  }

  /// Diagnostics for every match of the rule, in source order, with
  /// `$VAR` references in the rule's `message:` rendered from the
  /// captures. A source with parse errors yields none.
  #[must_use]
  pub fn diagnose(&self, source: &str, kind: FileKind) -> Vec<RuleDiagnostic> {
    if has_parse_errors(source, kind) {
      return Vec::new();
    }
    let config = self.config(kind);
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
    let config = self.config(kind);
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
/// Returns an error string for invalid YAML, a missing `rule:`, an
/// invalid pattern or `fix:`/`message:` template, or a rule the
/// ast-grep-config compiler rejects.
pub fn parse_astgrep_rule(yaml: &str) -> Result<AstGrepRule, String> {
  let with_language = with_language_injected(yaml);
  let compile = |kind: FileKind| -> Result<RuleConfig<TogiLang>, String> {
    let mut serializable: SerializableRuleConfig<TogiLang> =
      ast_grep_config::from_str(&with_language).map_err(|err| err.to_string())?;
    serializable.language = TogiLang::new(kind);
    RuleConfig::try_from(serializable, &GlobalRules::default()).map_err(|err| err.to_string())
  };
  let tg = compile(FileKind::Tg)?;
  let tgx = compile(FileKind::Tgx)?;
  let id = {
    let serializable: SerializableRuleConfig<TogiLang> =
      ast_grep_config::from_str(&with_language).map_err(|err| err.to_string())?;
    serializable.id
  };
  Ok(AstGrepRule {
    id,
    tg: Rc::new(tg),
    tgx: Rc::new(tgx),
  })
}

/// ast-grep's rule format requires a top-level `language:` naming
/// the language the patterns are written in; this tool serves
/// exactly one language, so inject `language: Togi` when the rule
/// omits it (any explicit value deserializes to `TogiLang`).
fn with_language_injected(yaml: &str) -> String {
  let has_language = yaml.lines().any(|line| line.starts_with("language:"));
  if has_language {
    yaml.to_owned()
  } else {
    format!("language: Togi\n{yaml}")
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
