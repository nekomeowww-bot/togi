#![expect(clippy::redundant_closure)]
#![expect(clippy::too_many_arguments)]
use biome_rowan::AstNode;

use crate::{
  TogiSyntaxElement as SyntaxElement,
  TogiSyntaxNode as SyntaxNode,
  TogiSyntaxToken as SyntaxToken,
  *,
};
pub fn togi_array_expression(
  l_brack_token: SyntaxToken,
  elements: TogiArrayElementList,
  r_brack_token: SyntaxToken,
) -> TogiArrayExpression {
  TogiArrayExpression::unwrap_cast(SyntaxNode::new_detached(
    TogiSyntaxKind::TOGI_ARRAY_EXPRESSION,
    [
      Some(SyntaxElement::Token(l_brack_token)),
      Some(SyntaxElement::Node(elements.into_syntax())),
      Some(SyntaxElement::Token(r_brack_token)),
    ],
  ))
}
pub fn togi_assignment_statement(
  target: AnyTogiExpression,
  eq_token: SyntaxToken,
  value: AnyTogiExpression,
) -> TogiAssignmentStatement {
  TogiAssignmentStatement::unwrap_cast(SyntaxNode::new_detached(
    TogiSyntaxKind::TOGI_ASSIGNMENT_STATEMENT,
    [
      Some(SyntaxElement::Node(target.into_syntax())),
      Some(SyntaxElement::Token(eq_token)),
      Some(SyntaxElement::Node(value.into_syntax())),
    ],
  ))
}
pub fn togi_await_expression(
  argument: AnyTogiExpression,
  dot_token: SyntaxToken,
  await_token: SyntaxToken,
) -> TogiAwaitExpression {
  TogiAwaitExpression::unwrap_cast(SyntaxNode::new_detached(
    TogiSyntaxKind::TOGI_AWAIT_EXPRESSION,
    [
      Some(SyntaxElement::Node(argument.into_syntax())),
      Some(SyntaxElement::Token(dot_token)),
      Some(SyntaxElement::Token(await_token)),
    ],
  ))
}
pub fn togi_binary_expression(
  left: AnyTogiExpression,
  operator_token: SyntaxToken,
  right: AnyTogiExpression,
) -> TogiBinaryExpression {
  TogiBinaryExpression::unwrap_cast(SyntaxNode::new_detached(
    TogiSyntaxKind::TOGI_BINARY_EXPRESSION,
    [
      Some(SyntaxElement::Node(left.into_syntax())),
      Some(SyntaxElement::Token(operator_token)),
      Some(SyntaxElement::Node(right.into_syntax())),
    ],
  ))
}
pub fn togi_block_expression(
  l_curly_token: SyntaxToken,
  statements: TogiStatementList,
  r_curly_token: SyntaxToken,
) -> TogiBlockExpression {
  TogiBlockExpression::unwrap_cast(SyntaxNode::new_detached(
    TogiSyntaxKind::TOGI_BLOCK_EXPRESSION,
    [
      Some(SyntaxElement::Token(l_curly_token)),
      Some(SyntaxElement::Node(statements.into_syntax())),
      Some(SyntaxElement::Token(r_curly_token)),
    ],
  ))
}
pub fn togi_boolean_literal_expression(value_token: SyntaxToken) -> TogiBooleanLiteralExpression {
  TogiBooleanLiteralExpression::unwrap_cast(SyntaxNode::new_detached(
    TogiSyntaxKind::TOGI_BOOLEAN_LITERAL_EXPRESSION,
    [Some(SyntaxElement::Token(value_token))],
  ))
}
pub fn togi_call_arguments(
  l_paren_token: SyntaxToken,
  items: TogiArgumentList,
  r_paren_token: SyntaxToken,
) -> TogiCallArguments {
  TogiCallArguments::unwrap_cast(SyntaxNode::new_detached(
    TogiSyntaxKind::TOGI_CALL_ARGUMENTS,
    [
      Some(SyntaxElement::Token(l_paren_token)),
      Some(SyntaxElement::Node(items.into_syntax())),
      Some(SyntaxElement::Token(r_paren_token)),
    ],
  ))
}
pub fn togi_call_expression(
  callee: AnyTogiExpression,
  arguments: TogiCallArguments,
) -> TogiCallExpression {
  TogiCallExpression::unwrap_cast(SyntaxNode::new_detached(
    TogiSyntaxKind::TOGI_CALL_EXPRESSION,
    [
      Some(SyntaxElement::Node(callee.into_syntax())),
      Some(SyntaxElement::Node(arguments.into_syntax())),
    ],
  ))
}
pub fn togi_closure_expression(
  fn_token: SyntaxToken,
  parameters: TogiParameters,
  body: AnyTogiFunctionBody,
) -> TogiClosureExpression {
  TogiClosureExpression::unwrap_cast(SyntaxNode::new_detached(
    TogiSyntaxKind::TOGI_CLOSURE_EXPRESSION,
    [
      Some(SyntaxElement::Token(fn_token)),
      Some(SyntaxElement::Node(parameters.into_syntax())),
      Some(SyntaxElement::Node(body.into_syntax())),
    ],
  ))
}
pub fn togi_else_clause(else_token: SyntaxToken, body: AnyTogiElseBody) -> TogiElseClause {
  TogiElseClause::unwrap_cast(SyntaxNode::new_detached(
    TogiSyntaxKind::TOGI_ELSE_CLAUSE,
    [
      Some(SyntaxElement::Token(else_token)),
      Some(SyntaxElement::Node(body.into_syntax())),
    ],
  ))
}
pub fn togi_expression_body(
  eq_token: SyntaxToken,
  expression: AnyTogiExpression,
) -> TogiExpressionBody {
  TogiExpressionBody::unwrap_cast(SyntaxNode::new_detached(
    TogiSyntaxKind::TOGI_EXPRESSION_BODY,
    [
      Some(SyntaxElement::Token(eq_token)),
      Some(SyntaxElement::Node(expression.into_syntax())),
    ],
  ))
}
pub fn togi_expression_condition(expression: AnyTogiExpression) -> TogiExpressionCondition {
  TogiExpressionCondition::unwrap_cast(SyntaxNode::new_detached(
    TogiSyntaxKind::TOGI_EXPRESSION_CONDITION,
    [Some(SyntaxElement::Node(expression.into_syntax()))],
  ))
}
pub fn togi_expression_statement(expression: AnyTogiExpression) -> TogiExpressionStatement {
  TogiExpressionStatement::unwrap_cast(SyntaxNode::new_detached(
    TogiSyntaxKind::TOGI_EXPRESSION_STATEMENT,
    [Some(SyntaxElement::Node(expression.into_syntax()))],
  ))
}
pub fn togi_fn_declaration(
  fn_token: SyntaxToken,
  name: TogiName,
  parameters: TogiParameters,
  body: AnyTogiFunctionBody,
) -> TogiFnDeclaration {
  TogiFnDeclaration::unwrap_cast(SyntaxNode::new_detached(
    TogiSyntaxKind::TOGI_FN_DECLARATION,
    [
      Some(SyntaxElement::Token(fn_token)),
      Some(SyntaxElement::Node(name.into_syntax())),
      Some(SyntaxElement::Node(parameters.into_syntax())),
      Some(SyntaxElement::Node(body.into_syntax())),
    ],
  ))
}
pub fn togi_for_statement(
  for_token: SyntaxToken,
  pattern: AnyTogiPattern,
  in_token: SyntaxToken,
  iterable: AnyTogiExpression,
  body: TogiBlockExpression,
) -> TogiForStatement {
  TogiForStatement::unwrap_cast(SyntaxNode::new_detached(
    TogiSyntaxKind::TOGI_FOR_STATEMENT,
    [
      Some(SyntaxElement::Token(for_token)),
      Some(SyntaxElement::Node(pattern.into_syntax())),
      Some(SyntaxElement::Token(in_token)),
      Some(SyntaxElement::Node(iterable.into_syntax())),
      Some(SyntaxElement::Node(body.into_syntax())),
    ],
  ))
}
pub fn togi_identifier_pattern(name: TogiName) -> TogiIdentifierPatternBuilder {
  TogiIdentifierPatternBuilder {
    name,
    mut_token: None,
  }
}
pub struct TogiIdentifierPatternBuilder {
  name: TogiName,
  mut_token: Option<SyntaxToken>,
}
impl TogiIdentifierPatternBuilder {
  pub fn with_mut_token(mut self, mut_token: SyntaxToken) -> Self {
    self.mut_token = Some(mut_token);
    self
  }

