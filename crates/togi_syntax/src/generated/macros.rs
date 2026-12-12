/// Reconstruct an AstNode from a SyntaxNode
///
/// This macros performs a match over the [kind](biome_rowan::SyntaxNode::kind)
/// of the provided [biome_rowan::SyntaxNode] and constructs the appropriate
/// AstNode type for it, then execute the provided expression over it.
///
/// # Examples
///
/// ```ignore
/// map_syntax_node!(syntax_node, node => node.format())
/// ```
#[macro_export]
macro_rules! map_syntax_node {
  ($ node : expr , $ pattern : pat => $ body : expr) => {
    match $node {
      node => match $crate::TogiSyntaxNode::kind(&node) {
        $crate::TogiSyntaxKind::TOGI_FN_DECLARATION => {
          let $pattern = $crate::TogiFnDeclaration::new_unchecked(node);
          $body
        },
        $crate::TogiSyntaxKind::TOGI_MODULE => {
          let $pattern = $crate::TogiModule::new_unchecked(node);
          $body
        },
        $crate::TogiSyntaxKind::TOGI_NAME => {
          let $pattern = $crate::TogiName::new_unchecked(node);
          $body
        },
        $crate::TogiSyntaxKind::TOGI_NUMBER_LITERAL_EXPRESSION => {
          let $pattern = $crate::TogiNumberLiteralExpression::new_unchecked(node);
          $body
        },
        $crate::TogiSyntaxKind::TOGI_BOGUS => {
          let $pattern = $crate::TogiBogus::new_unchecked(node);
          $body
        },
        $crate::TogiSyntaxKind::TOGI_BOGUS_EXPRESSION => {
          let $pattern = $crate::TogiBogusExpression::new_unchecked(node);
          $body
        },
        $crate::TogiSyntaxKind::TOGI_BOGUS_ITEM => {
          let $pattern = $crate::TogiBogusItem::new_unchecked(node);
          $body
        },
        $crate::TogiSyntaxKind::TOGI_ITEM_LIST => {
          let $pattern = $crate::TogiItemList::new_unchecked(node);
          $body
        },
        _ => unreachable!(),
      },
    }
  };
}
pub(crate) use map_syntax_node;
