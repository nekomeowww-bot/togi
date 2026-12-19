//! Anti-slop rules: unused-must-use, no-unwrap, swallowed-error
//! helpers, empty-test and shared syntax helpers.

use togi_syntax::{AstNode as _, TogiSyntaxKind, TogiSyntaxNode};

use super::{
  anti_slop_match::{check_match_anti_slop, check_redundant_closure, check_suspicious_op},
  helpers::{
    callee_path_name,
    enclosing_fn_is_test,
    is_test_fn,
    name_info,
    spine_contains_try,
    unwrap_parenthesized,
  },
  unused::first_path_segment,
};
use crate::{
  EMPTY_TEST_CODE,
  LintDiagnostic,
  NO_UNWRAP_CODE,
  SWALLOWED_ERROR_CODE,
  Severity,
  UNUSED_MUST_USE_CODE,
  allow::State,
};

/// `sumu/unused-must-use`: expression statements that discard a
/// `.try` result or a bare `Ok(...)`/`Err(...)`/`Some(...)` value.
/// The tail expression of a block is its value, so it is not flagged.
pub fn check_unused_must_use(root: &TogiSyntaxNode, state: &mut State) {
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

pub fn check_anti_slop(root: &TogiSyntaxNode, state: &mut State) {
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
pub enum ErrPayload {
  Discarded,
  Named(String),
}

/// `Err(_)` -> `Some(Discarded)`, `Err(name)` -> `Some(Named(name))`.
pub fn err_payload(pattern_text: &str) -> Option<ErrPayload> {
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

pub fn body_references_name(body: &TogiSyntaxNode, name: &str) -> bool {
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