  pub fn build(self) -> TogiIdentifierPattern {
    TogiIdentifierPattern::unwrap_cast(SyntaxNode::new_detached(
      TogiSyntaxKind::TOGI_IDENTIFIER_PATTERN,
      [
        self.mut_token.map(|token| SyntaxElement::Token(token)),
        Some(SyntaxElement::Node(self.name.into_syntax())),
      ],
    ))
  }
}
pub fn togi_if_expression(
  if_token: SyntaxToken,
  condition: AnyTogiIfCondition,
  then_branch: TogiBlockExpression,
) -> TogiIfExpressionBuilder {
  TogiIfExpressionBuilder {
    if_token,
    condition,
    then_branch,
    else_branch: None,
  }
}
pub struct TogiIfExpressionBuilder {
  if_token: SyntaxToken,
  condition: AnyTogiIfCondition,
  then_branch: TogiBlockExpression,
  else_branch: Option<TogiElseClause>,
}
impl TogiIfExpressionBuilder {
  pub fn with_else_branch(mut self, else_branch: TogiElseClause) -> Self {
    self.else_branch = Some(else_branch);
    self
  }

  pub fn build(self) -> TogiIfExpression {
    TogiIfExpression::unwrap_cast(SyntaxNode::new_detached(
      TogiSyntaxKind::TOGI_IF_EXPRESSION,
      [
        Some(SyntaxElement::Token(self.if_token)),
        Some(SyntaxElement::Node(self.condition.into_syntax())),
        Some(SyntaxElement::Node(self.then_branch.into_syntax())),
        self
          .else_branch
          .map(|token| SyntaxElement::Node(token.into_syntax())),
      ],
    ))
  }
}
pub fn togi_index_expression(
  object: AnyTogiExpression,
  l_brack_token: SyntaxToken,
  index: AnyTogiExpression,
  r_brack_token: SyntaxToken,
) -> TogiIndexExpression {
  TogiIndexExpression::unwrap_cast(SyntaxNode::new_detached(
    TogiSyntaxKind::TOGI_INDEX_EXPRESSION,
    [
      Some(SyntaxElement::Node(object.into_syntax())),
      Some(SyntaxElement::Token(l_brack_token)),
      Some(SyntaxElement::Node(index.into_syntax())),
      Some(SyntaxElement::Token(r_brack_token)),
    ],
  ))
}
pub fn togi_let_condition(
  let_token: SyntaxToken,
  pattern: AnyTogiPattern,
  eq_token: SyntaxToken,
  expression: AnyTogiExpression,
) -> TogiLetCondition {
  TogiLetCondition::unwrap_cast(SyntaxNode::new_detached(
    TogiSyntaxKind::TOGI_LET_CONDITION,
    [
      Some(SyntaxElement::Token(let_token)),
      Some(SyntaxElement::Node(pattern.into_syntax())),
      Some(SyntaxElement::Token(eq_token)),
      Some(SyntaxElement::Node(expression.into_syntax())),
    ],
  ))
}
pub fn togi_let_else_clause(
  else_token: SyntaxToken,
  body: TogiBlockExpression,
) -> TogiLetElseClause {
  TogiLetElseClause::unwrap_cast(SyntaxNode::new_detached(
    TogiSyntaxKind::TOGI_LET_ELSE_CLAUSE,
    [
      Some(SyntaxElement::Token(else_token)),
      Some(SyntaxElement::Node(body.into_syntax())),
    ],
  ))
}
pub fn togi_let_statement(
  let_token: SyntaxToken,
  pattern: AnyTogiPattern,
  eq_token: SyntaxToken,
  initializer: AnyTogiExpression,
) -> TogiLetStatementBuilder {
  TogiLetStatementBuilder {
    let_token,
    pattern,
    eq_token,
    initializer,
    type_annotation: None,
    else_clause: None,
  }
}
pub struct TogiLetStatementBuilder {
  let_token: SyntaxToken,
  pattern: AnyTogiPattern,
  eq_token: SyntaxToken,
  initializer: AnyTogiExpression,
  type_annotation: Option<TogiTypeAnnotation>,
  else_clause: Option<TogiLetElseClause>,
}
impl TogiLetStatementBuilder {
  pub fn with_type_annotation(mut self, type_annotation: TogiTypeAnnotation) -> Self {
    self.type_annotation = Some(type_annotation);
    self
  }

