#![expect(clippy::redundant_closure)]
#![expect(clippy::too_many_arguments)]
use biome_rowan::AstNode;

use crate::{
  TogiSyntaxElement as SyntaxElement,
  TogiSyntaxNode as SyntaxNode,
  TogiSyntaxToken as SyntaxToken,
  *,
};
pub fn togi_fn_declaration(
  fn_token: SyntaxToken,
  name: TogiName,
  l_paren_token: SyntaxToken,
  r_paren_token: SyntaxToken,
  eq_token: SyntaxToken,
  body: AnyTogiExpression,
) -> TogiFnDeclaration {
  TogiFnDeclaration::unwrap_cast(SyntaxNode::new_detached(
    TogiSyntaxKind::TOGI_FN_DECLARATION,
    [
      Some(SyntaxElement::Token(fn_token)),
      Some(SyntaxElement::Node(name.into_syntax())),
      Some(SyntaxElement::Token(l_paren_token)),
      Some(SyntaxElement::Token(r_paren_token)),
      Some(SyntaxElement::Token(eq_token)),
      Some(SyntaxElement::Node(body.into_syntax())),
    ],
  ))
}
pub fn togi_module(items: TogiItemList, eof_token: SyntaxToken) -> TogiModule {
  TogiModule::unwrap_cast(SyntaxNode::new_detached(TogiSyntaxKind::TOGI_MODULE, [
    Some(SyntaxElement::Node(items.into_syntax())),
    Some(SyntaxElement::Token(eof_token)),
  ]))
}
pub fn togi_name(value_token: SyntaxToken) -> TogiName {
  TogiName::unwrap_cast(SyntaxNode::new_detached(TogiSyntaxKind::TOGI_NAME, [Some(
    SyntaxElement::Token(value_token),
  )]))
}
pub fn togi_number_literal_expression(value_token: SyntaxToken) -> TogiNumberLiteralExpression {
  TogiNumberLiteralExpression::unwrap_cast(SyntaxNode::new_detached(
    TogiSyntaxKind::TOGI_NUMBER_LITERAL_EXPRESSION,
    [Some(SyntaxElement::Token(value_token))],
  ))
}
pub fn togi_item_list<I>(items: I) -> TogiItemList
where
  I: IntoIterator<Item = AnyTogiItem>,
  I::IntoIter: ExactSizeIterator,
{
  TogiItemList::unwrap_cast(SyntaxNode::new_detached(
    TogiSyntaxKind::TOGI_ITEM_LIST,
    items
      .into_iter()
      .map(|item| Some(item.into_syntax().into())),
  ))
}
pub fn togi_bogus<I>(slots: I) -> TogiBogus
where
  I: IntoIterator<Item = Option<SyntaxElement>>,
  I::IntoIter: ExactSizeIterator,
{
  TogiBogus::unwrap_cast(SyntaxNode::new_detached(TogiSyntaxKind::TOGI_BOGUS, slots))
}
pub fn togi_bogus_expression<I>(slots: I) -> TogiBogusExpression
where
  I: IntoIterator<Item = Option<SyntaxElement>>,
  I::IntoIter: ExactSizeIterator,
{
  TogiBogusExpression::unwrap_cast(SyntaxNode::new_detached(
    TogiSyntaxKind::TOGI_BOGUS_EXPRESSION,
    slots,
  ))
}
pub fn togi_bogus_item<I>(slots: I) -> TogiBogusItem
where
  I: IntoIterator<Item = Option<SyntaxElement>>,
  I::IntoIter: ExactSizeIterator,
{
  TogiBogusItem::unwrap_cast(SyntaxNode::new_detached(
    TogiSyntaxKind::TOGI_BOGUS_ITEM,
    slots,
  ))
}
