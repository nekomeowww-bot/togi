//! The `sumu/naming` rule.

use togi_syntax::{
  AstNode as _,
  TextRange,
  TogiIdentifierPattern,
  TogiName,
  TogiSyntaxKind,
  TogiSyntaxNode,
};

use super::{helpers::name_info, unused::is_jsx_tag_name};
use crate::{LintDiagnostic, NAMING_CODE, Severity, allow::State};

pub fn check_naming(root: &TogiSyntaxNode, state: &mut State) {
  for node in root.descendants() {
    match node.kind() {
      // A PascalCase `fn` is a component definition, not a camelCase
      // value function (ADR-0022); its JSX uses are checked instead.
      TogiSyntaxKind::TOGI_FN_DECLARATION =>
        check_decl_name(state, &node, Case::Camel, "function", true, |node| {
          togi_syntax::TogiFnDeclaration::cast(node.clone()).and_then(|decl| decl.name().ok())
        }),
      TogiSyntaxKind::TOGI_EFFECT_FN_OPERATION => check_decl_name(
        state,
        &node,
        Case::Camel,
        "effect operation",
        false,
        |node| togi_syntax::TogiEffectFnOperation::cast(node.clone()).and_then(|op| op.name().ok()),
      ),
      TogiSyntaxKind::TOGI_EFFECT_CTL_OPERATION => check_decl_name(
        state,
        &node,
        Case::Camel,
        "effect operation",
        false,
        |node| {
          togi_syntax::TogiEffectCtlOperation::cast(node.clone()).and_then(|op| op.name().ok())
        },
      ),
      TogiSyntaxKind::TOGI_STRUCT_DECLARATION =>
        check_decl_name(state, &node, Case::Pascal, "struct", false, |node| {
          togi_syntax::TogiStructDeclaration::cast(node.clone()).and_then(|decl| decl.name().ok())
        }),
      TogiSyntaxKind::TOGI_ENUM_DECLARATION =>
        check_decl_name(state, &node, Case::Pascal, "enum", false, |node| {
          togi_syntax::TogiEnumDeclaration::cast(node.clone()).and_then(|decl| decl.name().ok())
        }),
      TogiSyntaxKind::TOGI_TYPE_ALIAS_DECLARATION =>
        check_decl_name(state, &node, Case::Pascal, "type", false, |node| {
          togi_syntax::TogiTypeAliasDeclaration::cast(node.clone())
            .and_then(|decl| decl.name().ok())
        }),
      TogiSyntaxKind::TOGI_EFFECT_DECLARATION =>
        check_decl_name(state, &node, Case::Pascal, "effect", false, |node| {
          togi_syntax::TogiEffectDeclaration::cast(node.clone()).and_then(|decl| decl.name().ok())
        }),
      TogiSyntaxKind::TOGI_EFFECT_ALIAS_DECLARATION =>
        check_decl_name(state, &node, Case::Pascal, "effect", false, |node| {
          togi_syntax::TogiEffectAliasDeclaration::cast(node.clone())
            .and_then(|decl| decl.name().ok())
        }),
      TogiSyntaxKind::TOGI_ENUM_VARIANT =>
        check_decl_name(state, &node, Case::Pascal, "enum variant", false, |node| {
          togi_syntax::TogiEnumVariant::cast(node.clone()).and_then(|variant| variant.name().ok())
        }),
      TogiSyntaxKind::TOGI_IDENTIFIER_PATTERN => {
        if let Some(pattern) = TogiIdentifierPattern::cast(node.clone())
          && let Ok(name_node) = pattern.name()
        {
          let (text, range) = name_info(&name_node);
          check_binding_pattern(state, &node, &text, range);
        }
      },
      TogiSyntaxKind::TOGI_PIPE_PARAMETER =>
        check_decl_name(state, &node, Case::Camel, "parameter", false, |node| {
          togi_syntax::TogiPipeParameter::cast(node.clone()).and_then(|param| param.name().ok())
        }),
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

fn check_decl_name(
  state: &mut State,
  node: &TogiSyntaxNode,
  case: Case,
  what: &str,
  skip_pascal: bool,
  extract_name: impl FnOnce(&TogiSyntaxNode) -> Option<TogiName>,
) {
  let Some(name_node) = extract_name(node) else {
    return;
  };
  let (text, range) = name_info(&name_node);
  if skip_pascal && text.chars().next().is_some_and(char::is_uppercase) {
    return;
  }
  check_case(state, &text, range, case, what);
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

pub fn ignored_name(text: &str) -> bool {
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