  pub fn with_else_clause(mut self, else_clause: TogiLetElseClause) -> Self {
    self.else_clause = Some(else_clause);
    self
  }

  pub fn build(self) -> TogiLetStatement {
    TogiLetStatement::unwrap_cast(SyntaxNode::new_detached(
      TogiSyntaxKind::TOGI_LET_STATEMENT,
      [
        Some(SyntaxElement::Token(self.let_token)),
        Some(SyntaxElement::Node(self.pattern.into_syntax())),
        self
          .type_annotation
          .map(|token| SyntaxElement::Node(token.into_syntax())),
        Some(SyntaxElement::Token(self.eq_token)),
        Some(SyntaxElement::Node(self.initializer.into_syntax())),
        self
          .else_clause
          .map(|token| SyntaxElement::Node(token.into_syntax())),
      ],
    ))
  }
}
pub fn togi_literal_pattern(value_token: SyntaxToken) -> TogiLiteralPatternBuilder {
  TogiLiteralPatternBuilder {
    value_token,
    minus_token: None,
  }
}
pub struct TogiLiteralPatternBuilder {
  value_token: SyntaxToken,
  minus_token: Option<SyntaxToken>,
}
impl TogiLiteralPatternBuilder {
  pub fn with_minus_token(mut self, minus_token: SyntaxToken) -> Self {
    self.minus_token = Some(minus_token);
    self
  }

  pub fn build(self) -> TogiLiteralPattern {
    TogiLiteralPattern::unwrap_cast(SyntaxNode::new_detached(
      TogiSyntaxKind::TOGI_LITERAL_PATTERN,
      [
        self.minus_token.map(|token| SyntaxElement::Token(token)),
        Some(SyntaxElement::Token(self.value_token)),
      ],
    ))
  }
}
pub fn togi_match_arm(
  pattern: AnyTogiPattern,
  fat_arrow_token: SyntaxToken,
  body: AnyTogiExpression,
) -> TogiMatchArmBuilder {
  TogiMatchArmBuilder {
    pattern,
    fat_arrow_token,
    body,
    guard: None,
    comma_token: None,
  }
}
pub struct TogiMatchArmBuilder {
  pattern: AnyTogiPattern,
  fat_arrow_token: SyntaxToken,
  body: AnyTogiExpression,
  guard: Option<TogiMatchGuard>,
  comma_token: Option<SyntaxToken>,
}
impl TogiMatchArmBuilder {
  pub fn with_guard(mut self, guard: TogiMatchGuard) -> Self {
    self.guard = Some(guard);
    self
  }

  pub fn with_comma_token(mut self, comma_token: SyntaxToken) -> Self {
    self.comma_token = Some(comma_token);
    self
  }

  pub fn build(self) -> TogiMatchArm {
    TogiMatchArm::unwrap_cast(SyntaxNode::new_detached(TogiSyntaxKind::TOGI_MATCH_ARM, [
      Some(SyntaxElement::Node(self.pattern.into_syntax())),
      self
        .guard
        .map(|token| SyntaxElement::Node(token.into_syntax())),
      Some(SyntaxElement::Token(self.fat_arrow_token)),
      Some(SyntaxElement::Node(self.body.into_syntax())),
      self.comma_token.map(|token| SyntaxElement::Token(token)),
    ]))
  }
}
pub fn togi_match_expression(
  match_token: SyntaxToken,
  subject: AnyTogiExpression,
  l_curly_token: SyntaxToken,
  arms: TogiMatchArmList,
  r_curly_token: SyntaxToken,
) -> TogiMatchExpression {
  TogiMatchExpression::unwrap_cast(SyntaxNode::new_detached(
    TogiSyntaxKind::TOGI_MATCH_EXPRESSION,
    [
      Some(SyntaxElement::Token(match_token)),
      Some(SyntaxElement::Node(subject.into_syntax())),
      Some(SyntaxElement::Token(l_curly_token)),
      Some(SyntaxElement::Node(arms.into_syntax())),
      Some(SyntaxElement::Token(r_curly_token)),
    ],
  ))
}
pub fn togi_match_guard(if_token: SyntaxToken, condition: AnyTogiExpression) -> TogiMatchGuard {
  TogiMatchGuard::unwrap_cast(SyntaxNode::new_detached(
    TogiSyntaxKind::TOGI_MATCH_GUARD,
    [
      Some(SyntaxElement::Token(if_token)),
      Some(SyntaxElement::Node(condition.into_syntax())),
    ],
  ))
}
pub fn togi_member_expression(
  object: AnyTogiExpression,
  dot_token: SyntaxToken,
  member: TogiName,
) -> TogiMemberExpressionBuilder {
  TogiMemberExpressionBuilder {
    object,
    dot_token,
    member,
    type_arguments: None,
  }
}
pub struct TogiMemberExpressionBuilder {
  object: AnyTogiExpression,
  dot_token: SyntaxToken,
  member: TogiName,
  type_arguments: Option<TogiTurbofish>,
}
impl TogiMemberExpressionBuilder {
  pub fn with_type_arguments(mut self, type_arguments: TogiTurbofish) -> Self {
    self.type_arguments = Some(type_arguments);
    self
  }

