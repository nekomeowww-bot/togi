//! `TSDoc` checks (ADR-0010, ADR-0013 row 13.6).
//!
//! Doc comments (`/** ... */`) are trivia in the CST; they are read
//! through the typed `TogiFnDeclaration::doc_comments()` accessor from
//! `togi_syntax` (the leading-trivia pieces of the declaration's first
//! token), never by re-lexing the source text.
//!
//! - `sumu/tsdoc-param`: a typed `@param {type}` tag (tags carry no
//!   types, ADR-0010), an `@param` naming no parameter, a duplicate
//!   `@param`, or a documented parameter with no matching `@param`
//!   when the function carries a doc comment.
//! - `sumu/tsdoc-deprecated`: a call to a function documented
//!   `@deprecated`, naming the replacement parsed from the tag text
//!   (`use X instead`) when one is present.
//! - `sumu/tsdoc-throws`: a bare call to a function documented
//!   `@throws`; a call whose result is handled with `.try` (or `?`
//!   propagation) on its postfix spine is clean.
//!
//! The deprecated/throws registries are built from the same file
//! (lint is syntax-based per file, like the other rules here);
//! cross-file and `.d.ts` `JSDoc` are not read.

use std::collections::{BTreeMap, BTreeSet};

use togi_syntax::{
  AstNode as _,
  TextRange,
  TogiCallExpression,
  TogiFnDeclaration,
  TogiIdentifierPattern,
  TogiMemberExpression,
  TogiSyntaxKind,
  TogiSyntaxNode,
};

use super::{helpers::callee_path_name, naming::ignored_name};
use crate::{
  DEPRECATED_CODE,
  LintDiagnostic,
  Severity,
  TSDOC_PARAM_CODE,
  TSDOC_THROWS_CODE,
  allow::State,
  rules::helpers::name_info,
};

/// One parsed `@param` tag.
struct ParamTag {
  name: Option<String>,
  ty: Option<String>,
  range: TextRange,
}

/// The `TSDoc` facts parsed from one declaration's doc comments.
#[derive(Default)]
struct DocFacts {
  has_doc: bool,
  params: Vec<ParamTag>,
  deprecated: Option<String>,
  throws: Option<String>,
}

/// Checks the `TSDoc` rules over one file.
pub fn check_tsdoc(root: &TogiSyntaxNode, state: &mut State) {
  let mut deprecated: BTreeMap<String, (Option<String>, String)> = BTreeMap::new();
  let mut throws: BTreeMap<String, Option<String>> = BTreeMap::new();
  for node in root.descendants() {
    if node.kind() != TogiSyntaxKind::TOGI_FN_DECLARATION {
      continue;
    }
    let Some(decl) = TogiFnDeclaration::cast(node.clone()) else {
      continue;
    };
    let (fn_name, _) = decl.name().map_or_else(
      |_| (String::new(), node.text_trimmed_range()),
      |name| name_info(&name),
    );
    let facts = parse_doc_facts(&decl);
    check_param_tags(&decl, &fn_name, &facts, state);
    if !fn_name.is_empty() {
      if let Some(text) = &facts.deprecated {
        deprecated.insert(
          fn_name.clone(),
          (replacement_from(text), text.trim().to_owned()),
        );
      }
      if let Some(text) = &facts.throws {
        throws.insert(fn_name.clone(), nonempty(text.as_str()));
      }
    }
  }
  check_tagged_calls(root, &deprecated, &throws, state);
}

fn nonempty(text: &str) -> Option<String> {
  let trimmed = text.trim();
  if trimmed.is_empty() {
    None
  } else {
    Some(trimmed.to_owned())
  }
}

/// Parses every doc-comment piece of `decl` into `TSDoc` facts.
fn parse_doc_facts(decl: &TogiFnDeclaration) -> DocFacts {
  let mut facts = DocFacts::default();
  for piece in decl.doc_comments() {
    facts.has_doc = true;
    let range = piece.text_range();
    parse_doc_block(piece.text(), range, &mut facts);
  }
  facts
}

