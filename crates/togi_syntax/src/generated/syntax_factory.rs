use biome_rowan::{
  AstNode,
  ParsedChildren,
  RawNodeSlots,
  RawSyntaxNode,
  SyntaxFactory,
  SyntaxKind,
};

use crate::{TogiSyntaxKind, TogiSyntaxKind::*, *};
#[derive(Debug)]
pub struct TogiSyntaxFactory;
impl SyntaxFactory for TogiSyntaxFactory {
  type Kind = TogiSyntaxKind;

  #[expect(unused_mut)]
  fn make_syntax(
    kind: Self::Kind,
    children: ParsedChildren<Self::Kind>,
  ) -> RawSyntaxNode<Self::Kind> {
    match kind {
      TOGI_BOGUS
      | TOGI_BOGUS_EXPRESSION
      | TOGI_BOGUS_ITEM
      | TOGI_BOGUS_PATTERN
      | TOGI_BOGUS_STATEMENT
      | TOGI_BOGUS_TYPE => RawSyntaxNode::new(kind, children.into_iter().map(Some)),
      TOGI_ARRAY_EXPRESSION => {
        let mut elements = (&children).into_iter();
        let mut slots: RawNodeSlots<3usize> = RawNodeSlots::default();
        let mut current_element = elements.next();
        if let Some(element) = &current_element {
          if element.kind() == T!['['] {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if let Some(element) = &current_element {
          if TogiArrayElementList::can_cast(element.kind()) {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if let Some(element) = &current_element {
          if element.kind() == T![']'] {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if current_element.is_some() {
          return RawSyntaxNode::new(
            TOGI_ARRAY_EXPRESSION.to_bogus(),
            children.into_iter().map(Some),
          );
        }
        slots.into_node(TOGI_ARRAY_EXPRESSION, children)
      },
      TOGI_ASSIGNMENT_STATEMENT => {
        let mut elements = (&children).into_iter();
        let mut slots: RawNodeSlots<3usize> = RawNodeSlots::default();
        let mut current_element = elements.next();
        if let Some(element) = &current_element {
          if AnyTogiExpression::can_cast(element.kind()) {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if let Some(element) = &current_element {
          if element.kind() == T ! [=] {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if let Some(element) = &current_element {
          if AnyTogiExpression::can_cast(element.kind()) {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if current_element.is_some() {
          return RawSyntaxNode::new(
            TOGI_ASSIGNMENT_STATEMENT.to_bogus(),
            children.into_iter().map(Some),
          );
        }
        slots.into_node(TOGI_ASSIGNMENT_STATEMENT, children)
      },
      TOGI_AWAIT_EXPRESSION => {
        let mut elements = (&children).into_iter();
        let mut slots: RawNodeSlots<3usize> = RawNodeSlots::default();
        let mut current_element = elements.next();
        if let Some(element) = &current_element {
          if AnyTogiExpression::can_cast(element.kind()) {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if let Some(element) = &current_element {
          if element.kind() == T ! [.] {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if let Some(element) = &current_element {
          if element.kind() == T![await] {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if current_element.is_some() {
          return RawSyntaxNode::new(
            TOGI_AWAIT_EXPRESSION.to_bogus(),
            children.into_iter().map(Some),
          );
        }
        slots.into_node(TOGI_AWAIT_EXPRESSION, children)
      },
      TOGI_BINARY_EXPRESSION => {
        let mut elements = (&children).into_iter();
        let mut slots: RawNodeSlots<3usize> = RawNodeSlots::default();
        let mut current_element = elements.next();
        if let Some(element) = &current_element {
          if AnyTogiExpression::can_cast(element.kind()) {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if let Some(element) = &current_element {
          if matches!(
            element.kind(),
            T ! [*]
              | T ! [/]
              | T ! [%]
              | T ! [+]
              | T ! [-]
              | T ! [<]
              | T ! [>]
              | T ! [<=]
              | T ! [>=]
              | T ! [==]
              | T ! [!=]
              | T ! [&&]
              | T ! [||]
          ) {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if let Some(element) = &current_element {
          if AnyTogiExpression::can_cast(element.kind()) {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if current_element.is_some() {
          return RawSyntaxNode::new(
            TOGI_BINARY_EXPRESSION.to_bogus(),
            children.into_iter().map(Some),
          );
        }
        slots.into_node(TOGI_BINARY_EXPRESSION, children)
      },
      TOGI_BLOCK_EXPRESSION => {
        let mut elements = (&children).into_iter();
        let mut slots: RawNodeSlots<3usize> = RawNodeSlots::default();
        let mut current_element = elements.next();
        if let Some(element) = &current_element {
          if element.kind() == T!['{'] {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if let Some(element) = &current_element {
          if TogiStatementList::can_cast(element.kind()) {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if let Some(element) = &current_element {
          if element.kind() == T!['}'] {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if current_element.is_some() {
          return RawSyntaxNode::new(
            TOGI_BLOCK_EXPRESSION.to_bogus(),
            children.into_iter().map(Some),
          );
        }
        slots.into_node(TOGI_BLOCK_EXPRESSION, children)
      },
      TOGI_BOOLEAN_LITERAL_EXPRESSION => {
        let mut elements = (&children).into_iter();
        let mut slots: RawNodeSlots<1usize> = RawNodeSlots::default();
        let mut current_element = elements.next();
        if let Some(element) = &current_element {
          if matches!(element.kind(), T![true] | T![false]) {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if current_element.is_some() {
          return RawSyntaxNode::new(
            TOGI_BOOLEAN_LITERAL_EXPRESSION.to_bogus(),
            children.into_iter().map(Some),
          );
        }
        slots.into_node(TOGI_BOOLEAN_LITERAL_EXPRESSION, children)
      },
      TOGI_CALL_ARGUMENTS => {
        let mut elements = (&children).into_iter();
        let mut slots: RawNodeSlots<3usize> = RawNodeSlots::default();
        let mut current_element = elements.next();
        if let Some(element) = &current_element {
          if element.kind() == T!['('] {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if let Some(element) = &current_element {
          if TogiArgumentList::can_cast(element.kind()) {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if let Some(element) = &current_element {
          if element.kind() == T![')'] {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if current_element.is_some() {
          return RawSyntaxNode::new(
            TOGI_CALL_ARGUMENTS.to_bogus(),
            children.into_iter().map(Some),
          );
        }
        slots.into_node(TOGI_CALL_ARGUMENTS, children)
      },
      TOGI_CALL_EXPRESSION => {
        let mut elements = (&children).into_iter();
        let mut slots: RawNodeSlots<2usize> = RawNodeSlots::default();
        let mut current_element = elements.next();
        if let Some(element) = &current_element {
          if AnyTogiExpression::can_cast(element.kind()) {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if let Some(element) = &current_element {
          if TogiCallArguments::can_cast(element.kind()) {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if current_element.is_some() {
          return RawSyntaxNode::new(
            TOGI_CALL_EXPRESSION.to_bogus(),
            children.into_iter().map(Some),
          );
        }
        slots.into_node(TOGI_CALL_EXPRESSION, children)
      },
      TOGI_CLOSURE_EXPRESSION => {
        let mut elements = (&children).into_iter();
        let mut slots: RawNodeSlots<3usize> = RawNodeSlots::default();
        let mut current_element = elements.next();
        if let Some(element) = &current_element {
          if element.kind() == T![fn] {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if let Some(element) = &current_element {
          if TogiParameters::can_cast(element.kind()) {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if let Some(element) = &current_element {
          if AnyTogiFunctionBody::can_cast(element.kind()) {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if current_element.is_some() {
          return RawSyntaxNode::new(
            TOGI_CLOSURE_EXPRESSION.to_bogus(),
            children.into_iter().map(Some),
          );
        }
        slots.into_node(TOGI_CLOSURE_EXPRESSION, children)
      },
      TOGI_ELSE_CLAUSE => {
        let mut elements = (&children).into_iter();
        let mut slots: RawNodeSlots<2usize> = RawNodeSlots::default();
        let mut current_element = elements.next();
        if let Some(element) = &current_element {
          if element.kind() == T![else] {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if let Some(element) = &current_element {
          if AnyTogiElseBody::can_cast(element.kind()) {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if current_element.is_some() {
          return RawSyntaxNode::new(TOGI_ELSE_CLAUSE.to_bogus(), children.into_iter().map(Some));
        }
        slots.into_node(TOGI_ELSE_CLAUSE, children)
      },
      TOGI_EXPRESSION_BODY => {
        let mut elements = (&children).into_iter();
        let mut slots: RawNodeSlots<2usize> = RawNodeSlots::default();
        let mut current_element = elements.next();
        if let Some(element) = &current_element {
          if element.kind() == T ! [=] {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if let Some(element) = &current_element {
          if AnyTogiExpression::can_cast(element.kind()) {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if current_element.is_some() {
          return RawSyntaxNode::new(
            TOGI_EXPRESSION_BODY.to_bogus(),
            children.into_iter().map(Some),
          );
        }
        slots.into_node(TOGI_EXPRESSION_BODY, children)
      },
      TOGI_EXPRESSION_CONDITION => {
        let mut elements = (&children).into_iter();
        let mut slots: RawNodeSlots<1usize> = RawNodeSlots::default();
        let mut current_element = elements.next();
        if let Some(element) = &current_element {
          if AnyTogiExpression::can_cast(element.kind()) {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if current_element.is_some() {
          return RawSyntaxNode::new(
            TOGI_EXPRESSION_CONDITION.to_bogus(),
            children.into_iter().map(Some),
          );
        }
        slots.into_node(TOGI_EXPRESSION_CONDITION, children)
      },
      TOGI_EXPRESSION_STATEMENT => {
        let mut elements = (&children).into_iter();
        let mut slots: RawNodeSlots<1usize> = RawNodeSlots::default();
        let mut current_element = elements.next();
        if let Some(element) = &current_element {
          if AnyTogiExpression::can_cast(element.kind()) {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if current_element.is_some() {
          return RawSyntaxNode::new(
            TOGI_EXPRESSION_STATEMENT.to_bogus(),
            children.into_iter().map(Some),
          );
        }
        slots.into_node(TOGI_EXPRESSION_STATEMENT, children)
      },
      TOGI_FN_DECLARATION => {
        let mut elements = (&children).into_iter();
        let mut slots: RawNodeSlots<4usize> = RawNodeSlots::default();
        let mut current_element = elements.next();
        if let Some(element) = &current_element {
          if element.kind() == T![fn] {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if let Some(element) = &current_element {
          if TogiName::can_cast(element.kind()) {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if let Some(element) = &current_element {
          if TogiParameters::can_cast(element.kind()) {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if let Some(element) = &current_element {
          if AnyTogiFunctionBody::can_cast(element.kind()) {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if current_element.is_some() {
          return RawSyntaxNode::new(
            TOGI_FN_DECLARATION.to_bogus(),
            children.into_iter().map(Some),
          );
        }
        slots.into_node(TOGI_FN_DECLARATION, children)
      },
      TOGI_FOR_STATEMENT => {
        let mut elements = (&children).into_iter();
        let mut slots: RawNodeSlots<5usize> = RawNodeSlots::default();
        let mut current_element = elements.next();
        if let Some(element) = &current_element {
          if element.kind() == T![for] {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if let Some(element) = &current_element {
          if AnyTogiPattern::can_cast(element.kind()) {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if let Some(element) = &current_element {
          if element.kind() == T![in] {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if let Some(element) = &current_element {
          if AnyTogiExpression::can_cast(element.kind()) {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if let Some(element) = &current_element {
          if TogiBlockExpression::can_cast(element.kind()) {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if current_element.is_some() {
          return RawSyntaxNode::new(
            TOGI_FOR_STATEMENT.to_bogus(),
            children.into_iter().map(Some),
          );
        }
        slots.into_node(TOGI_FOR_STATEMENT, children)
      },
      TOGI_IDENTIFIER_PATTERN => {
        let mut elements = (&children).into_iter();
        let mut slots: RawNodeSlots<2usize> = RawNodeSlots::default();
        let mut current_element = elements.next();
        if let Some(element) = &current_element {
          if element.kind() == T![mut] {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if let Some(element) = &current_element {
          if TogiName::can_cast(element.kind()) {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if current_element.is_some() {
          return RawSyntaxNode::new(
            TOGI_IDENTIFIER_PATTERN.to_bogus(),
            children.into_iter().map(Some),
          );
        }
        slots.into_node(TOGI_IDENTIFIER_PATTERN, children)
      },
      TOGI_IF_EXPRESSION => {
        let mut elements = (&children).into_iter();
        let mut slots: RawNodeSlots<4usize> = RawNodeSlots::default();
        let mut current_element = elements.next();
        if let Some(element) = &current_element {
          if element.kind() == T![if] {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if let Some(element) = &current_element {
          if AnyTogiIfCondition::can_cast(element.kind()) {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if let Some(element) = &current_element {
          if TogiBlockExpression::can_cast(element.kind()) {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if let Some(element) = &current_element {
          if TogiElseClause::can_cast(element.kind()) {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if current_element.is_some() {
          return RawSyntaxNode::new(
            TOGI_IF_EXPRESSION.to_bogus(),
            children.into_iter().map(Some),
          );
        }
        slots.into_node(TOGI_IF_EXPRESSION, children)
      },
      TOGI_INDEX_EXPRESSION => {
        let mut elements = (&children).into_iter();
        let mut slots: RawNodeSlots<4usize> = RawNodeSlots::default();
        let mut current_element = elements.next();
        if let Some(element) = &current_element {
          if AnyTogiExpression::can_cast(element.kind()) {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if let Some(element) = &current_element {
          if element.kind() == T!['['] {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if let Some(element) = &current_element {
          if AnyTogiExpression::can_cast(element.kind()) {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if let Some(element) = &current_element {
          if element.kind() == T![']'] {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if current_element.is_some() {
          return RawSyntaxNode::new(
            TOGI_INDEX_EXPRESSION.to_bogus(),
            children.into_iter().map(Some),
          );
        }
        slots.into_node(TOGI_INDEX_EXPRESSION, children)
      },
      TOGI_JSX_ATTRIBUTE => {
        let mut elements = (&children).into_iter();
        let mut slots: RawNodeSlots<2usize> = RawNodeSlots::default();
        let mut current_element = elements.next();
        if let Some(element) = &current_element {
          if AnyTogiJsxTagName::can_cast(element.kind()) {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if let Some(element) = &current_element {
          if TogiJsxAttributeInitializerClause::can_cast(element.kind()) {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if current_element.is_some() {
          return RawSyntaxNode::new(
            TOGI_JSX_ATTRIBUTE.to_bogus(),
            children.into_iter().map(Some),
          );
        }
        slots.into_node(TOGI_JSX_ATTRIBUTE, children)
      },
      TOGI_JSX_ATTRIBUTE_INITIALIZER_CLAUSE => {
        let mut elements = (&children).into_iter();
        let mut slots: RawNodeSlots<2usize> = RawNodeSlots::default();
        let mut current_element = elements.next();
        if let Some(element) = &current_element {
          if element.kind() == T ! [=] {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if let Some(element) = &current_element {
          if AnyTogiJsxAttributeValue::can_cast(element.kind()) {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if current_element.is_some() {
          return RawSyntaxNode::new(
            TOGI_JSX_ATTRIBUTE_INITIALIZER_CLAUSE.to_bogus(),
            children.into_iter().map(Some),
          );
        }
        slots.into_node(TOGI_JSX_ATTRIBUTE_INITIALIZER_CLAUSE, children)
      },
      TOGI_JSX_CLOSING_ELEMENT => {
        let mut elements = (&children).into_iter();
        let mut slots: RawNodeSlots<4usize> = RawNodeSlots::default();
        let mut current_element = elements.next();
        if let Some(element) = &current_element {
          if element.kind() == T ! [<] {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if let Some(element) = &current_element {
          if element.kind() == T ! [/] {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if let Some(element) = &current_element {
          if AnyTogiJsxTagName::can_cast(element.kind()) {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if let Some(element) = &current_element {
          if element.kind() == T ! [>] {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if current_element.is_some() {
          return RawSyntaxNode::new(
            TOGI_JSX_CLOSING_ELEMENT.to_bogus(),
            children.into_iter().map(Some),
          );
        }
        slots.into_node(TOGI_JSX_CLOSING_ELEMENT, children)
      },
      TOGI_JSX_CLOSING_FRAGMENT => {
        let mut elements = (&children).into_iter();
        let mut slots: RawNodeSlots<3usize> = RawNodeSlots::default();
        let mut current_element = elements.next();
        if let Some(element) = &current_element {
          if element.kind() == T ! [<] {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if let Some(element) = &current_element {
          if element.kind() == T ! [/] {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if let Some(element) = &current_element {
          if element.kind() == T ! [>] {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if current_element.is_some() {
          return RawSyntaxNode::new(
            TOGI_JSX_CLOSING_FRAGMENT.to_bogus(),
            children.into_iter().map(Some),
          );
        }
        slots.into_node(TOGI_JSX_CLOSING_FRAGMENT, children)
      },
      TOGI_JSX_ELEMENT_EXPRESSION => {
        let mut elements = (&children).into_iter();
        let mut slots: RawNodeSlots<3usize> = RawNodeSlots::default();
        let mut current_element = elements.next();
        if let Some(element) = &current_element {
          if TogiJsxOpeningElement::can_cast(element.kind()) {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if let Some(element) = &current_element {
          if TogiJsxChildList::can_cast(element.kind()) {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if let Some(element) = &current_element {
          if TogiJsxClosingElement::can_cast(element.kind()) {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if current_element.is_some() {
          return RawSyntaxNode::new(
            TOGI_JSX_ELEMENT_EXPRESSION.to_bogus(),
            children.into_iter().map(Some),
          );
        }
        slots.into_node(TOGI_JSX_ELEMENT_EXPRESSION, children)
      },
      TOGI_JSX_EXPRESSION_ATTRIBUTE_VALUE => {
        let mut elements = (&children).into_iter();
        let mut slots: RawNodeSlots<3usize> = RawNodeSlots::default();
        let mut current_element = elements.next();
        if let Some(element) = &current_element {
          if element.kind() == T!['{'] {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if let Some(element) = &current_element {
          if AnyTogiExpression::can_cast(element.kind()) {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if let Some(element) = &current_element {
          if element.kind() == T!['}'] {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if current_element.is_some() {
          return RawSyntaxNode::new(
            TOGI_JSX_EXPRESSION_ATTRIBUTE_VALUE.to_bogus(),
            children.into_iter().map(Some),
          );
        }
        slots.into_node(TOGI_JSX_EXPRESSION_ATTRIBUTE_VALUE, children)
      },
      TOGI_JSX_EXPRESSION_CHILD => {
        let mut elements = (&children).into_iter();
        let mut slots: RawNodeSlots<3usize> = RawNodeSlots::default();
        let mut current_element = elements.next();
        if let Some(element) = &current_element {
          if element.kind() == T!['{'] {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if let Some(element) = &current_element {
          if AnyTogiExpression::can_cast(element.kind()) {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if let Some(element) = &current_element {
          if element.kind() == T!['}'] {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if current_element.is_some() {
          return RawSyntaxNode::new(
            TOGI_JSX_EXPRESSION_CHILD.to_bogus(),
            children.into_iter().map(Some),
          );
        }
        slots.into_node(TOGI_JSX_EXPRESSION_CHILD, children)
      },
      TOGI_JSX_FRAGMENT_EXPRESSION => {
        let mut elements = (&children).into_iter();
        let mut slots: RawNodeSlots<3usize> = RawNodeSlots::default();
        let mut current_element = elements.next();
        if let Some(element) = &current_element {
          if TogiJsxOpeningFragment::can_cast(element.kind()) {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if let Some(element) = &current_element {
          if TogiJsxChildList::can_cast(element.kind()) {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if let Some(element) = &current_element {
          if TogiJsxClosingFragment::can_cast(element.kind()) {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if current_element.is_some() {
          return RawSyntaxNode::new(
            TOGI_JSX_FRAGMENT_EXPRESSION.to_bogus(),
            children.into_iter().map(Some),
          );
        }
        slots.into_node(TOGI_JSX_FRAGMENT_EXPRESSION, children)
      },
      TOGI_JSX_MEMBER_NAME => {
        let mut elements = (&children).into_iter();
        let mut slots: RawNodeSlots<3usize> = RawNodeSlots::default();
        let mut current_element = elements.next();
        if let Some(element) = &current_element {
          if AnyTogiJsxTagName::can_cast(element.kind()) {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if let Some(element) = &current_element {
          if element.kind() == T ! [.] {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if let Some(element) = &current_element {
          if TogiJsxName::can_cast(element.kind()) {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if current_element.is_some() {
          return RawSyntaxNode::new(
            TOGI_JSX_MEMBER_NAME.to_bogus(),
            children.into_iter().map(Some),
          );
        }
        slots.into_node(TOGI_JSX_MEMBER_NAME, children)
      },
      TOGI_JSX_NAME => {
        let mut elements = (&children).into_iter();
        let mut slots: RawNodeSlots<1usize> = RawNodeSlots::default();
        let mut current_element = elements.next();
        if let Some(element) = &current_element {
          if element.kind() == JSX_IDENT {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if current_element.is_some() {
          return RawSyntaxNode::new(TOGI_JSX_NAME.to_bogus(), children.into_iter().map(Some));
        }
        slots.into_node(TOGI_JSX_NAME, children)
      },
      TOGI_JSX_NAMESPACE_NAME => {
        let mut elements = (&children).into_iter();
        let mut slots: RawNodeSlots<3usize> = RawNodeSlots::default();
        let mut current_element = elements.next();
        if let Some(element) = &current_element {
          if TogiJsxName::can_cast(element.kind()) {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if let Some(element) = &current_element {
          if element.kind() == T ! [:] {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if let Some(element) = &current_element {
          if TogiJsxName::can_cast(element.kind()) {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if current_element.is_some() {
          return RawSyntaxNode::new(
            TOGI_JSX_NAMESPACE_NAME.to_bogus(),
            children.into_iter().map(Some),
          );
        }
        slots.into_node(TOGI_JSX_NAMESPACE_NAME, children)
      },
      TOGI_JSX_OPENING_ELEMENT => {
        let mut elements = (&children).into_iter();
        let mut slots: RawNodeSlots<4usize> = RawNodeSlots::default();
        let mut current_element = elements.next();
        if let Some(element) = &current_element {
          if element.kind() == T ! [<] {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if let Some(element) = &current_element {
          if AnyTogiJsxTagName::can_cast(element.kind()) {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if let Some(element) = &current_element {
          if TogiJsxAttributeList::can_cast(element.kind()) {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if let Some(element) = &current_element {
          if element.kind() == T ! [>] {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if current_element.is_some() {
          return RawSyntaxNode::new(
            TOGI_JSX_OPENING_ELEMENT.to_bogus(),
            children.into_iter().map(Some),
          );
        }
        slots.into_node(TOGI_JSX_OPENING_ELEMENT, children)
      },
      TOGI_JSX_OPENING_FRAGMENT => {
        let mut elements = (&children).into_iter();
        let mut slots: RawNodeSlots<2usize> = RawNodeSlots::default();
        let mut current_element = elements.next();
        if let Some(element) = &current_element {
          if element.kind() == T ! [<] {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if let Some(element) = &current_element {
          if element.kind() == T ! [>] {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if current_element.is_some() {
          return RawSyntaxNode::new(
            TOGI_JSX_OPENING_FRAGMENT.to_bogus(),
            children.into_iter().map(Some),
          );
        }
        slots.into_node(TOGI_JSX_OPENING_FRAGMENT, children)
      },
      TOGI_JSX_SELF_CLOSING_ELEMENT_EXPRESSION => {
        let mut elements = (&children).into_iter();
        let mut slots: RawNodeSlots<5usize> = RawNodeSlots::default();
        let mut current_element = elements.next();
        if let Some(element) = &current_element {
          if element.kind() == T ! [<] {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if let Some(element) = &current_element {
          if AnyTogiJsxTagName::can_cast(element.kind()) {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if let Some(element) = &current_element {
          if TogiJsxAttributeList::can_cast(element.kind()) {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if let Some(element) = &current_element {
          if element.kind() == T ! [/] {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if let Some(element) = &current_element {
          if element.kind() == T ! [>] {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if current_element.is_some() {
          return RawSyntaxNode::new(
            TOGI_JSX_SELF_CLOSING_ELEMENT_EXPRESSION.to_bogus(),
            children.into_iter().map(Some),
          );
        }
        slots.into_node(TOGI_JSX_SELF_CLOSING_ELEMENT_EXPRESSION, children)
      },
      TOGI_JSX_SPREAD_ATTRIBUTE => {
        let mut elements = (&children).into_iter();
        let mut slots: RawNodeSlots<4usize> = RawNodeSlots::default();
        let mut current_element = elements.next();
        if let Some(element) = &current_element {
          if element.kind() == T!['{'] {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if let Some(element) = &current_element {
          if element.kind() == T ! [...] {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if let Some(element) = &current_element {
          if AnyTogiExpression::can_cast(element.kind()) {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if let Some(element) = &current_element {
          if element.kind() == T!['}'] {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if current_element.is_some() {
          return RawSyntaxNode::new(
            TOGI_JSX_SPREAD_ATTRIBUTE.to_bogus(),
            children.into_iter().map(Some),
          );
        }
        slots.into_node(TOGI_JSX_SPREAD_ATTRIBUTE, children)
      },
      TOGI_JSX_STRING => {
        let mut elements = (&children).into_iter();
        let mut slots: RawNodeSlots<1usize> = RawNodeSlots::default();
        let mut current_element = elements.next();
        if let Some(element) = &current_element {
          if element.kind() == JSX_STRING_LITERAL {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if current_element.is_some() {
          return RawSyntaxNode::new(TOGI_JSX_STRING.to_bogus(), children.into_iter().map(Some));
        }
        slots.into_node(TOGI_JSX_STRING, children)
      },
      TOGI_JSX_TEXT => {
        let mut elements = (&children).into_iter();
        let mut slots: RawNodeSlots<1usize> = RawNodeSlots::default();
        let mut current_element = elements.next();
        if let Some(element) = &current_element {
          if element.kind() == JSX_TEXT_LITERAL {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if current_element.is_some() {
          return RawSyntaxNode::new(TOGI_JSX_TEXT.to_bogus(), children.into_iter().map(Some));
        }
        slots.into_node(TOGI_JSX_TEXT, children)
      },
      TOGI_LET_CONDITION => {
        let mut elements = (&children).into_iter();
        let mut slots: RawNodeSlots<4usize> = RawNodeSlots::default();
        let mut current_element = elements.next();
        if let Some(element) = &current_element {
          if element.kind() == T![let] {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if let Some(element) = &current_element {
          if AnyTogiPattern::can_cast(element.kind()) {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if let Some(element) = &current_element {
          if element.kind() == T ! [=] {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if let Some(element) = &current_element {
          if AnyTogiExpression::can_cast(element.kind()) {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if current_element.is_some() {
          return RawSyntaxNode::new(
            TOGI_LET_CONDITION.to_bogus(),
            children.into_iter().map(Some),
          );
        }
        slots.into_node(TOGI_LET_CONDITION, children)
      },
      TOGI_LET_ELSE_CLAUSE => {
        let mut elements = (&children).into_iter();
        let mut slots: RawNodeSlots<2usize> = RawNodeSlots::default();
        let mut current_element = elements.next();
        if let Some(element) = &current_element {
          if element.kind() == T![else] {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if let Some(element) = &current_element {
          if TogiBlockExpression::can_cast(element.kind()) {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if current_element.is_some() {
          return RawSyntaxNode::new(
            TOGI_LET_ELSE_CLAUSE.to_bogus(),
            children.into_iter().map(Some),
          );
        }
        slots.into_node(TOGI_LET_ELSE_CLAUSE, children)
      },
      TOGI_LET_STATEMENT => {
        let mut elements = (&children).into_iter();
        let mut slots: RawNodeSlots<6usize> = RawNodeSlots::default();
        let mut current_element = elements.next();
        if let Some(element) = &current_element {
          if element.kind() == T![let] {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if let Some(element) = &current_element {
          if AnyTogiPattern::can_cast(element.kind()) {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if let Some(element) = &current_element {
          if TogiTypeAnnotation::can_cast(element.kind()) {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if let Some(element) = &current_element {
          if element.kind() == T ! [=] {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if let Some(element) = &current_element {
          if AnyTogiExpression::can_cast(element.kind()) {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if let Some(element) = &current_element {
          if TogiLetElseClause::can_cast(element.kind()) {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if current_element.is_some() {
          return RawSyntaxNode::new(
            TOGI_LET_STATEMENT.to_bogus(),
            children.into_iter().map(Some),
          );
        }
        slots.into_node(TOGI_LET_STATEMENT, children)
      },
      TOGI_MEMBER_EXPRESSION => {
        let mut elements = (&children).into_iter();
        let mut slots: RawNodeSlots<4usize> = RawNodeSlots::default();
        let mut current_element = elements.next();
        if let Some(element) = &current_element {
          if AnyTogiExpression::can_cast(element.kind()) {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if let Some(element) = &current_element {
          if element.kind() == T ! [.] {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if let Some(element) = &current_element {
          if TogiName::can_cast(element.kind()) {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if let Some(element) = &current_element {
          if TogiTurbofish::can_cast(element.kind()) {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if current_element.is_some() {
          return RawSyntaxNode::new(
            TOGI_MEMBER_EXPRESSION.to_bogus(),
            children.into_iter().map(Some),
          );
        }
        slots.into_node(TOGI_MEMBER_EXPRESSION, children)
      },
      TOGI_MODULE => {
        let mut elements = (&children).into_iter();
        let mut slots: RawNodeSlots<2usize> = RawNodeSlots::default();
        let mut current_element = elements.next();
        if let Some(element) = &current_element {
          if TogiItemList::can_cast(element.kind()) {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if let Some(element) = &current_element {
          if element.kind() == T![EOF] {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if current_element.is_some() {
          return RawSyntaxNode::new(TOGI_MODULE.to_bogus(), children.into_iter().map(Some));
        }
        slots.into_node(TOGI_MODULE, children)
      },
      TOGI_NAME => {
        let mut elements = (&children).into_iter();
        let mut slots: RawNodeSlots<1usize> = RawNodeSlots::default();
        let mut current_element = elements.next();
        if let Some(element) = &current_element {
          if element.kind() == IDENT {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if current_element.is_some() {
          return RawSyntaxNode::new(TOGI_NAME.to_bogus(), children.into_iter().map(Some));
        }
        slots.into_node(TOGI_NAME, children)
      },
      TOGI_NAMED_ARGUMENT => {
        let mut elements = (&children).into_iter();
        let mut slots: RawNodeSlots<3usize> = RawNodeSlots::default();
        let mut current_element = elements.next();
        if let Some(element) = &current_element {
          if TogiName::can_cast(element.kind()) {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if let Some(element) = &current_element {
          if element.kind() == T ! [:] {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if let Some(element) = &current_element {
          if AnyTogiExpression::can_cast(element.kind()) {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if current_element.is_some() {
          return RawSyntaxNode::new(
            TOGI_NAMED_ARGUMENT.to_bogus(),
            children.into_iter().map(Some),
          );
        }
        slots.into_node(TOGI_NAMED_ARGUMENT, children)
      },
      TOGI_NEW_EXPRESSION => {
        let mut elements = (&children).into_iter();
        let mut slots: RawNodeSlots<3usize> = RawNodeSlots::default();
        let mut current_element = elements.next();
        if let Some(element) = &current_element {
          if element.kind() == T![new] {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if let Some(element) = &current_element {
          if AnyTogiExpression::can_cast(element.kind()) {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if let Some(element) = &current_element {
          if TogiCallArguments::can_cast(element.kind()) {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if current_element.is_some() {
          return RawSyntaxNode::new(
            TOGI_NEW_EXPRESSION.to_bogus(),
            children.into_iter().map(Some),
          );
        }
        slots.into_node(TOGI_NEW_EXPRESSION, children)
      },
      TOGI_NUMBER_LITERAL_EXPRESSION => {
        let mut elements = (&children).into_iter();
        let mut slots: RawNodeSlots<1usize> = RawNodeSlots::default();
        let mut current_element = elements.next();
        if let Some(element) = &current_element {
          if element.kind() == TOGI_NUMBER_LITERAL {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if current_element.is_some() {
          return RawSyntaxNode::new(
            TOGI_NUMBER_LITERAL_EXPRESSION.to_bogus(),
            children.into_iter().map(Some),
          );
        }
        slots.into_node(TOGI_NUMBER_LITERAL_EXPRESSION, children)
      },
      TOGI_PARAMETER => {
        let mut elements = (&children).into_iter();
        let mut slots: RawNodeSlots<2usize> = RawNodeSlots::default();
        let mut current_element = elements.next();
        if let Some(element) = &current_element {
          if TogiName::can_cast(element.kind()) {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if let Some(element) = &current_element {
          if TogiTypeAnnotation::can_cast(element.kind()) {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if current_element.is_some() {
          return RawSyntaxNode::new(TOGI_PARAMETER.to_bogus(), children.into_iter().map(Some));
        }
        slots.into_node(TOGI_PARAMETER, children)
      },
      TOGI_PARAMETERS => {
        let mut elements = (&children).into_iter();
        let mut slots: RawNodeSlots<3usize> = RawNodeSlots::default();
        let mut current_element = elements.next();
        if let Some(element) = &current_element {
          if element.kind() == T!['('] {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if let Some(element) = &current_element {
          if TogiParameterList::can_cast(element.kind()) {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if let Some(element) = &current_element {
          if element.kind() == T![')'] {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if current_element.is_some() {
          return RawSyntaxNode::new(TOGI_PARAMETERS.to_bogus(), children.into_iter().map(Some));
        }
        slots.into_node(TOGI_PARAMETERS, children)
      },
      TOGI_PARENTHESIZED_EXPRESSION => {
        let mut elements = (&children).into_iter();
        let mut slots: RawNodeSlots<3usize> = RawNodeSlots::default();
        let mut current_element = elements.next();
        if let Some(element) = &current_element {
          if element.kind() == T!['('] {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if let Some(element) = &current_element {
          if AnyTogiExpression::can_cast(element.kind()) {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if let Some(element) = &current_element {
          if element.kind() == T![')'] {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if current_element.is_some() {
          return RawSyntaxNode::new(
            TOGI_PARENTHESIZED_EXPRESSION.to_bogus(),
            children.into_iter().map(Some),
          );
        }
        slots.into_node(TOGI_PARENTHESIZED_EXPRESSION, children)
      },
      TOGI_PATH_EXPRESSION => {
        let mut elements = (&children).into_iter();
        let mut slots: RawNodeSlots<2usize> = RawNodeSlots::default();
        let mut current_element = elements.next();
        if let Some(element) = &current_element {
          if TogiPathSegmentList::can_cast(element.kind()) {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if let Some(element) = &current_element {
          if TogiTurbofish::can_cast(element.kind()) {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if current_element.is_some() {
          return RawSyntaxNode::new(
            TOGI_PATH_EXPRESSION.to_bogus(),
            children.into_iter().map(Some),
          );
        }
        slots.into_node(TOGI_PATH_EXPRESSION, children)
      },
      TOGI_PIPE_EXPRESSION => {
        let mut elements = (&children).into_iter();
        let mut slots: RawNodeSlots<3usize> = RawNodeSlots::default();
        let mut current_element = elements.next();
        if let Some(element) = &current_element {
          if AnyTogiExpression::can_cast(element.kind()) {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if let Some(element) = &current_element {
          if element.kind() == T ! [|>] {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if let Some(element) = &current_element {
          if AnyTogiExpression::can_cast(element.kind()) {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if current_element.is_some() {
          return RawSyntaxNode::new(
            TOGI_PIPE_EXPRESSION.to_bogus(),
            children.into_iter().map(Some),
          );
        }
        slots.into_node(TOGI_PIPE_EXPRESSION, children)
      },
      TOGI_PROPAGATE_EXPRESSION => {
        let mut elements = (&children).into_iter();
        let mut slots: RawNodeSlots<2usize> = RawNodeSlots::default();
        let mut current_element = elements.next();
        if let Some(element) = &current_element {
          if AnyTogiExpression::can_cast(element.kind()) {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if let Some(element) = &current_element {
          if element.kind() == T ! [?] {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if current_element.is_some() {
          return RawSyntaxNode::new(
            TOGI_PROPAGATE_EXPRESSION.to_bogus(),
            children.into_iter().map(Some),
          );
        }
        slots.into_node(TOGI_PROPAGATE_EXPRESSION, children)
      },
      TOGI_RANGE_EXPRESSION => {
        let mut elements = (&children).into_iter();
        let mut slots: RawNodeSlots<3usize> = RawNodeSlots::default();
        let mut current_element = elements.next();
        if let Some(element) = &current_element {
          if AnyTogiExpression::can_cast(element.kind()) {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if let Some(element) = &current_element {
          if element.kind() == T![..] {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if let Some(element) = &current_element {
          if AnyTogiExpression::can_cast(element.kind()) {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if current_element.is_some() {
          return RawSyntaxNode::new(
            TOGI_RANGE_EXPRESSION.to_bogus(),
            children.into_iter().map(Some),
          );
        }
        slots.into_node(TOGI_RANGE_EXPRESSION, children)
      },
      TOGI_RECORD_EXPRESSION => {
        let mut elements = (&children).into_iter();
        let mut slots: RawNodeSlots<3usize> = RawNodeSlots::default();
        let mut current_element = elements.next();
        if let Some(element) = &current_element {
          if element.kind() == T!['{'] {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if let Some(element) = &current_element {
          if TogiRecordMemberList::can_cast(element.kind()) {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if let Some(element) = &current_element {
          if element.kind() == T!['}'] {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if current_element.is_some() {
          return RawSyntaxNode::new(
            TOGI_RECORD_EXPRESSION.to_bogus(),
            children.into_iter().map(Some),
          );
        }
        slots.into_node(TOGI_RECORD_EXPRESSION, children)
      },
      TOGI_RECORD_FIELD => {
        let mut elements = (&children).into_iter();
        let mut slots: RawNodeSlots<3usize> = RawNodeSlots::default();
        let mut current_element = elements.next();
        if let Some(element) = &current_element {
          if AnyTogiRecordKey::can_cast(element.kind()) {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if let Some(element) = &current_element {
          if element.kind() == T ! [:] {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if let Some(element) = &current_element {
          if AnyTogiExpression::can_cast(element.kind()) {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if current_element.is_some() {
          return RawSyntaxNode::new(TOGI_RECORD_FIELD.to_bogus(), children.into_iter().map(Some));
        }
        slots.into_node(TOGI_RECORD_FIELD, children)
      },
      TOGI_REFERENCE_TYPE => {
        let mut elements = (&children).into_iter();
        let mut slots: RawNodeSlots<2usize> = RawNodeSlots::default();
        let mut current_element = elements.next();
        if let Some(element) = &current_element {
          if TogiTypeNameList::can_cast(element.kind()) {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if let Some(element) = &current_element {
          if TogiTypeArguments::can_cast(element.kind()) {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if current_element.is_some() {
          return RawSyntaxNode::new(
            TOGI_REFERENCE_TYPE.to_bogus(),
            children.into_iter().map(Some),
          );
        }
        slots.into_node(TOGI_REFERENCE_TYPE, children)
      },
      TOGI_RETURN_STATEMENT => {
        let mut elements = (&children).into_iter();
        let mut slots: RawNodeSlots<2usize> = RawNodeSlots::default();
        let mut current_element = elements.next();
        if let Some(element) = &current_element {
          if element.kind() == T![return] {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if let Some(element) = &current_element {
          if AnyTogiExpression::can_cast(element.kind()) {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if current_element.is_some() {
          return RawSyntaxNode::new(
            TOGI_RETURN_STATEMENT.to_bogus(),
            children.into_iter().map(Some),
          );
        }
        slots.into_node(TOGI_RETURN_STATEMENT, children)
      },
      TOGI_SELF => {
        let mut elements = (&children).into_iter();
        let mut slots: RawNodeSlots<1usize> = RawNodeSlots::default();
        let mut current_element = elements.next();
        if let Some(element) = &current_element {
          if element.kind() == T![self] {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if current_element.is_some() {
          return RawSyntaxNode::new(TOGI_SELF.to_bogus(), children.into_iter().map(Some));
        }
        slots.into_node(TOGI_SELF, children)
      },
      TOGI_SHORTHAND_RECORD_FIELD => {
        let mut elements = (&children).into_iter();
        let mut slots: RawNodeSlots<1usize> = RawNodeSlots::default();
        let mut current_element = elements.next();
        if let Some(element) = &current_element {
          if TogiName::can_cast(element.kind()) {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if current_element.is_some() {
          return RawSyntaxNode::new(
            TOGI_SHORTHAND_RECORD_FIELD.to_bogus(),
            children.into_iter().map(Some),
          );
        }
        slots.into_node(TOGI_SHORTHAND_RECORD_FIELD, children)
      },
      TOGI_STRING_LITERAL_EXPRESSION => {
        let mut elements = (&children).into_iter();
        let mut slots: RawNodeSlots<1usize> = RawNodeSlots::default();
        let mut current_element = elements.next();
        if let Some(element) = &current_element {
          if element.kind() == TOGI_STRING_LITERAL {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if current_element.is_some() {
          return RawSyntaxNode::new(
            TOGI_STRING_LITERAL_EXPRESSION.to_bogus(),
            children.into_iter().map(Some),
          );
        }
        slots.into_node(TOGI_STRING_LITERAL_EXPRESSION, children)
      },
      TOGI_TEMPLATE_ELEMENT => {
        let mut elements = (&children).into_iter();
        let mut slots: RawNodeSlots<2usize> = RawNodeSlots::default();
        let mut current_element = elements.next();
        if let Some(element) = &current_element {
          if AnyTogiExpression::can_cast(element.kind()) {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if let Some(element) = &current_element {
          if matches!(element.kind(), TOGI_STRING_MIDDLE | TOGI_STRING_TAIL) {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if current_element.is_some() {
          return RawSyntaxNode::new(
            TOGI_TEMPLATE_ELEMENT.to_bogus(),
            children.into_iter().map(Some),
          );
        }
        slots.into_node(TOGI_TEMPLATE_ELEMENT, children)
      },
      TOGI_TEMPLATE_EXPRESSION => {
        let mut elements = (&children).into_iter();
        let mut slots: RawNodeSlots<2usize> = RawNodeSlots::default();
        let mut current_element = elements.next();
        if let Some(element) = &current_element {
          if element.kind() == TOGI_STRING_HEAD {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if let Some(element) = &current_element {
          if TogiTemplateElementList::can_cast(element.kind()) {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if current_element.is_some() {
          return RawSyntaxNode::new(
            TOGI_TEMPLATE_EXPRESSION.to_bogus(),
            children.into_iter().map(Some),
          );
        }
        slots.into_node(TOGI_TEMPLATE_EXPRESSION, children)
      },
      TOGI_TRY_EXPRESSION => {
        let mut elements = (&children).into_iter();
        let mut slots: RawNodeSlots<3usize> = RawNodeSlots::default();
        let mut current_element = elements.next();
        if let Some(element) = &current_element {
          if AnyTogiExpression::can_cast(element.kind()) {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if let Some(element) = &current_element {
          if element.kind() == T ! [.] {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if let Some(element) = &current_element {
          if element.kind() == T![try] {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if current_element.is_some() {
          return RawSyntaxNode::new(
            TOGI_TRY_EXPRESSION.to_bogus(),
            children.into_iter().map(Some),
          );
        }
        slots.into_node(TOGI_TRY_EXPRESSION, children)
      },
      TOGI_TUPLE_EXPRESSION => {
        let mut elements = (&children).into_iter();
        let mut slots: RawNodeSlots<3usize> = RawNodeSlots::default();
        let mut current_element = elements.next();
        if let Some(element) = &current_element {
          if element.kind() == T!['('] {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if let Some(element) = &current_element {
          if TogiTupleElementList::can_cast(element.kind()) {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if let Some(element) = &current_element {
          if element.kind() == T![')'] {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if current_element.is_some() {
          return RawSyntaxNode::new(
            TOGI_TUPLE_EXPRESSION.to_bogus(),
            children.into_iter().map(Some),
          );
        }
        slots.into_node(TOGI_TUPLE_EXPRESSION, children)
      },
      TOGI_TUPLE_PATTERN => {
        let mut elements = (&children).into_iter();
        let mut slots: RawNodeSlots<3usize> = RawNodeSlots::default();
        let mut current_element = elements.next();
        if let Some(element) = &current_element {
          if element.kind() == T!['('] {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if let Some(element) = &current_element {
          if TogiPatternList::can_cast(element.kind()) {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if let Some(element) = &current_element {
          if element.kind() == T![')'] {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if current_element.is_some() {
          return RawSyntaxNode::new(
            TOGI_TUPLE_PATTERN.to_bogus(),
            children.into_iter().map(Some),
          );
        }
        slots.into_node(TOGI_TUPLE_PATTERN, children)
      },
      TOGI_TURBOFISH => {
        let mut elements = (&children).into_iter();
        let mut slots: RawNodeSlots<2usize> = RawNodeSlots::default();
        let mut current_element = elements.next();
        if let Some(element) = &current_element {
          if element.kind() == T ! [::] {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if let Some(element) = &current_element {
          if TogiTypeArguments::can_cast(element.kind()) {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if current_element.is_some() {
          return RawSyntaxNode::new(TOGI_TURBOFISH.to_bogus(), children.into_iter().map(Some));
        }
        slots.into_node(TOGI_TURBOFISH, children)
      },
      TOGI_TYPE_ANNOTATION => {
        let mut elements = (&children).into_iter();
        let mut slots: RawNodeSlots<2usize> = RawNodeSlots::default();
        let mut current_element = elements.next();
        if let Some(element) = &current_element {
          if element.kind() == T ! [:] {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if let Some(element) = &current_element {
          if AnyTogiType::can_cast(element.kind()) {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if current_element.is_some() {
          return RawSyntaxNode::new(
            TOGI_TYPE_ANNOTATION.to_bogus(),
            children.into_iter().map(Some),
          );
        }
        slots.into_node(TOGI_TYPE_ANNOTATION, children)
      },
      TOGI_TYPE_ARGUMENTS => {
        let mut elements = (&children).into_iter();
        let mut slots: RawNodeSlots<3usize> = RawNodeSlots::default();
        let mut current_element = elements.next();
        if let Some(element) = &current_element {
          if element.kind() == T ! [<] {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if let Some(element) = &current_element {
          if TogiTypeArgumentList::can_cast(element.kind()) {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if let Some(element) = &current_element {
          if element.kind() == T ! [>] {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if current_element.is_some() {
          return RawSyntaxNode::new(
            TOGI_TYPE_ARGUMENTS.to_bogus(),
            children.into_iter().map(Some),
          );
        }
        slots.into_node(TOGI_TYPE_ARGUMENTS, children)
      },
      TOGI_UNARY_EXPRESSION => {
        let mut elements = (&children).into_iter();
        let mut slots: RawNodeSlots<2usize> = RawNodeSlots::default();
        let mut current_element = elements.next();
        if let Some(element) = &current_element {
          if matches!(element.kind(), T ! [-] | T ! [+] | T![!]) {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if let Some(element) = &current_element {
          if AnyTogiExpression::can_cast(element.kind()) {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if current_element.is_some() {
          return RawSyntaxNode::new(
            TOGI_UNARY_EXPRESSION.to_bogus(),
            children.into_iter().map(Some),
          );
        }
        slots.into_node(TOGI_UNARY_EXPRESSION, children)
      },
      TOGI_VARIANT_PATTERN => {
        let mut elements = (&children).into_iter();
        let mut slots: RawNodeSlots<2usize> = RawNodeSlots::default();
        let mut current_element = elements.next();
        if let Some(element) = &current_element {
          if TogiPathSegmentList::can_cast(element.kind()) {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if let Some(element) = &current_element {
          if TogiVariantPatternArguments::can_cast(element.kind()) {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if current_element.is_some() {
          return RawSyntaxNode::new(
            TOGI_VARIANT_PATTERN.to_bogus(),
            children.into_iter().map(Some),
          );
        }
        slots.into_node(TOGI_VARIANT_PATTERN, children)
      },
      TOGI_VARIANT_PATTERN_ARGUMENTS => {
        let mut elements = (&children).into_iter();
        let mut slots: RawNodeSlots<3usize> = RawNodeSlots::default();
        let mut current_element = elements.next();
        if let Some(element) = &current_element {
          if element.kind() == T!['('] {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if let Some(element) = &current_element {
          if TogiPatternList::can_cast(element.kind()) {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if let Some(element) = &current_element {
          if element.kind() == T![')'] {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if current_element.is_some() {
          return RawSyntaxNode::new(
            TOGI_VARIANT_PATTERN_ARGUMENTS.to_bogus(),
            children.into_iter().map(Some),
          );
        }
        slots.into_node(TOGI_VARIANT_PATTERN_ARGUMENTS, children)
      },
      TOGI_WILDCARD_PATTERN => {
        let mut elements = (&children).into_iter();
        let mut slots: RawNodeSlots<1usize> = RawNodeSlots::default();
        let mut current_element = elements.next();
        if let Some(element) = &current_element {
          if element.kind() == IDENT {
            slots.mark_present();
            current_element = elements.next();
          }
        }
        slots.next_slot();
        if current_element.is_some() {
          return RawSyntaxNode::new(
            TOGI_WILDCARD_PATTERN.to_bogus(),
            children.into_iter().map(Some),
          );
        }
        slots.into_node(TOGI_WILDCARD_PATTERN, children)
      },
      TOGI_ARGUMENT_LIST =>
        Self::make_separated_list_syntax(kind, children, AnyTogiArgument::can_cast, T ! [,], true),
      TOGI_ARRAY_ELEMENT_LIST =>
        Self::make_separated_list_syntax(kind, children, AnyTogiExpression::can_cast, T ! [,], true),
      TOGI_ITEM_LIST => Self::make_node_list_syntax(kind, children, AnyTogiItem::can_cast),
      TOGI_JSX_ATTRIBUTE_LIST =>
        Self::make_node_list_syntax(kind, children, AnyTogiJsxAttribute::can_cast),
      TOGI_JSX_CHILD_LIST => Self::make_node_list_syntax(kind, children, AnyTogiJsxChild::can_cast),
      TOGI_PARAMETER_LIST =>
        Self::make_separated_list_syntax(kind, children, TogiParameter::can_cast, T ! [,], true),
      TOGI_PATH_SEGMENT_LIST => Self::make_separated_list_syntax(
        kind,
        children,
        AnyTogiPathSegment::can_cast,
        T ! [::],
        false,
      ),
      TOGI_PATTERN_LIST =>
        Self::make_separated_list_syntax(kind, children, AnyTogiPattern::can_cast, T ! [,], true),
      TOGI_RECORD_MEMBER_LIST => Self::make_separated_list_syntax(
        kind,
        children,
        AnyTogiRecordMember::can_cast,
        T ! [,],
        true,
      ),
      TOGI_STATEMENT_LIST =>
        Self::make_node_list_syntax(kind, children, AnyTogiStatement::can_cast),
      TOGI_TEMPLATE_ELEMENT_LIST =>
        Self::make_node_list_syntax(kind, children, TogiTemplateElement::can_cast),
      TOGI_TUPLE_ELEMENT_LIST =>
        Self::make_separated_list_syntax(kind, children, AnyTogiExpression::can_cast, T ! [,], true),
      TOGI_TYPE_ARGUMENT_LIST =>
        Self::make_separated_list_syntax(kind, children, AnyTogiType::can_cast, T ! [,], true),
      TOGI_TYPE_NAME_LIST =>
        Self::make_separated_list_syntax(kind, children, TogiName::can_cast, T ! [.], false),
      _ => unreachable!("Is {:?} a token?", kind),
    }
  }
}