  pub fn build(self) -> TogiMemberExpression {
    TogiMemberExpression::unwrap_cast(SyntaxNode::new_detached(
      TogiSyntaxKind::TOGI_MEMBER_EXPRESSION,
      [
        Some(SyntaxElement::Node(self.object.into_syntax())),
        Some(SyntaxElement::Token(self.dot_token)),
        Some(SyntaxElement::Node(self.member.into_syntax())),
        self
          .type_arguments
          .map(|token| SyntaxElement::Node(token.into_syntax())),
      ],
    ))
  }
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
pub fn togi_named_argument(
  name: TogiName,
  colon_token: SyntaxToken,
  value: AnyTogiExpression,
) -> TogiNamedArgument {
  TogiNamedArgument::unwrap_cast(SyntaxNode::new_detached(
    TogiSyntaxKind::TOGI_NAMED_ARGUMENT,
    [
      Some(SyntaxElement::Node(name.into_syntax())),
      Some(SyntaxElement::Token(colon_token)),
      Some(SyntaxElement::Node(value.into_syntax())),
    ],
  ))
}
pub fn togi_new_expression(
  new_token: SyntaxToken,
  callee: AnyTogiExpression,
  arguments: TogiCallArguments,
) -> TogiNewExpression {
  TogiNewExpression::unwrap_cast(SyntaxNode::new_detached(
    TogiSyntaxKind::TOGI_NEW_EXPRESSION,
    [
      Some(SyntaxElement::Token(new_token)),
      Some(SyntaxElement::Node(callee.into_syntax())),
      Some(SyntaxElement::Node(arguments.into_syntax())),
    ],
  ))
}
pub fn togi_number_literal_expression(value_token: SyntaxToken) -> TogiNumberLiteralExpression {
  TogiNumberLiteralExpression::unwrap_cast(SyntaxNode::new_detached(
    TogiSyntaxKind::TOGI_NUMBER_LITERAL_EXPRESSION,
    [Some(SyntaxElement::Token(value_token))],
  ))
}
pub fn togi_parameter(name: TogiName) -> TogiParameterBuilder {
  TogiParameterBuilder {
    name,
    type_annotation: None,
  }
}
pub struct TogiParameterBuilder {
  name: TogiName,
  type_annotation: Option<TogiTypeAnnotation>,
}
impl TogiParameterBuilder {
  pub fn with_type_annotation(mut self, type_annotation: TogiTypeAnnotation) -> Self {
    self.type_annotation = Some(type_annotation);
    self
  }

  pub fn build(self) -> TogiParameter {
    TogiParameter::unwrap_cast(SyntaxNode::new_detached(TogiSyntaxKind::TOGI_PARAMETER, [
      Some(SyntaxElement::Node(self.name.into_syntax())),
      self
        .type_annotation
        .map(|token| SyntaxElement::Node(token.into_syntax())),
    ]))
  }
}
pub fn togi_parameters(
  l_paren_token: SyntaxToken,
  items: TogiParameterList,
  r_paren_token: SyntaxToken,
) -> TogiParameters {
  TogiParameters::unwrap_cast(SyntaxNode::new_detached(TogiSyntaxKind::TOGI_PARAMETERS, [
    Some(SyntaxElement::Token(l_paren_token)),
    Some(SyntaxElement::Node(items.into_syntax())),
    Some(SyntaxElement::Token(r_paren_token)),
  ]))
}
pub fn togi_parenthesized_expression(
  l_paren_token: SyntaxToken,
  expression: AnyTogiExpression,
  r_paren_token: SyntaxToken,
) -> TogiParenthesizedExpression {
  TogiParenthesizedExpression::unwrap_cast(SyntaxNode::new_detached(
    TogiSyntaxKind::TOGI_PARENTHESIZED_EXPRESSION,
    [
      Some(SyntaxElement::Token(l_paren_token)),
      Some(SyntaxElement::Node(expression.into_syntax())),
      Some(SyntaxElement::Token(r_paren_token)),
    ],
  ))
}
pub fn togi_path_expression(segments: TogiPathSegmentList) -> TogiPathExpressionBuilder {
  TogiPathExpressionBuilder {
    segments,
    type_arguments: None,
  }
}
pub struct TogiPathExpressionBuilder {
  segments: TogiPathSegmentList,
  type_arguments: Option<TogiTurbofish>,
}
impl TogiPathExpressionBuilder {
  pub fn with_type_arguments(mut self, type_arguments: TogiTurbofish) -> Self {
    self.type_arguments = Some(type_arguments);
    self
  }

