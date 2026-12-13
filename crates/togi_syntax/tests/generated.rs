//! Checks the generated tree types end to end: a tree built through the node
//! factory keeps its exact text and can be read back through the typed AST.

use biome_rowan::{AstNodeList, TriviaPiece};
use togi_syntax::{
  AnyTogiExpression,
  AnyTogiFunctionBody,
  AnyTogiItem,
  TogiSyntaxKind,
  TogiSyntaxToken,
  TriviaPieceKind,
  make,
};

fn token(kind: TogiSyntaxKind, text: &str, trailing_spaces: u32) -> TogiSyntaxToken {
  let trailing: Vec<_> = (trailing_spaces > 0)
    .then(|| TriviaPiece::new(TriviaPieceKind::Whitespace, trailing_spaces))
    .into_iter()
    .collect();
  TogiSyntaxToken::new_detached(
    kind,
    &format!("{text}{}", " ".repeat(trailing_spaces as usize)),
    [],
    trailing,
  )
}

#[test]
fn factory_tree_round_trips_through_typed_accessors() {
  let declaration =
    make::togi_fn_declaration(
      token(TogiSyntaxKind::FN_KW, "fn", 1),
      make::togi_name(token(TogiSyntaxKind::IDENT, "answer", 0)),
      make::togi_parameters(
        token(TogiSyntaxKind::L_PAREN, "(", 0),
        make::togi_parameter_list([], []),
        token(TogiSyntaxKind::R_PAREN, ")", 1),
      ),
      AnyTogiFunctionBody::TogiExpressionBody(make::togi_expression_body(
        token(TogiSyntaxKind::EQ, "=", 1),
        AnyTogiExpression::TogiNumberLiteralExpression(make::togi_number_literal_expression(
          token(TogiSyntaxKind::TOGI_NUMBER_LITERAL, "42", 0),
        )),
      )),
    )
    .build();
  let module = make::togi_module(
    make::togi_item_list([AnyTogiItem::TogiFnDeclaration(declaration)]),
    token(TogiSyntaxKind::EOF, "", 0),
  )
  .build();

  assert_eq!(module.to_string(), "fn answer() = 42");

  let items: Vec<_> = module.items().iter().collect();
  let [AnyTogiItem::TogiFnDeclaration(declaration)] = items.as_slice() else {
    panic!("expected one function, got {items:?}");
  };
  let name = declaration.name().unwrap().value_token().unwrap();
  assert_eq!(name.text_trimmed(), "answer");
  let Ok(AnyTogiFunctionBody::TogiExpressionBody(body)) = declaration.body() else {
    panic!("expected an expression body");
  };
  let Ok(AnyTogiExpression::TogiNumberLiteralExpression(number)) = body.expression() else {
    panic!("expected a number literal");
  };
  assert_eq!(number.value_token().unwrap().text_trimmed(), "42");
}

#[test]
fn every_kind_converts_to_and_from_its_raw_value() {
  let mut raw = 0;
  while raw < TogiSyntaxKind::__LAST as u16 {
    let kind = TogiSyntaxKind::from(raw);
    assert_eq!(u16::from(kind), raw, "{kind:?}");
    raw += 1;
  }
}
