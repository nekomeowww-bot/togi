//! The built-in migrations: double-quotes-to-single, rename-ident and
//! remove-redundant-closure.

use togi_syntax::{AstNode as _, FileKind, TogiSyntaxKind, TogiSyntaxNode};

use super::{
  MigrationOptions,
  edit::{Edit, all_tokens, token_edit},
};

pub fn double_quotes_edits(source: &str, kind: FileKind) -> Vec<Edit> {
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

// rename-ident

pub fn rename_edits(source: &str, kind: FileKind, options: &MigrationOptions) -> Vec<Edit> {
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

// remove-redundant-closure

pub fn redundant_closure_edits(source: &str, kind: FileKind) -> Vec<Edit> {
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
