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
      TOGI_BOGUS | TOGI_BOGUS_EXPRESSION | TOGI_BOGUS_ITEM =>
        RawSyntaxNode::new(kind, children.into_iter().map(Some)),
      TOGI_FN_DECLARATION => {
        let mut elements = (&children).into_iter();
        let mut slots: RawNodeSlots<6usize> = RawNodeSlots::default();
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
          if element.kind() == T!['('] {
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
            TOGI_FN_DECLARATION.to_bogus(),
            children.into_iter().map(Some),
          );
        }
        slots.into_node(TOGI_FN_DECLARATION, children)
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
      TOGI_ITEM_LIST => Self::make_node_list_syntax(kind, children, AnyTogiItem::can_cast),
      _ => unreachable!("Is {:?} a token?", kind),
    }
  }
}
