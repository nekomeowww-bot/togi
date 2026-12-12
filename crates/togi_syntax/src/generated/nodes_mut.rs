use std::iter::once;

use biome_rowan::AstNode;

use crate::{TogiSyntaxToken as SyntaxToken, generated::nodes::*};
impl TogiArrayExpression {
  pub fn with_l_brack_token(self, element: SyntaxToken) -> Self {
    Self::unwrap_cast(
      self
        .syntax
        .splice_slots(0usize ..= 0usize, once(Some(element.into()))),
    )
  }

  pub fn with_elements(self, element: TogiArrayElementList) -> Self {
    Self::unwrap_cast(
      self
        .syntax
        .splice_slots(1usize ..= 1usize, once(Some(element.into_syntax().into()))),
    )
  }

  pub fn with_r_brack_token(self, element: SyntaxToken) -> Self {
    Self::unwrap_cast(
      self
        .syntax
        .splice_slots(2usize ..= 2usize, once(Some(element.into()))),
    )
  }
}
impl TogiAwaitExpression {
  pub fn with_argument(self, element: AnyTogiExpression) -> Self {
    Self::unwrap_cast(
      self
        .syntax
        .splice_slots(0usize ..= 0usize, once(Some(element.into_syntax().into()))),
    )
  }

  pub fn with_dot_token(self, element: SyntaxToken) -> Self {
    Self::unwrap_cast(
      self
        .syntax
        .splice_slots(1usize ..= 1usize, once(Some(element.into()))),
    )
  }

  pub fn with_await_token(self, element: SyntaxToken) -> Self {
    Self::unwrap_cast(
      self
        .syntax
        .splice_slots(2usize ..= 2usize, once(Some(element.into()))),
    )
  }
}
impl TogiBinaryExpression {
  pub fn with_left(self, element: AnyTogiExpression) -> Self {
    Self::unwrap_cast(
      self
        .syntax
        .splice_slots(0usize ..= 0usize, once(Some(element.into_syntax().into()))),
    )
  }

  pub fn with_operator_token(self, element: SyntaxToken) -> Self {
    Self::unwrap_cast(
      self
        .syntax
        .splice_slots(1usize ..= 1usize, once(Some(element.into()))),
    )
  }

  pub fn with_right(self, element: AnyTogiExpression) -> Self {
    Self::unwrap_cast(
      self
        .syntax
        .splice_slots(2usize ..= 2usize, once(Some(element.into_syntax().into()))),
    )
  }
}
impl TogiBlockExpression {
  pub fn with_l_curly_token(self, element: SyntaxToken) -> Self {
    Self::unwrap_cast(
      self
        .syntax
        .splice_slots(0usize ..= 0usize, once(Some(element.into()))),
    )
  }

  pub fn with_statements(self, element: TogiStatementList) -> Self {
    Self::unwrap_cast(
      self
        .syntax
        .splice_slots(1usize ..= 1usize, once(Some(element.into_syntax().into()))),
    )
  }

  pub fn with_r_curly_token(self, element: SyntaxToken) -> Self {
    Self::unwrap_cast(
      self
        .syntax
        .splice_slots(2usize ..= 2usize, once(Some(element.into()))),
    )
  }
}
impl TogiBooleanLiteralExpression {
  pub fn with_value_token(self, element: SyntaxToken) -> Self {
    Self::unwrap_cast(
      self
        .syntax
        .splice_slots(0usize ..= 0usize, once(Some(element.into()))),
    )
  }
}
impl TogiCallArguments {
  pub fn with_l_paren_token(self, element: SyntaxToken) -> Self {
    Self::unwrap_cast(
      self
        .syntax
        .splice_slots(0usize ..= 0usize, once(Some(element.into()))),
    )
  }

  pub fn with_items(self, element: TogiArgumentList) -> Self {
    Self::unwrap_cast(
      self
        .syntax
        .splice_slots(1usize ..= 1usize, once(Some(element.into_syntax().into()))),
    )
  }

  pub fn with_r_paren_token(self, element: SyntaxToken) -> Self {
    Self::unwrap_cast(
      self
        .syntax
        .splice_slots(2usize ..= 2usize, once(Some(element.into()))),
    )
  }
}
impl TogiCallExpression {
  pub fn with_callee(self, element: AnyTogiExpression) -> Self {
    Self::unwrap_cast(
      self
        .syntax
        .splice_slots(0usize ..= 0usize, once(Some(element.into_syntax().into()))),
    )
  }