  pub fn build(self) -> TogiPathExpression {
    TogiPathExpression::unwrap_cast(SyntaxNode::new_detached(
      TogiSyntaxKind::TOGI_PATH_EXPRESSION,
      [
        Some(SyntaxElement::Node(self.segments.into_syntax())),
        self
          .type_arguments
          .map(|token| SyntaxElement::Node(token.into_syntax())),
      ],
    ))
  }
}
pub fn togi_pipe_expression(
  left: AnyTogiExpression,
  pipe_gt_token: SyntaxToken,
  right: AnyTogiExpression,
) -> TogiPipeExpression {
  TogiPipeExpression::unwrap_cast(SyntaxNode::new_detached(
    TogiSyntaxKind::TOGI_PIPE_EXPRESSION,
    [
      Some(SyntaxElement::Node(left.into_syntax())),
      Some(SyntaxElement::Token(pipe_gt_token)),
      Some(SyntaxElement::Node(right.into_syntax())),
    ],
  ))
}
pub fn togi_propagate_expression(
  argument: AnyTogiExpression,
  question_token: SyntaxToken,
) -> TogiPropagateExpression {
  TogiPropagateExpression::unwrap_cast(SyntaxNode::new_detached(
    TogiSyntaxKind::TOGI_PROPAGATE_EXPRESSION,
    [
      Some(SyntaxElement::Node(argument.into_syntax())),
      Some(SyntaxElement::Token(question_token)),
    ],
  ))
}
pub fn togi_range_expression(
  start: AnyTogiExpression,
  dot2_token: SyntaxToken,
  end: AnyTogiExpression,
) -> TogiRangeExpression {
  TogiRangeExpression::unwrap_cast(SyntaxNode::new_detached(
    TogiSyntaxKind::TOGI_RANGE_EXPRESSION,
    [
      Some(SyntaxElement::Node(start.into_syntax())),
      Some(SyntaxElement::Token(dot2_token)),
      Some(SyntaxElement::Node(end.into_syntax())),
    ],
  ))
}
pub fn togi_record_expression(
  l_curly_token: SyntaxToken,
  members: TogiRecordMemberList,
  r_curly_token: SyntaxToken,
) -> TogiRecordExpression {
  TogiRecordExpression::unwrap_cast(SyntaxNode::new_detached(
    TogiSyntaxKind::TOGI_RECORD_EXPRESSION,
    [
      Some(SyntaxElement::Token(l_curly_token)),
      Some(SyntaxElement::Node(members.into_syntax())),
      Some(SyntaxElement::Token(r_curly_token)),
    ],
  ))
}
pub fn togi_record_field(
  key: AnyTogiRecordKey,
  colon_token: SyntaxToken,
  value: AnyTogiExpression,
) -> TogiRecordField {
  TogiRecordField::unwrap_cast(SyntaxNode::new_detached(
    TogiSyntaxKind::TOGI_RECORD_FIELD,
    [
      Some(SyntaxElement::Node(key.into_syntax())),
      Some(SyntaxElement::Token(colon_token)),
      Some(SyntaxElement::Node(value.into_syntax())),
    ],
  ))
}
pub fn togi_record_pattern(
  l_curly_token: SyntaxToken,
  fields: TogiRecordPatternFieldList,
  r_curly_token: SyntaxToken,
) -> TogiRecordPattern {
  TogiRecordPattern::unwrap_cast(SyntaxNode::new_detached(
    TogiSyntaxKind::TOGI_RECORD_PATTERN,
    [
      Some(SyntaxElement::Token(l_curly_token)),
      Some(SyntaxElement::Node(fields.into_syntax())),
      Some(SyntaxElement::Token(r_curly_token)),
    ],
  ))
}
pub fn togi_record_pattern_field(
  key: AnyTogiRecordKey,
  colon_token: SyntaxToken,
  pattern: AnyTogiPattern,
) -> TogiRecordPatternField {
  TogiRecordPatternField::unwrap_cast(SyntaxNode::new_detached(
    TogiSyntaxKind::TOGI_RECORD_PATTERN_FIELD,
    [
      Some(SyntaxElement::Node(key.into_syntax())),
      Some(SyntaxElement::Token(colon_token)),
      Some(SyntaxElement::Node(pattern.into_syntax())),
    ],
  ))
}
pub fn togi_reference_type(names: TogiTypeNameList) -> TogiReferenceTypeBuilder {
  TogiReferenceTypeBuilder {
    names,
    type_arguments: None,
  }
}
pub struct TogiReferenceTypeBuilder {
  names: TogiTypeNameList,
  type_arguments: Option<TogiTypeArguments>,
}
impl TogiReferenceTypeBuilder {
  pub fn with_type_arguments(mut self, type_arguments: TogiTypeArguments) -> Self {
    self.type_arguments = Some(type_arguments);
    self
  }

  pub fn build(self) -> TogiReferenceType {
    TogiReferenceType::unwrap_cast(SyntaxNode::new_detached(
      TogiSyntaxKind::TOGI_REFERENCE_TYPE,
      [
        Some(SyntaxElement::Node(self.names.into_syntax())),
        self
          .type_arguments
          .map(|token| SyntaxElement::Node(token.into_syntax())),
      ],
    ))
  }
}
pub fn togi_rest_pattern(dot2_token: SyntaxToken) -> TogiRestPattern {
  TogiRestPattern::unwrap_cast(SyntaxNode::new_detached(
    TogiSyntaxKind::TOGI_REST_PATTERN,
    [Some(SyntaxElement::Token(dot2_token))],
  ))
}
pub fn togi_return_statement(return_token: SyntaxToken) -> TogiReturnStatementBuilder {
  TogiReturnStatementBuilder {
    return_token,
    value: None,
  }
}
pub struct TogiReturnStatementBuilder {
  return_token: SyntaxToken,
  value: Option<AnyTogiExpression>,
}
impl TogiReturnStatementBuilder {
  pub fn with_value(mut self, value: AnyTogiExpression) -> Self {
    self.value = Some(value);
    self
  }

