//! Anti-slop match, suspicious-operator and redundant-closure rules.

use togi_syntax::{AstNode as _, TogiIdentifierPattern, TogiSyntaxKind, TogiSyntaxNode};

use super::{
  anti_slop::{ErrPayload, body_references_name, err_payload},
  helpers::{compact_text, name_info, trimmed_text, unwrap_parenthesized},
};
use crate::{
  LintDiagnostic,
  REDUNDANT_CLOSURE_CODE,
  SUSPICIOUS_OP_CODE,
  SWALLOWED_ERROR_CODE,
  Severity,
  WILDCARD_MATCH_CODE,
  allow::State,
};

pub fn check_match_anti_slop(node: &TogiSyntaxNode, state: &mut State) {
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

pub fn check_suspicious_op(node: &TogiSyntaxNode, state: &mut State) {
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

pub fn check_redundant_closure(node: &TogiSyntaxNode, state: &mut State) {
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