/// Parses one `/** ... */` block line by line. A tag line starts with
/// `@name` (after the optional leading `*`); following lines continue
/// the current tag's text until the next tag.
fn parse_doc_block(text: &str, range: TextRange, facts: &mut DocFacts) {
  let inner = text
    .strip_prefix("/**")
    .and_then(|rest| rest.strip_suffix("*/"))
    .unwrap_or(text);
  // The current tag's name across continuation lines; empty before
  // the first tag.
  let mut current_tag = String::new();
  for raw_line in inner.lines() {
    let without_star = raw_line.trim_start().strip_prefix('*').map_or_else(
      || raw_line.trim_start().to_owned(),
      |rest| rest.strip_prefix(' ').unwrap_or(rest).to_owned(),
    );
    let line = without_star.trim_end();
    let tag = parse_tag_head(line);
    if let Some((name, rest)) = tag {
      current_tag.clone_from(&name);
      match name.as_str() {
        "param" => {
          let (param_name, ty) = parse_param_rest(rest);
          facts.params.push(ParamTag {
            name: param_name,
            ty,
            range,
          });
        },
        "deprecated" => facts.deprecated = Some(rest.trim().to_owned()),
        "throws" => facts.throws = Some(rest.trim().to_owned()),
        _ => {},
      }
      continue;
    }
    if current_tag.is_empty() || line.trim().is_empty() {
      continue;
    }
    match current_tag.as_str() {
      "deprecated" => append_text(&mut facts.deprecated, line),
      "throws" => append_text(&mut facts.throws, line),
      _ => {},
    }
  }
}

fn append_text(slot: &mut Option<String>, line: &str) {
  if let Some(text) = slot {
    text.push(' ');
    text.push_str(line.trim());
  }
}

/// If `line` starts a tag (`@param ...`), returns the tag name and the
/// rest of the line after it.
fn parse_tag_head(line: &str) -> Option<(String, &str)> {
  let rest = line.trim_start().strip_prefix('@')?;
  let name_len = rest
    .bytes()
    .take_while(|byte| byte.is_ascii_alphabetic() || *byte == b'-')
    .count();
  if name_len == 0 {
    return None;
  }
  Some((rest[.. name_len].to_owned(), &rest[name_len ..]))
}

/// Parses the rest of an `@param` line: an optional `{type}` (which
/// `TSDoc` forbids here — ADR-0010) followed by the parameter name.
fn parse_param_rest(rest: &str) -> (Option<String>, Option<String>) {
  let rest = rest.trim_start();
  if let Some(typed) = rest.strip_prefix('{') {
    if let Some(close) = balanced_close(typed) {
      let ty = typed[.. close].trim().to_owned();
      return (parse_param_name(&typed[close + 1 ..]), Some(ty));
    }
    return (None, Some(typed.trim().to_owned()));
  }
  (parse_param_name(rest), None)
}

/// Locates the `}` closing a `{` type, honoring nested braces.
fn balanced_close(text: &str) -> Option<usize> {
  let mut depth = 1_usize;
  for (index, character) in text.char_indices() {
    match character {
      '{' => depth += 1,
      '}' => {
        depth -= 1;
        if depth == 0 {
          return Some(index);
        }
      },
      _ => {},
    }
  }
  None
}

/// Reads the parameter name off an `@param` rest: a bare identifier,
/// or an optional `[name]` / `[name=default]`, up to a `:` separator.
fn parse_param_name(rest: &str) -> Option<String> {
  let rest = rest.trim_start();
  if let Some(bracketed) = rest.strip_prefix('[') {
    let close = bracketed.find(']')?;
    let name = bracketed[.. close].split('=').next()?.trim();
    return valid_ident(name);
  }
  let token: String = rest
    .chars()
    .take_while(|character| character.is_alphanumeric() || *character == '_' || *character == '$')
    .collect();
  valid_ident(&token)
}

fn valid_ident(token: &str) -> Option<String> {
  let first = token.chars().next()?;
  if !(first.is_alphabetic() || first == '_' || first == '$') {
    return None;
  }
  Some(token.to_owned())
}

/// The declaration's parameters: (name, range) of each simple
/// identifier parameter, plus every identifier bound by any parameter
/// pattern (destructuring names a `@param` may refer to without
/// itself being required), and `self` for a method receiver.
fn declared_params(decl: &TogiFnDeclaration) -> (Vec<(String, TextRange)>, BTreeSet<String>) {
  let mut simple_params: Vec<(String, TextRange)> = Vec::new();
  let mut known: BTreeSet<String> = BTreeSet::new();
  if decl.receiver().is_some() {
    known.insert("self".to_owned());
  }
  if let Ok(parameters) = decl.parameters() {
    for parameter in &parameters.items() {
      let Ok(parameter) = parameter else {
        continue;
      };
      let Ok(pattern) = parameter.pattern() else {
        continue;
      };
      let pattern_node = pattern.syntax().clone();
      let mut bound: Vec<(String, TextRange)> = Vec::new();
      for descendant in pattern_node.descendants() {
        if descendant.kind() != TogiSyntaxKind::TOGI_IDENTIFIER_PATTERN {
          continue;
        }
        if let Some(identifier) = TogiIdentifierPattern::cast(descendant)
          && let Ok(name_node) = identifier.name()
        {
          bound.push(name_info(&name_node));
        }
      }
      for (name, _) in &bound {
        known.insert(name.clone());
      }
      if pattern_node.kind() == TogiSyntaxKind::TOGI_IDENTIFIER_PATTERN && bound.len() == 1 {
        simple_params.push(bound.into_iter().next().expect("checked len == 1"));
      }
    }
  }
  (simple_params, known)
}