  pub fn build(self) -> TogiReturnStatement {
    TogiReturnStatement::unwrap_cast(SyntaxNode::new_detached(
      TogiSyntaxKind::TOGI_RETURN_STATEMENT,
      [
        Some(SyntaxElement::Token(self.return_token)),
        self
          .value
          .map(|token| SyntaxElement::Node(token.into_syntax())),
      ],
    ))
  }
}
pub fn togi_self(self_token: SyntaxToken) -> TogiSelf {
  TogiSelf::unwrap_cast(SyntaxNode::new_detached(TogiSyntaxKind::TOGI_SELF, [Some(
    SyntaxElement::Token(self_token),
  )]))
}
pub fn togi_shorthand_record_field(name: TogiName) -> TogiShorthandRecordField {
  TogiShorthandRecordField::unwrap_cast(SyntaxNode::new_detached(
    TogiSyntaxKind::TOGI_SHORTHAND_RECORD_FIELD,
    [Some(SyntaxElement::Node(name.into_syntax()))],
  ))
}
pub fn togi_string_literal_expression(value_token: SyntaxToken) -> TogiStringLiteralExpression {
  TogiStringLiteralExpression::unwrap_cast(SyntaxNode::new_detached(
    TogiSyntaxKind::TOGI_STRING_LITERAL_EXPRESSION,
    [Some(SyntaxElement::Token(value_token))],
  ))
}
pub fn togi_template_element(
  expression: AnyTogiExpression,
  chunk_token: SyntaxToken,
) -> TogiTemplateElement {
  TogiTemplateElement::unwrap_cast(SyntaxNode::new_detached(
    TogiSyntaxKind::TOGI_TEMPLATE_ELEMENT,
    [
      Some(SyntaxElement::Node(expression.into_syntax())),
      Some(SyntaxElement::Token(chunk_token)),
    ],
  ))
}
pub fn togi_template_expression(
  head_token: SyntaxToken,
  elements: TogiTemplateElementList,
) -> TogiTemplateExpression {
  TogiTemplateExpression::unwrap_cast(SyntaxNode::new_detached(
    TogiSyntaxKind::TOGI_TEMPLATE_EXPRESSION,
    [
      Some(SyntaxElement::Token(head_token)),
      Some(SyntaxElement::Node(elements.into_syntax())),
    ],
  ))
}
pub fn togi_try_expression(
  argument: AnyTogiExpression,
  dot_token: SyntaxToken,
  try_token: SyntaxToken,
) -> TogiTryExpression {
  TogiTryExpression::unwrap_cast(SyntaxNode::new_detached(
    TogiSyntaxKind::TOGI_TRY_EXPRESSION,
    [
      Some(SyntaxElement::Node(argument.into_syntax())),
      Some(SyntaxElement::Token(dot_token)),
      Some(SyntaxElement::Token(try_token)),
    ],
  ))
}
pub fn togi_tuple_expression(
  l_paren_token: SyntaxToken,
  elements: TogiTupleElementList,
  r_paren_token: SyntaxToken,
) -> TogiTupleExpression {
  TogiTupleExpression::unwrap_cast(SyntaxNode::new_detached(
    TogiSyntaxKind::TOGI_TUPLE_EXPRESSION,
    [
      Some(SyntaxElement::Token(l_paren_token)),
      Some(SyntaxElement::Node(elements.into_syntax())),
      Some(SyntaxElement::Token(r_paren_token)),
    ],
  ))
}
pub fn togi_tuple_pattern(
  l_paren_token: SyntaxToken,
  elements: TogiPatternList,
  r_paren_token: SyntaxToken,
) -> TogiTuplePattern {
  TogiTuplePattern::unwrap_cast(SyntaxNode::new_detached(
    TogiSyntaxKind::TOGI_TUPLE_PATTERN,
    [
      Some(SyntaxElement::Token(l_paren_token)),
      Some(SyntaxElement::Node(elements.into_syntax())),
      Some(SyntaxElement::Token(r_paren_token)),
    ],
  ))
}
pub fn togi_turbofish(colon2_token: SyntaxToken, arguments: TogiTypeArguments) -> TogiTurbofish {
  TogiTurbofish::unwrap_cast(SyntaxNode::new_detached(TogiSyntaxKind::TOGI_TURBOFISH, [
    Some(SyntaxElement::Token(colon2_token)),
    Some(SyntaxElement::Node(arguments.into_syntax())),
  ]))
}
pub fn togi_type_annotation(colon_token: SyntaxToken, ty: AnyTogiType) -> TogiTypeAnnotation {
  TogiTypeAnnotation::unwrap_cast(SyntaxNode::new_detached(
    TogiSyntaxKind::TOGI_TYPE_ANNOTATION,
    [
      Some(SyntaxElement::Token(colon_token)),
      Some(SyntaxElement::Node(ty.into_syntax())),
    ],
  ))
}
pub fn togi_type_arguments(
  l_angle_token: SyntaxToken,
  items: TogiTypeArgumentList,
  r_angle_token: SyntaxToken,
) -> TogiTypeArguments {
  TogiTypeArguments::unwrap_cast(SyntaxNode::new_detached(
    TogiSyntaxKind::TOGI_TYPE_ARGUMENTS,
    [
      Some(SyntaxElement::Token(l_angle_token)),
      Some(SyntaxElement::Node(items.into_syntax())),
      Some(SyntaxElement::Token(r_angle_token)),
    ],
  ))
}
pub fn togi_unary_expression(
  operator_token: SyntaxToken,
  argument: AnyTogiExpression,
) -> TogiUnaryExpression {
  TogiUnaryExpression::unwrap_cast(SyntaxNode::new_detached(
    TogiSyntaxKind::TOGI_UNARY_EXPRESSION,
    [
      Some(SyntaxElement::Token(operator_token)),
      Some(SyntaxElement::Node(argument.into_syntax())),
    ],
  ))
}
pub fn togi_variant_pattern(segments: TogiPathSegmentList) -> TogiVariantPatternBuilder {
  TogiVariantPatternBuilder {
    segments,
    arguments: None,
  }
}
pub struct TogiVariantPatternBuilder {
  segments: TogiPathSegmentList,
  arguments: Option<TogiVariantPatternArguments>,
}
impl TogiVariantPatternBuilder {
  pub fn with_arguments(mut self, arguments: TogiVariantPatternArguments) -> Self {
    self.arguments = Some(arguments);
    self
  }

