use std::iter::once;

use biome_rowan::AstNode;

use crate::{TogiSyntaxToken as SyntaxToken, generated::nodes::*};
impl TogiFnDeclaration {
  pub fn with_fn_token(self, element: SyntaxToken) -> Self {
    Self::unwrap_cast(
      self
        .syntax
        .splice_slots(0usize ..= 0usize, once(Some(element.into()))),
    )
  }

  pub fn with_name(self, element: TogiName) -> Self {
    Self::unwrap_cast(
      self
        .syntax
        .splice_slots(1usize ..= 1usize, once(Some(element.into_syntax().into()))),
    )
  }

  pub fn with_l_paren_token(self, element: SyntaxToken) -> Self {
    Self::unwrap_cast(
      self
        .syntax
        .splice_slots(2usize ..= 2usize, once(Some(element.into()))),
    )
  }

  pub fn with_r_paren_token(self, element: SyntaxToken) -> Self {
    Self::unwrap_cast(
      self
        .syntax
        .splice_slots(3usize ..= 3usize, once(Some(element.into()))),
    )
  }

  pub fn with_eq_token(self, element: SyntaxToken) -> Self {
    Self::unwrap_cast(
      self
        .syntax
        .splice_slots(4usize ..= 4usize, once(Some(element.into()))),
    )
  }

  pub fn with_body(self, element: AnyTogiExpression) -> Self {
    Self::unwrap_cast(
      self
        .syntax
        .splice_slots(5usize ..= 5usize, once(Some(element.into_syntax().into()))),
    )
  }
}
impl TogiModule {
  pub fn with_items(self, element: TogiItemList) -> Self {
    Self::unwrap_cast(
      self
        .syntax
        .splice_slots(0usize ..= 0usize, once(Some(element.into_syntax().into()))),
    )
  }

  pub fn with_eof_token(self, element: SyntaxToken) -> Self {
    Self::unwrap_cast(
      self
        .syntax
        .splice_slots(1usize ..= 1usize, once(Some(element.into()))),
    )
  }
}
impl TogiName {
  pub fn with_value_token(self, element: SyntaxToken) -> Self {
    Self::unwrap_cast(
      self
        .syntax
        .splice_slots(0usize ..= 0usize, once(Some(element.into()))),
    )
  }
}
impl TogiNumberLiteralExpression {
  pub fn with_value_token(self, element: SyntaxToken) -> Self {
    Self::unwrap_cast(
      self
        .syntax
        .splice_slots(0usize ..= 0usize, once(Some(element.into()))),
    )
  }
}