/// Diagnoses `@param` tags against the declaration's parameters.
fn check_param_tags(decl: &TogiFnDeclaration, fn_name: &str, facts: &DocFacts, state: &mut State) {
  if !facts.has_doc {
    return;
  }
  let (simple_params, known) = declared_params(decl);

  let mut seen: BTreeSet<String> = BTreeSet::new();
  for tag in &facts.params {
    if let Some(ty) = &tag.ty {
      let shown_name = tag.name.as_deref().unwrap_or("?");
      state.push(
        LintDiagnostic::new(
          TSDOC_PARAM_CODE,
          Severity::Warning,
          format!(
            "`@param {{{ty}}} {shown_name}` carries a type in the TSDoc of `{fn_name}`; `@param` tags carry no types in togi (ADR-0010)"
          ),
          tag.range,
        )
        .with_hint("remove the `{...}` type: the parameter's type is declared in the signature"),
      );
    }
    let Some(name) = &tag.name else {
      state.push(
        LintDiagnostic::new(
          TSDOC_PARAM_CODE,
          Severity::Warning,
          format!("`@param` tag in the TSDoc of `{fn_name}` gives no parameter name"),
          tag.range,
        )
        .with_hint("add the parameter name after `@param`, e.g. `@param x what x stands for`"),
      );
      continue;
    };
    if !seen.insert(name.clone()) {
      state.push(
        LintDiagnostic::new(
          TSDOC_PARAM_CODE,
          Severity::Warning,
          format!("duplicate `@param {name}` tag in the TSDoc of `{fn_name}`"),
          tag.range,
        )
        .with_hint(format!("remove the duplicate `@param {name}` tag")),
      );
      continue;
    }
    if !known.contains(name) {
      state.push(
        LintDiagnostic::new(
          TSDOC_PARAM_CODE,
          Severity::Warning,
          format!("`@param {name}` does not match any parameter of `{fn_name}`"),
          tag.range,
        )
        .with_hint(format!(
          "rename it to a declared parameter of `{fn_name}`, or remove it"
        )),
      );
    }
  }

  for (name, range) in &simple_params {
    if ignored_name(name) || seen.contains(name) {
      continue;
    }
    state.push(
      LintDiagnostic::new(
        TSDOC_PARAM_CODE,
        Severity::Warning,
        format!(
          // No enclosing-function name: the range points at the
          // parameter itself, which identifies it.
          "parameter `{name}` is missing a matching `@param` tag in its TSDoc"
        ),
        *range,
      )
      .with_hint(format!(
        "add `@param {name} what {name} stands for` to the TSDoc"
      )),
    );
  }
}