  pub fn build(self) -> TogiVariantPattern {
    TogiVariantPattern::unwrap_cast(SyntaxNode::new_detached(
      TogiSyntaxKind::TOGI_VARIANT_PATTERN,
      [
        Some(SyntaxElement::Node(self.segments.into_syntax())),
        self
          .arguments
          .map(|token| SyntaxElement::Node(token.into_syntax())),
      ],
    ))
  }
}
pub fn togi_variant_pattern_arguments(
  l_paren_token: SyntaxToken,
  fields: TogiVariantPatternFieldList,
  r_paren_token: SyntaxToken,
) -> TogiVariantPatternArguments {
  TogiVariantPatternArguments::unwrap_cast(SyntaxNode::new_detached(
    TogiSyntaxKind::TOGI_VARIANT_PATTERN_ARGUMENTS,
    [
      Some(SyntaxElement::Token(l_paren_token)),
      Some(SyntaxElement::Node(fields.into_syntax())),
      Some(SyntaxElement::Token(r_paren_token)),
    ],
  ))
}
pub fn togi_variant_pattern_field(
  name: TogiName,
  colon_token: SyntaxToken,
  pattern: AnyTogiPattern,
) -> TogiVariantPatternField {
  TogiVariantPatternField::unwrap_cast(SyntaxNode::new_detached(
    TogiSyntaxKind::TOGI_VARIANT_PATTERN_FIELD,
    [
      Some(SyntaxElement::Node(name.into_syntax())),
      Some(SyntaxElement::Token(colon_token)),
      Some(SyntaxElement::Node(pattern.into_syntax())),
    ],
  ))
}
pub fn togi_wildcard_pattern(value_token: SyntaxToken) -> TogiWildcardPattern {
  TogiWildcardPattern::unwrap_cast(SyntaxNode::new_detached(
    TogiSyntaxKind::TOGI_WILDCARD_PATTERN,
    [Some(SyntaxElement::Token(value_token))],
  ))
}
pub fn togi_argument_list<I, S>(items: I, separators: S) -> TogiArgumentList
where
  I: IntoIterator<Item = AnyTogiArgument>,
  I::IntoIter: ExactSizeIterator,
  S: IntoIterator<Item = TogiSyntaxToken>,
  S::IntoIter: ExactSizeIterator,
{
  let mut items = items.into_iter();
  let mut separators = separators.into_iter();
  let length = items.len() + separators.len();
  TogiArgumentList::unwrap_cast(SyntaxNode::new_detached(
    TogiSyntaxKind::TOGI_ARGUMENT_LIST,
    (0 .. length).map(|index| {
      if index % 2 == 0 {
        Some(items.next()?.into_syntax().into())
      } else {
        Some(separators.next()?.into())
      }
    }),
  ))
}
pub fn togi_array_element_list<I, S>(items: I, separators: S) -> TogiArrayElementList
where
  I: IntoIterator<Item = AnyTogiExpression>,
  I::IntoIter: ExactSizeIterator,
  S: IntoIterator<Item = TogiSyntaxToken>,
  S::IntoIter: ExactSizeIterator,
{
  let mut items = items.into_iter();
  let mut separators = separators.into_iter();
  let length = items.len() + separators.len();
  TogiArrayElementList::unwrap_cast(SyntaxNode::new_detached(
    TogiSyntaxKind::TOGI_ARRAY_ELEMENT_LIST,
    (0 .. length).map(|index| {
      if index % 2 == 0 {
        Some(items.next()?.into_syntax().into())
      } else {
        Some(separators.next()?.into())
      }
    }),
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
pub fn togi_match_arm_list<I>(items: I) -> TogiMatchArmList
where
  I: IntoIterator<Item = AnyTogiMatchArm>,
  I::IntoIter: ExactSizeIterator,
{
  TogiMatchArmList::unwrap_cast(SyntaxNode::new_detached(
    TogiSyntaxKind::TOGI_MATCH_ARM_LIST,
    items
      .into_iter()
      .map(|item| Some(item.into_syntax().into())),
  ))
}
pub fn togi_parameter_list<I, S>(items: I, separators: S) -> TogiParameterList
where
  I: IntoIterator<Item = TogiParameter>,
  I::IntoIter: ExactSizeIterator,
  S: IntoIterator<Item = TogiSyntaxToken>,
  S::IntoIter: ExactSizeIterator,
{
  let mut items = items.into_iter();
  let mut separators = separators.into_iter();
  let length = items.len() + separators.len();
  TogiParameterList::unwrap_cast(SyntaxNode::new_detached(
    TogiSyntaxKind::TOGI_PARAMETER_LIST,
    (0 .. length).map(|index| {
      if index % 2 == 0 {
        Some(items.next()?.into_syntax().into())
      } else {
        Some(separators.next()?.into())
      }
    }),
  ))
}
pub fn togi_path_segment_list<I, S>(items: I, separators: S) -> TogiPathSegmentList
where
  I: IntoIterator<Item = AnyTogiPathSegment>,
  I::IntoIter: ExactSizeIterator,
  S: IntoIterator<Item = TogiSyntaxToken>,
  S::IntoIter: ExactSizeIterator,
{
  let mut items = items.into_iter();
  let mut separators = separators.into_iter();
  let length = items.len() + separators.len();
  TogiPathSegmentList::unwrap_cast(SyntaxNode::new_detached(
    TogiSyntaxKind::TOGI_PATH_SEGMENT_LIST,
    (0 .. length).map(|index| {
      if index % 2 == 0 {
        Some(items.next()?.into_syntax().into())
      } else {
        Some(separators.next()?.into())
      }
    }),
  ))
}
pub fn togi_pattern_list<I, S>(items: I, separators: S) -> TogiPatternList
where
  I: IntoIterator<Item = AnyTogiPattern>,
  I::IntoIter: ExactSizeIterator,
  S: IntoIterator<Item = TogiSyntaxToken>,
  S::IntoIter: ExactSizeIterator,
{
  let mut items = items.into_iter();
  let mut separators = separators.into_iter();
  let length = items.len() + separators.len();
  TogiPatternList::unwrap_cast(SyntaxNode::new_detached(
    TogiSyntaxKind::TOGI_PATTERN_LIST,
    (0 .. length).map(|index| {
      if index % 2 == 0 {
        Some(items.next()?.into_syntax().into())
      } else {
        Some(separators.next()?.into())
      }
    }),
  ))
}
pub fn togi_record_member_list<I, S>(items: I, separators: S) -> TogiRecordMemberList
where
  I: IntoIterator<Item = AnyTogiRecordMember>,
  I::IntoIter: ExactSizeIterator,
  S: IntoIterator<Item = TogiSyntaxToken>,
  S::IntoIter: ExactSizeIterator,
{
  let mut items = items.into_iter();
  let mut separators = separators.into_iter();
  let length = items.len() + separators.len();
  TogiRecordMemberList::unwrap_cast(SyntaxNode::new_detached(
    TogiSyntaxKind::TOGI_RECORD_MEMBER_LIST,
    (0 .. length).map(|index| {
      if index % 2 == 0 {
        Some(items.next()?.into_syntax().into())
      } else {
        Some(separators.next()?.into())
      }
    }),
  ))
}
pub fn togi_record_pattern_field_list<I, S>(items: I, separators: S) -> TogiRecordPatternFieldList
where
  I: IntoIterator<Item = AnyTogiRecordPatternField>,
  I::IntoIter: ExactSizeIterator,
  S: IntoIterator<Item = TogiSyntaxToken>,
  S::IntoIter: ExactSizeIterator,
{
  let mut items = items.into_iter();
  let mut separators = separators.into_iter();
  let length = items.len() + separators.len();
  TogiRecordPatternFieldList::unwrap_cast(SyntaxNode::new_detached(
    TogiSyntaxKind::TOGI_RECORD_PATTERN_FIELD_LIST,
    (0 .. length).map(|index| {
      if index % 2 == 0 {
        Some(items.next()?.into_syntax().into())
      } else {
        Some(separators.next()?.into())
      }
    }),
  ))
}
pub fn togi_statement_list<I>(items: I) -> TogiStatementList
where
  I: IntoIterator<Item = AnyTogiStatement>,
  I::IntoIter: ExactSizeIterator,
{
  TogiStatementList::unwrap_cast(SyntaxNode::new_detached(
    TogiSyntaxKind::TOGI_STATEMENT_LIST,
    items
      .into_iter()
      .map(|item| Some(item.into_syntax().into())),
  ))
}
pub fn togi_template_element_list<I>(items: I) -> TogiTemplateElementList
where
  I: IntoIterator<Item = TogiTemplateElement>,
  I::IntoIter: ExactSizeIterator,
{
  TogiTemplateElementList::unwrap_cast(SyntaxNode::new_detached(
    TogiSyntaxKind::TOGI_TEMPLATE_ELEMENT_LIST,
    items
      .into_iter()
      .map(|item| Some(item.into_syntax().into())),
  ))
}
pub fn togi_tuple_element_list<I, S>(items: I, separators: S) -> TogiTupleElementList
where
  I: IntoIterator<Item = AnyTogiExpression>,
  I::IntoIter: ExactSizeIterator,
  S: IntoIterator<Item = TogiSyntaxToken>,
  S::IntoIter: ExactSizeIterator,
{
  let mut items = items.into_iter();
  let mut separators = separators.into_iter();
  let length = items.len() + separators.len();
  TogiTupleElementList::unwrap_cast(SyntaxNode::new_detached(
    TogiSyntaxKind::TOGI_TUPLE_ELEMENT_LIST,
    (0 .. length).map(|index| {
      if index % 2 == 0 {
        Some(items.next()?.into_syntax().into())
      } else {
        Some(separators.next()?.into())
      }
    }),
  ))
}
pub fn togi_type_argument_list<I, S>(items: I, separators: S) -> TogiTypeArgumentList
where
  I: IntoIterator<Item = AnyTogiType>,
  I::IntoIter: ExactSizeIterator,
  S: IntoIterator<Item = TogiSyntaxToken>,
  S::IntoIter: ExactSizeIterator,
{
  let mut items = items.into_iter();
  let mut separators = separators.into_iter();
  let length = items.len() + separators.len();
  TogiTypeArgumentList::unwrap_cast(SyntaxNode::new_detached(
    TogiSyntaxKind::TOGI_TYPE_ARGUMENT_LIST,
    (0 .. length).map(|index| {
      if index % 2 == 0 {
        Some(items.next()?.into_syntax().into())
      } else {
        Some(separators.next()?.into())
      }
    }),
  ))
}
pub fn togi_type_name_list<I, S>(items: I, separators: S) -> TogiTypeNameList
where
  I: IntoIterator<Item = TogiName>,
  I::IntoIter: ExactSizeIterator,
  S: IntoIterator<Item = TogiSyntaxToken>,
  S::IntoIter: ExactSizeIterator,
{
  let mut items = items.into_iter();
  let mut separators = separators.into_iter();
  let length = items.len() + separators.len();
  TogiTypeNameList::unwrap_cast(SyntaxNode::new_detached(
    TogiSyntaxKind::TOGI_TYPE_NAME_LIST,
    (0 .. length).map(|index| {
      if index % 2 == 0 {
        Some(items.next()?.into_syntax().into())
      } else {
        Some(separators.next()?.into())
      }
    }),
  ))
}
pub fn togi_variant_pattern_field_list<I, S>(items: I, separators: S) -> TogiVariantPatternFieldList
where
  I: IntoIterator<Item = AnyTogiVariantPatternField>,
  I::IntoIter: ExactSizeIterator,
  S: IntoIterator<Item = TogiSyntaxToken>,
  S::IntoIter: ExactSizeIterator,
{
  let mut items = items.into_iter();
  let mut separators = separators.into_iter();
  let length = items.len() + separators.len();
  TogiVariantPatternFieldList::unwrap_cast(SyntaxNode::new_detached(
    TogiSyntaxKind::TOGI_VARIANT_PATTERN_FIELD_LIST,
    (0 .. length).map(|index| {
      if index % 2 == 0 {
        Some(items.next()?.into_syntax().into())
      } else {
        Some(separators.next()?.into())
      }
    }),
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
pub fn togi_bogus_match_arm<I>(slots: I) -> TogiBogusMatchArm
where
  I: IntoIterator<Item = Option<SyntaxElement>>,
  I::IntoIter: ExactSizeIterator,
{
  TogiBogusMatchArm::unwrap_cast(SyntaxNode::new_detached(
    TogiSyntaxKind::TOGI_BOGUS_MATCH_ARM,
    slots,
  ))
}
pub fn togi_bogus_pattern<I>(slots: I) -> TogiBogusPattern
where
  I: IntoIterator<Item = Option<SyntaxElement>>,
  I::IntoIter: ExactSizeIterator,
{
  TogiBogusPattern::unwrap_cast(SyntaxNode::new_detached(
    TogiSyntaxKind::TOGI_BOGUS_PATTERN,
    slots,
  ))
}
pub fn togi_bogus_statement<I>(slots: I) -> TogiBogusStatement
where
  I: IntoIterator<Item = Option<SyntaxElement>>,
  I::IntoIter: ExactSizeIterator,
{
  TogiBogusStatement::unwrap_cast(SyntaxNode::new_detached(
    TogiSyntaxKind::TOGI_BOGUS_STATEMENT,
    slots,
  ))
}
pub fn togi_bogus_type<I>(slots: I) -> TogiBogusType
where
  I: IntoIterator<Item = Option<SyntaxElement>>,
  I::IntoIter: ExactSizeIterator,
{
  TogiBogusType::unwrap_cast(SyntaxNode::new_detached(
    TogiSyntaxKind::TOGI_BOGUS_TYPE,
    slots,
  ))
}