  pub fn with_arguments(self, element: TogiCallArguments) -> Self {
    Self::unwrap_cast(
      self
        .syntax
        .splice_slots(1usize ..= 1usize, once(Some(element.into_syntax().into()))),
    )
  }
}
impl TogiClosureExpression {
  pub fn with_fn_token(self, element: SyntaxToken) -> Self {
    Self::unwrap_cast(
      self
        .syntax
        .splice_slots(0usize ..= 0usize, once(Some(element.into()))),
    )
  }

  pub fn with_parameters(self, element: TogiParameters) -> Self {
    Self::unwrap_cast(
      self
        .syntax
        .splice_slots(1usize ..= 1usize, once(Some(element.into_syntax().into()))),
    )
  }

  pub fn with_body(self, element: AnyTogiFunctionBody) -> Self {
    Self::unwrap_cast(
      self
        .syntax
        .splice_slots(2usize ..= 2usize, once(Some(element.into_syntax().into()))),
    )
  }
}
impl TogiExpressionBody {
  pub fn with_eq_token(self, element: SyntaxToken) -> Self {
    Self::unwrap_cast(
      self
        .syntax
        .splice_slots(0usize ..= 0usize, once(Some(element.into()))),
    )
  }

  pub fn with_expression(self, element: AnyTogiExpression) -> Self {
    Self::unwrap_cast(
      self
        .syntax
        .splice_slots(1usize ..= 1usize, once(Some(element.into_syntax().into()))),
    )
  }
}
impl TogiExpressionStatement {
  pub fn with_expression(self, element: AnyTogiExpression) -> Self {
    Self::unwrap_cast(
      self
        .syntax
        .splice_slots(0usize ..= 0usize, once(Some(element.into_syntax().into()))),
    )
  }
}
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

  pub fn with_parameters(self, element: TogiParameters) -> Self {
    Self::unwrap_cast(
      self
        .syntax
        .splice_slots(2usize ..= 2usize, once(Some(element.into_syntax().into()))),
    )
  }

  pub fn with_body(self, element: AnyTogiFunctionBody) -> Self {
    Self::unwrap_cast(
      self
        .syntax
        .splice_slots(3usize ..= 3usize, once(Some(element.into_syntax().into()))),
    )
  }
}
impl TogiIndexExpression {
  pub fn with_object(self, element: AnyTogiExpression) -> Self {
    Self::unwrap_cast(
      self
        .syntax
        .splice_slots(0usize ..= 0usize, once(Some(element.into_syntax().into()))),
    )
  }

  pub fn with_l_brack_token(self, element: SyntaxToken) -> Self {
    Self::unwrap_cast(
      self
        .syntax
        .splice_slots(1usize ..= 1usize, once(Some(element.into()))),
    )
  }

  pub fn with_index(self, element: AnyTogiExpression) -> Self {
    Self::unwrap_cast(
      self
        .syntax
        .splice_slots(2usize ..= 2usize, once(Some(element.into_syntax().into()))),
    )
  }

  pub fn with_r_brack_token(self, element: SyntaxToken) -> Self {
    Self::unwrap_cast(
      self
        .syntax
        .splice_slots(3usize ..= 3usize, once(Some(element.into()))),
    )
  }
}
impl TogiMemberExpression {
  pub fn with_object(self, element: AnyTogiExpression) -> Self {
    Self::unwrap_cast(
      self
        .syntax
        .splice_slots(0usize ..= 0usize, once(Some(element.into_syntax().into()))),
    )
  }

  pub fn with_dot_token(self, element: SyntaxToken) -> Self {
    Self::unwrap_cast(
      self
        .syntax
        .splice_slots(1usize ..= 1usize, once(Some(element.into()))),
    )
  }

  pub fn with_member(self, element: TogiName) -> Self {
    Self::unwrap_cast(
      self
        .syntax
        .splice_slots(2usize ..= 2usize, once(Some(element.into_syntax().into()))),
    )
  }