/// Warns at call sites of `@deprecated` / `@throws` functions declared
/// in this file.
fn check_tagged_calls(
  root: &TogiSyntaxNode,
  deprecated: &BTreeMap<String, (Option<String>, String)>,
  throws: &BTreeMap<String, Option<String>>,
  state: &mut State,
) {
  if deprecated.is_empty() && throws.is_empty() {
    return;
  }
  for node in root.descendants() {
    if node.kind() != TogiSyntaxKind::TOGI_CALL_EXPRESSION {
      continue;
    }
    let Some(call) = TogiCallExpression::cast(node.clone()) else {
      continue;
    };
    let Ok(callee) = call.callee() else {
      continue;
    };
    let callee_name = match callee.syntax().kind() {
      TogiSyntaxKind::TOGI_PATH_EXPRESSION => callee_path_name(&callee),
      TogiSyntaxKind::TOGI_MEMBER_EXPRESSION => TogiMemberExpression::cast(callee.syntax().clone())
        .and_then(|member| member.member().ok())
        .map_or_else(String::new, |name| name_info(&name).0),
      _ => String::new(),
    };
    if callee_name.is_empty() {
      continue;
    }
    let range = callee.syntax().text_trimmed_range();
    if let Some((replacement, text)) = deprecated.get(&callee_name) {
      let (message, hint) = match replacement {
        Some(new_name) => (
          format!("`{callee_name}` is deprecated; use `{new_name}` instead"),
          format!("replace calls to `{callee_name}` with `{new_name}`"),
        ),
        None if !text.is_empty() => {
          let shown: String = text.chars().take(120).collect();
          (
            format!("`{callee_name}` is deprecated: {shown}"),
            "stop calling it, or migrate it with `sumu migrate`".to_owned(),
          )
        },
        None => (
          format!("`{callee_name}` is deprecated"),
          "stop calling it, or migrate it with `sumu migrate`".to_owned(),
        ),
      };
      state.push(
        LintDiagnostic::new(DEPRECATED_CODE, Severity::Warning, message, range).with_hint(hint),
      );
    }
    if let Some(when) = throws.get(&callee_name)
      && !call_is_handled(&node)
    {
      let message = when.as_ref().map_or_else(
        || {
          format!(
            "bare call to `{callee_name}`, documented `@throws`; handle the failure with `.try` or `?` instead of using the result unchecked"
          )
        },
        |when| {
          format!(
            "bare call to `{callee_name}`, documented `@throws {when}`; handle the failure with `.try` or `?` instead of using the result unchecked"
          )
        },
      );
      state.push(
        LintDiagnostic::new(TSDOC_THROWS_CODE, Severity::Warning, message, range)
          .with_hint("append `.try` (or propagate with `?`) to handle the thrown failure"),
      );
    }
  }
}

/// Whether the call's result is handled on its postfix spine: a `.try`
/// or `?` postfix applied to the call (through parentheses, `.await`,
/// member/call spines whose receiver/callee it is), as opposed to a
/// `.try` applied to an enclosing call that merely takes it as an
/// argument (`foo(mayFail(x)).try` still leaves `mayFail` bare).
fn call_is_handled(node: &TogiSyntaxNode) -> bool {
  let mut current = node.clone();
  loop {
    let Some(parent) = current.parent() else {
      return false;
    };
    match parent.kind() {
      TogiSyntaxKind::TOGI_TRY_EXPRESSION | TogiSyntaxKind::TOGI_PROPAGATE_EXPRESSION => {
        return true;
      },
      TogiSyntaxKind::TOGI_PARENTHESIZED_EXPRESSION | TogiSyntaxKind::TOGI_AWAIT_EXPRESSION => {
        current = parent;
      },
      TogiSyntaxKind::TOGI_MEMBER_EXPRESSION => {
        let Some(member) = TogiMemberExpression::cast(parent.clone()) else {
          return false;
        };
        let Ok(object) = member.object() else {
          return false;
        };
        if object.syntax().text_trimmed_range() != current.text_trimmed_range() {
          return false;
        }
        current = parent;
      },
      TogiSyntaxKind::TOGI_CALL_EXPRESSION => {
        let Some(outer) = TogiCallExpression::cast(parent.clone()) else {
          return false;
        };
        let Ok(callee) = outer.callee() else {
          return false;
        };
        if callee.syntax().text_trimmed_range() != current.text_trimmed_range() {
          return false;
        }
        current = parent;
      },
      _ => return false,
    }
  }
}

/// Extracts the replacement name from `@deprecated` text: `use X`,
/// `replaced by X`, `replace with X`, or `in favor of X`.
fn replacement_from(text: &str) -> Option<String> {
  let tokens: Vec<String> = text.split_whitespace().filter_map(clean_token).collect();
  for (index, token) in tokens.iter().enumerate() {
    let lower = token.to_ascii_lowercase();
    let (skip, well_formed) = match lower.as_str() {
      "use" => (1, true),
      "replaced" | "replace" => (
        2,
        tokens
          .get(index + 1)
          .is_some_and(|next| matches!(next.to_ascii_lowercase().as_str(), "by" | "with")),
      ),
      "favor" | "favour" => (2, tokens.get(index + 1).is_some_and(|next| next == "of")),
      _ => (0, false),
    };
    if well_formed
      && let Some(candidate) = tokens.get(index + skip)
      && valid_ident(candidate.split('.').next().unwrap_or(candidate)).is_some()
    {
      return Some(candidate.clone());
    }
  }
  None
}

/// Trims punctuation/backticks off one whitespace token, keeping a
/// (possibly dotted) identifier.
fn clean_token(token: &str) -> Option<String> {
  let cleaned = token.trim_matches(|character: char| {
    !(character.is_alphanumeric() || character == '_' || character == '$' || character == '.')
  });
  if cleaned.is_empty() {
    None
  } else {
    Some(cleaned.to_owned())
  }
}
