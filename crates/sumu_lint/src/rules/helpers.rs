//! Small syntax helpers shared by the lint rules.

use togi_syntax::{AstNode as _, TextRange, TogiName, TogiSyntaxKind, TogiSyntaxNode};

pub fn compact_text(node: &TogiSyntaxNode) -> String {
  node
    .to_string()
    .chars()
    .filter(|c| !c.is_whitespace())
    .collect()
}

pub fn trimmed_text(node: &TogiSyntaxNode) -> String {
  node.to_string().trim().to_owned()
}

/// Follows `( ... )` layers to the wrapped expression node.
pub fn unwrap_parenthesized(node: &TogiSyntaxNode) -> TogiSyntaxNode {
  let mut current = node.clone();
  while current.kind() == TogiSyntaxKind::TOGI_PARENTHESIZED_EXPRESSION {
    let Some(inner) = current.children().next() else {
      break;
    };
    current = inner;
  }
  current
}

pub fn is_test_fn(decl: &togi_syntax::TogiFnDeclaration) -> bool {
  decl.attributes().is_some_and(|attributes| {
    (&attributes.items()).into_iter().any(|attribute| {
      attribute
        .name()
        .is_ok_and(|name| name_info(&name).0 == "test")
    })
  })
}

pub fn enclosing_fn_is_test(node: &TogiSyntaxNode) -> bool {
  for ancestor in node.ancestors() {
    if ancestor.kind() == TogiSyntaxKind::TOGI_FN_DECLARATION {
      return togi_syntax::TogiFnDeclaration::cast(ancestor).is_some_and(|decl| is_test_fn(&decl));
    }
  }
  false
}

/// The last `::`-separated segment of a callee path (`a::panic` -> `panic`).
pub fn callee_path_name(callee: &togi_syntax::AnyTogiExpression) -> String {
  let syntax = callee.syntax();
  compact_text(syntax)
    .rsplit("::")
    .next()
    .map_or_else(String::new, ToOwned::to_owned)
}

/// Whether the receiver spine of a member call goes through a `.try`
/// (`<expr>.try`, `<expr>.await.try`, `(<expr>.try)`, ...).
pub fn spine_contains_try(node: &TogiSyntaxNode) -> bool {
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

pub fn name_info(name: &TogiName) -> (String, TextRange) {
  name.value_token().map_or_else(
    |_| (name.syntax().to_string(), name.range()),
    |token| (token.text_trimmed().to_owned(), token.text_trimmed_range()),
  )
}
