//! Doc comments and attributes are reachable from an item through typed
//! accessors, as are the other new declaration parts (ADR-0009, ADR-0010).

use biome_rowan::{AstNodeList, AstSeparatedList};
use togi_syntax::{
  AnyTogiContractClause,
  AnyTogiEffectRowEffects,
  AnyTogiEffectTerm,
  AnyTogiItem,
  AnyTogiType,
  FileKind,
  TogiEffect,
  parse,
};

fn effect_names(effect: &TogiEffect) -> String {
  effect
    .name()
    .expect("an effect name")
    .value_token()
    .expect("the name token")
    .text_trimmed()
    .to_owned()
}

fn sum_names(term: &AnyTogiEffectTerm, names: &mut Vec<String>) {
  match term {
    AnyTogiEffectTerm::TogiEffect(effect) => names.push(effect_names(effect)),
    AnyTogiEffectTerm::TogiEffectSum(sum) => {
      sum_names(&sum.left().expect("the left effect"), names);
      sum_names(&sum.right().expect("the right effect"), names);
    },
  }
}

#[test]
fn doc_comments_attributes_and_signature_are_typed() {
  let source = "/** Adds. */\n\
                #[derive(Eq)]\n\
                export fn Shape::area<T, e>(self, x: Int) -> Int with Async + Js\n\
                requires 0 <= x\n\
                ensures result >= x\n\
                = x\n";
  let parse = parse(source, FileKind::Tg);
  assert!(!parse.has_errors(), "{:?}", parse.diagnostics());

  let items: Vec<_> = parse.tree().items().iter().collect();
  let [AnyTogiItem::TogiFnDeclaration(function)] = items.as_slice() else {
    panic!("expected one function, got {items:?}");
  };

  let docs: Vec<_> = function
    .doc_comments()
    .expect("doc comments")
    .items()
    .iter()
    .collect();
  assert_eq!(docs.len(), 1);
  assert_eq!(
    docs[0]
      .value_token()
      .expect("the doc comment token")
      .text_trimmed(),
    "/** Adds. */"
  );

  let attributes: Vec<_> = function
    .attributes()
    .expect("attributes")
    .items()
    .iter()
    .collect();
  assert_eq!(attributes.len(), 1);
  assert_eq!(
    attributes[0]
      .name()
      .expect("the attribute name")
      .value_token()
      .expect("the name token")
      .text_trimmed(),
    "derive"
  );

  assert!(function.export_token().is_some(), "export is present");
  let receiver = function.receiver().expect("a method receiver");
  assert_eq!(
    receiver.ty().expect("the receiver type").to_string(),
    "Shape"
  );
  assert_eq!(
    function.name().expect("the function name").to_string(),
    "area"
  );
  let parameters: Vec<_> = function
    .type_parameters()
    .expect("type parameters")
    .parameters()
    .iter()
    .map(|parameter| {
      parameter
        .expect("a type parameter")
        .name()
        .expect("the parameter name")
        .value_token()
        .expect("the name token")
        .text_trimmed()
        .to_owned()
    })
    .collect();
  assert_eq!(parameters, ["T", "e"]);

  let Some(AnyTogiEffectRowEffects::TogiEffectSum(sum)) =
    function.effects().expect("effects").effects().ok()
  else {
    panic!("expected a `+` effect row");
  };
  let mut names = Vec::new();
  sum_names(&sum.left().expect("the left effect"), &mut names);
  sum_names(&sum.right().expect("the right effect"), &mut names);
  assert_eq!(names, ["Async", "Js"]);

  let clauses: Vec<_> = function
    .contracts()
    .expect("contracts")
    .items()
    .iter()
    .collect();
  assert!(matches!(clauses.as_slice(), [
    AnyTogiContractClause::TogiRequiresClause(_),
    AnyTogiContractClause::TogiEnsuresClause(_),
  ]));
  let ensures = clauses[1].as_togi_ensures_clause().expect("ensures");
  assert!(
    ensures
      .expression()
      .expect("the ensures expression")
      .to_string()
      .contains("result"),
    "ensures mentions `result`: {}",
    ensures.expression().expect("the ensures expression")
  );
}

#[test]
fn declarations_expose_their_parts() {
  let source = "struct UserId(String)\n\
                enum Shape {\n\
                  Circle(radius: Number),\n\
                }\n\
                type Align = 'left' | 'center'\n";
  let parse = parse(source, FileKind::Tg);
  assert!(!parse.has_errors(), "{:?}", parse.diagnostics());

  let items: Vec<_> = parse.tree().items().iter().collect();
  let [
    AnyTogiItem::TogiStructDeclaration(structure),
    AnyTogiItem::TogiEnumDeclaration(enumeration),
    AnyTogiItem::TogiTypeAliasDeclaration(alias),
  ] = items.as_slice()
  else {
    panic!("expected struct, enum and alias, got {items:?}");
  };

  let fields: Vec<_> = structure
    .fields()
    .expect("struct fields")
    .fields()
    .iter()
    .map(|field| field.expect("a struct field"))
    .collect();
  assert_eq!(fields.len(), 1);
  assert!(fields[0].name().is_none(), "a newtype field is unnamed");
  assert_eq!(
    fields[0].ty().expect("the field type").to_string(),
    "String"
  );

  let variants: Vec<_> = enumeration
    .variants()
    .iter()
    .map(|variant| variant.expect("a variant"))
    .collect();
  assert_eq!(variants.len(), 1);
  let variant_fields = variants[0].fields().expect("variant fields");
  let names: Vec<_> = variant_fields
    .fields()
    .iter()
    .map(|field| {
      field
        .expect("a variant field")
        .name()
        .expect("a named field")
        .value_token()
        .expect("the name token")
        .text_trimmed()
        .to_owned()
    })
    .collect();
  assert_eq!(names, ["radius"]);

  assert!(matches!(alias.ty(), Ok(AnyTogiType::TogiUnionType(_))));
}