  pub fn with_type_arguments(self, element: Option<TogiTurbofish>) -> Self {
    Self::unwrap_cast(self.syntax.splice_slots(
      3usize ..= 3usize,
      once(element.map(|element| element.into_syntax().into())),
    ))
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
impl TogiNamedArgument {
  pub fn with_name(self, element: TogiName) -> Self {
    Self::unwrap_cast(
      self
        .syntax
        .splice_slots(0usize ..= 0usize, once(Some(element.into_syntax().into()))),
    )
  }

  pub fn with_colon_token(self, element: SyntaxToken) -> Self {
    Self::unwrap_cast(
      self
        .syntax
        .splice_slots(1usize ..= 1usize, once(Some(element.into()))),
    )
  }

  pub fn with_value(self, element: AnyTogiExpression) -> Self {
    Self::unwrap_cast(
      self
        .syntax
        .splice_slots(2usize ..= 2usize, once(Some(element.into_syntax().into()))),
    )
  }
}
impl TogiNewExpression {
  pub fn with_new_token(self, element: SyntaxToken) -> Self {
    Self::unwrap_cast(
      self
        .syntax
        .splice_slots(0usize ..= 0usize, once(Some(element.into()))),
    )
  }

  pub fn with_callee(self, element: AnyTogiExpression) -> Self {
    Self::unwrap_cast(
      self
        .syntax
        .splice_slots(1usize ..= 1usize, once(Some(element.into_syntax().into()))),
    )
  }

  pub fn with_arguments(self, element: TogiCallArguments) -> Self {
    Self::unwrap_cast(
      self
        .syntax
        .splice_slots(2usize ..= 2usize, once(Some(element.into_syntax().into()))),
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
impl TogiParameter {
  pub fn with_name(self, element: TogiName) -> Self {
    Self::unwrap_cast(
      self
        .syntax
        .splice_slots(0usize ..= 0usize, once(Some(element.into_syntax().into()))),
    )
  }

  pub fn with_type_annotation(self, element: Option<TogiTypeAnnotation>) -> Self {
    Self::unwrap_cast(self.syntax.splice_slots(
      1usize ..= 1usize,
      once(element.map(|element| element.into_syntax().into())),
    ))
  }
}
impl TogiParameters {
  pub fn with_l_paren_token(self, element: SyntaxToken) -> Self {
    Self::unwrap_cast(
      self
        .syntax
        .splice_slots(0usize ..= 0usize, once(Some(element.into()))),
    )
  }

  pub fn with_items(self, element: TogiParameterList) -> Self {
    Self::unwrap_cast(
      self
        .syntax
        .splice_slots(1usize ..= 1usize, once(Some(element.into_syntax().into()))),
    )
  }

  pub fn with_r_paren_token(self, element: SyntaxToken) -> Self {
    Self::unwrap_cast(
      self
        .syntax
        .splice_slots(2usize ..= 2usize, once(Some(element.into()))),
    )
  }
}
impl TogiParenthesizedExpression {
  pub fn with_l_paren_token(self, element: SyntaxToken) -> Self {
    Self::unwrap_cast(
      self
        .syntax
        .splice_slots(0usize ..= 0usize, once(Some(element.into()))),
    )
  }

  pub fn with_expression(self, element: AnyTogiExpression) -> Self {
    Self::unwrap_cast(
      self
        .syntax
        .splice_slots(1usize ..= 1usize, once(Some(element.into_syntax().into()))),
    )
  }

  pub fn with_r_paren_token(self, element: SyntaxToken) -> Self {
    Self::unwrap_cast(
      self
        .syntax
        .splice_slots(2usize ..= 2usize, once(Some(element.into()))),
    )
  }
}
impl TogiPathExpression {
  pub fn with_segments(self, element: TogiPathSegmentList) -> Self {
    Self::unwrap_cast(
      self
        .syntax
        .splice_slots(0usize ..= 0usize, once(Some(element.into_syntax().into()))),
    )
  }

  pub fn with_type_arguments(self, element: Option<TogiTurbofish>) -> Self {
    Self::unwrap_cast(self.syntax.splice_slots(
      1usize ..= 1usize,
      once(element.map(|element| element.into_syntax().into())),
    ))
  }
}
impl TogiPipeExpression {
  pub fn with_left(self, element: AnyTogiExpression) -> Self {
    Self::unwrap_cast(
      self
        .syntax
        .splice_slots(0usize ..= 0usize, once(Some(element.into_syntax().into()))),
    )
  }

  pub fn with_pipe_gt_token(self, element: SyntaxToken) -> Self {
    Self::unwrap_cast(
      self
        .syntax
        .splice_slots(1usize ..= 1usize, once(Some(element.into()))),
    )
  }

  pub fn with_right(self, element: AnyTogiExpression) -> Self {
    Self::unwrap_cast(
      self
        .syntax
        .splice_slots(2usize ..= 2usize, once(Some(element.into_syntax().into()))),
    )
  }
}
impl TogiPropagateExpression {
  pub fn with_argument(self, element: AnyTogiExpression) -> Self {
    Self::unwrap_cast(
      self
        .syntax
        .splice_slots(0usize ..= 0usize, once(Some(element.into_syntax().into()))),
    )
  }

  pub fn with_question_token(self, element: SyntaxToken) -> Self {
    Self::unwrap_cast(
      self
        .syntax
        .splice_slots(1usize ..= 1usize, once(Some(element.into()))),
    )
  }
}
impl TogiRangeExpression {
  pub fn with_start(self, element: AnyTogiExpression) -> Self {
    Self::unwrap_cast(
      self
        .syntax
        .splice_slots(0usize ..= 0usize, once(Some(element.into_syntax().into()))),
    )
  }

  pub fn with_dot2_token(self, element: SyntaxToken) -> Self {
    Self::unwrap_cast(
      self
        .syntax
        .splice_slots(1usize ..= 1usize, once(Some(element.into()))),
    )
  }

  pub fn with_end(self, element: AnyTogiExpression) -> Self {
    Self::unwrap_cast(
      self
        .syntax
        .splice_slots(2usize ..= 2usize, once(Some(element.into_syntax().into()))),
    )
  }
}
impl TogiRecordExpression {
  pub fn with_l_curly_token(self, element: SyntaxToken) -> Self {
    Self::unwrap_cast(
      self
        .syntax
        .splice_slots(0usize ..= 0usize, once(Some(element.into()))),
    )
  }

  pub fn with_members(self, element: TogiRecordMemberList) -> Self {
    Self::unwrap_cast(
      self
        .syntax
        .splice_slots(1usize ..= 1usize, once(Some(element.into_syntax().into()))),
    )
  }

  pub fn with_r_curly_token(self, element: SyntaxToken) -> Self {
    Self::unwrap_cast(
      self
        .syntax
        .splice_slots(2usize ..= 2usize, once(Some(element.into()))),
    )
  }
}
impl TogiRecordField {
  pub fn with_key(self, element: AnyTogiRecordKey) -> Self {
    Self::unwrap_cast(
      self
        .syntax
        .splice_slots(0usize ..= 0usize, once(Some(element.into_syntax().into()))),
    )
  }

  pub fn with_colon_token(self, element: SyntaxToken) -> Self {
    Self::unwrap_cast(
      self
        .syntax
        .splice_slots(1usize ..= 1usize, once(Some(element.into()))),
    )
  }

  pub fn with_value(self, element: AnyTogiExpression) -> Self {
    Self::unwrap_cast(
      self
        .syntax
        .splice_slots(2usize ..= 2usize, once(Some(element.into_syntax().into()))),
    )
  }
}
impl TogiReferenceType {
  pub fn with_names(self, element: TogiTypeNameList) -> Self {
    Self::unwrap_cast(
      self
        .syntax
        .splice_slots(0usize ..= 0usize, once(Some(element.into_syntax().into()))),
    )
  }

  pub fn with_type_arguments(self, element: Option<TogiTypeArguments>) -> Self {
    Self::unwrap_cast(self.syntax.splice_slots(
      1usize ..= 1usize,
      once(element.map(|element| element.into_syntax().into())),
    ))
  }
}
impl TogiSelf {
  pub fn with_self_token(self, element: SyntaxToken) -> Self {
    Self::unwrap_cast(
      self
        .syntax
        .splice_slots(0usize ..= 0usize, once(Some(element.into()))),
    )
  }
}
impl TogiShorthandRecordField {
  pub fn with_name(self, element: TogiName) -> Self {
    Self::unwrap_cast(
      self
        .syntax
        .splice_slots(0usize ..= 0usize, once(Some(element.into_syntax().into()))),
    )
  }
}
impl TogiStringLiteralExpression {
  pub fn with_value_token(self, element: SyntaxToken) -> Self {
    Self::unwrap_cast(
      self
        .syntax
        .splice_slots(0usize ..= 0usize, once(Some(element.into()))),
    )
  }
}
impl TogiTemplateElement {
  pub fn with_expression(self, element: AnyTogiExpression) -> Self {
    Self::unwrap_cast(
      self
        .syntax
        .splice_slots(0usize ..= 0usize, once(Some(element.into_syntax().into()))),
    )
  }

  pub fn with_chunk_token(self, element: SyntaxToken) -> Self {
    Self::unwrap_cast(
      self
        .syntax
        .splice_slots(1usize ..= 1usize, once(Some(element.into()))),
    )
  }
}
impl TogiTemplateExpression {
  pub fn with_head_token(self, element: SyntaxToken) -> Self {
    Self::unwrap_cast(
      self
        .syntax
        .splice_slots(0usize ..= 0usize, once(Some(element.into()))),
    )
  }

  pub fn with_elements(self, element: TogiTemplateElementList) -> Self {
    Self::unwrap_cast(
      self
        .syntax
        .splice_slots(1usize ..= 1usize, once(Some(element.into_syntax().into()))),
    )
  }
}
impl TogiTryExpression {
  pub fn with_argument(self, element: AnyTogiExpression) -> Self {
    Self::unwrap_cast(
      self
        .syntax
        .splice_slots(0usize ..= 0usize, once(Some(element.into_syntax().into()))),
    )
  }

  pub fn with_dot_token(self, element: SyntaxToken) -> Self {
    Self::unwrap_cast(
      self
        .syntax
        .splice_slots(1usize ..= 1usize, once(Some(element.into()))),
    )
  }

  pub fn with_try_token(self, element: SyntaxToken) -> Self {
    Self::unwrap_cast(
      self
        .syntax
        .splice_slots(2usize ..= 2usize, once(Some(element.into()))),
    )
  }
}
impl TogiTupleExpression {
  pub fn with_l_paren_token(self, element: SyntaxToken) -> Self {
    Self::unwrap_cast(
      self
        .syntax
        .splice_slots(0usize ..= 0usize, once(Some(element.into()))),
    )
  }

  pub fn with_elements(self, element: TogiTupleElementList) -> Self {
    Self::unwrap_cast(
      self
        .syntax
        .splice_slots(1usize ..= 1usize, once(Some(element.into_syntax().into()))),
    )
  }

  pub fn with_r_paren_token(self, element: SyntaxToken) -> Self {
    Self::unwrap_cast(
      self
        .syntax
        .splice_slots(2usize ..= 2usize, once(Some(element.into()))),
    )
  }
}
impl TogiTurbofish {
  pub fn with_colon2_token(self, element: SyntaxToken) -> Self {
    Self::unwrap_cast(
      self
        .syntax
        .splice_slots(0usize ..= 0usize, once(Some(element.into()))),
    )
  }

  pub fn with_arguments(self, element: TogiTypeArguments) -> Self {
    Self::unwrap_cast(
      self
        .syntax
        .splice_slots(1usize ..= 1usize, once(Some(element.into_syntax().into()))),
    )
  }
}
impl TogiTypeAnnotation {
  pub fn with_colon_token(self, element: SyntaxToken) -> Self {
    Self::unwrap_cast(
      self
        .syntax
        .splice_slots(0usize ..= 0usize, once(Some(element.into()))),
    )
  }

  pub fn with_ty(self, element: AnyTogiType) -> Self {
    Self::unwrap_cast(
      self
        .syntax
        .splice_slots(1usize ..= 1usize, once(Some(element.into_syntax().into()))),
    )
  }
}
impl TogiTypeArguments {
  pub fn with_l_angle_token(self, element: SyntaxToken) -> Self {
    Self::unwrap_cast(
      self
        .syntax
        .splice_slots(0usize ..= 0usize, once(Some(element.into()))),
    )
  }

  pub fn with_items(self, element: TogiTypeArgumentList) -> Self {
    Self::unwrap_cast(
      self
        .syntax
        .splice_slots(1usize ..= 1usize, once(Some(element.into_syntax().into()))),
    )
  }

  pub fn with_r_angle_token(self, element: SyntaxToken) -> Self {
    Self::unwrap_cast(
      self
        .syntax
        .splice_slots(2usize ..= 2usize, once(Some(element.into()))),
    )
  }
}
impl TogiUnaryExpression {
  pub fn with_operator_token(self, element: SyntaxToken) -> Self {
    Self::unwrap_cast(
      self
        .syntax
        .splice_slots(0usize ..= 0usize, once(Some(element.into()))),
    )
  }

  pub fn with_argument(self, element: AnyTogiExpression) -> Self {
    Self::unwrap_cast(
      self
        .syntax
        .splice_slots(1usize ..= 1usize, once(Some(element.into_syntax().into()))),
    )
  }
}
