//! Doc comments and attributes are reachable from an item through typed
//! accessors, as are the other new declaration parts (ADR-0009, ADR-0010).

use biome_rowan::{AstNodeList, AstSeparatedList};
use togi_syntax::{
  AnyTogiAttributeArgument,
  AnyTogiEffectTerm,
  AnyTogiItem,
  AnyTogiType,
  FileKind,
  TextRange,
  TextSize,
  TogiAttribute,
  TogiEffect,
  TogiImportDeclaration,
  TogiImportSpecifier,
  TogiName,
  parse,
};

fn name_text(name: &TogiName) -> String {
  name.to_string().trim().to_owned()
}

/// The sole named (`name: value`) argument of an attribute, as texts.
fn named_argument(attribute: &TogiAttribute) -> (String, String) {
  let arguments: Vec<_> = attribute
    .arguments()
    .expect("attribute arguments")
    .items()
    .iter()
    .collect();
  assert_eq!(arguments.len(), 1);
  let Ok(AnyTogiAttributeArgument::TogiAttributeAssignment(assignment)) = &arguments[0] else {
    panic!("expected a named argument, got {:?}", arguments[0]);
  };
  (
    assignment
      .name()
      .expect("the argument name")
      .value_token()
      .expect("the name token")
      .text_trimmed()
      .to_owned(),
    assignment
      .value()
      .expect("the argument value")
      .to_string()
      .trim()
      .to_owned(),
  )
}

fn default_name(declaration: &TogiImportDeclaration) -> String {
  name_text(
    &declaration
      .default_specifier()
      .expect("a default binding")
      .name()
      .expect("the default name"),
  )
}

fn only_import_specifier(declaration: &TogiImportDeclaration) -> TogiImportSpecifier {
  let specifiers: Vec<_> = declaration
    .specifiers()
    .expect("specifiers")
    .as_togi_named_imports()
    .expect("named imports")
    .specifiers()
    .iter()
    .map(|specifier| specifier.expect("an import specifier"))
    .collect();
  assert_eq!(specifiers.len(), 1);
  specifiers.into_iter().next().expect("the only specifier")
}

fn effect_row_names(term: &AnyTogiEffectTerm, names: &mut Vec<String>) {
  match term {
    AnyTogiEffectTerm::TogiEffect(effect) => names.push(effect_names(effect)),
    AnyTogiEffectTerm::TogiEffectSum(sum) => {
      effect_row_names(&sum.left().expect("the left effect"), names);
      effect_row_names(&sum.right().expect("the right effect"), names);
    },
  }
}

fn effect_names(effect: &TogiEffect) -> String {
  effect
    .name()
    .expect("an effect name")
    .value_token()
    .expect("the name token")
    .text_trimmed()
    .to_owned()
}

#[test]
fn doc_comments_attributes_and_signature_are_typed() {
  let source = "/** Adds. */\n\
                #[derive(Eq)]\n\
                #[requires(valid: 0 <= x)]\n\
                #[ensures(hit: result >= x)]\n\
                #[total]\n\
                export fn Shape::area<T, e>(self, x: Int) -> Int with Async + Js\n\
                = x\n";
  let parse = parse(source, FileKind::Tg);
  assert!(!parse.has_errors(), "{:?}", parse.diagnostics());

  let items: Vec<_> = parse.tree().items().iter().collect();
  let [AnyTogiItem::TogiFnDeclaration(function)] = items.as_slice() else {
    panic!("expected one function, got {items:?}");
  };

  let docs = function.doc_comments();
  assert_eq!(docs.len(), 1);
  assert_eq!(docs[0].text(), "/** Adds. */");

  let attributes: Vec<_> = function
    .attributes()
    .expect("attributes")
    .items()
    .iter()
    .collect();
  assert_eq!(attributes.len(), 4);
  let attribute_names: Vec<_> = attributes
    .iter()
    .map(|attribute| {
      attribute
        .name()
        .expect("the attribute name")
        .value_token()
        .expect("the name token")
        .text_trimmed()
        .to_owned()
    })
    .collect();
  assert_eq!(attribute_names, ["derive", "requires", "ensures", "total"]);
  // `#[requires(valid: …)]` / `#[ensures(hit: …)]` carry named arguments,
  // and the ensures value mentions `result` (ADR-0009, ADR-0029).
  assert_eq!(named_argument(&attributes[1]).0, "valid");
  assert_eq!(named_argument(&attributes[2]).0, "hit");
  assert!(
    named_argument(&attributes[2]).1.contains("result"),
    "ensures mentions `result`"
  );
  assert!(
    attributes[3].arguments().is_none(),
    "`#[total]` takes no arguments"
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

  let mut names = Vec::new();
  effect_row_names(
    &function
      .effects()
      .expect("effects")
      .effects()
      .expect("the effect row"),
    &mut names,
  );
  assert_eq!(names, ["Async", "Js"]);
}

#[test]
fn declarations_expose_their_parts() {
  let source = "struct UserId(String)\n\
                enum Shape {\n\
                  Circle { radius: Number },\n\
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

#[test]
fn import_forms_expose_their_parts() {
  let source = "import React, { useState } from 'react'\n\
                import X, * as Y from 'x'\n\
                import './styles.css'\n\
                import { default as DefaultThing } from 'x'\n\
                export { default } from './a.tg'\n";
  let parse = parse(source, FileKind::Tg);
  assert!(!parse.has_errors(), "{:?}", parse.diagnostics());

  let items: Vec<_> = parse.tree().items().iter().collect();
  let [
    AnyTogiItem::TogiImportDeclaration(first),
    AnyTogiItem::TogiImportDeclaration(second),
    AnyTogiItem::TogiImportDeclaration(side_effect),
    AnyTogiItem::TogiImportDeclaration(keyword),
    AnyTogiItem::TogiExportNamedDeclaration(exported),
  ] = items.as_slice()
  else {
    panic!("expected four imports and one export, got {items:?}");
  };

  assert_eq!(default_name(first), "React");
  assert!(first.comma_token().is_some(), "the separating comma");
  assert!(
    first
      .specifiers()
      .expect("specifiers")
      .as_togi_named_imports()
      .is_some(),
    "named specifiers after the default"
  );
  assert!(
    first
      .source_clause()
      .expect("a source clause")
      .from_token()
      .is_some(),
    "`from` before the module string"
  );

  assert_eq!(default_name(second), "X");
  assert_eq!(
    name_text(
      &second
        .specifiers()
        .expect("specifiers")
        .as_togi_namespace_specifier()
        .expect("a namespace specifier")
        .name()
        .expect("the namespace name")
    ),
    "Y"
  );

  assert!(side_effect.default_specifier().is_none(), "no bindings");
  assert!(side_effect.specifiers().is_none(), "no bindings");
  let source_clause = side_effect.source_clause().expect("a source clause");
  assert!(
    source_clause.from_token().is_none(),
    "a side-effect import has no `from`"
  );
  assert_eq!(
    source_clause
      .source()
      .expect("the module string")
      .to_string(),
    "'./styles.css'"
  );

  assert!(
    keyword.default_specifier().is_none(),
    "`default` here is a specifier name, not the default binding"
  );
  let specifier = only_import_specifier(keyword);
  assert_eq!(
    name_text(&specifier.name().expect("the imported name")),
    "default"
  );
  assert_eq!(
    name_text(&specifier.alias().expect("the local alias")),
    "DefaultThing"
  );

  let exported_specifiers: Vec<_> = exported
    .specifiers()
    .iter()
    .map(|specifier| specifier.expect("an export specifier"))
    .collect();
  assert_eq!(exported_specifiers.len(), 1);
  let exported = &exported_specifiers[0];
  assert_eq!(
    name_text(&exported.name().expect("the exported name")),
    "default"
  );
  assert!(
    exported.alias().is_none(),
    "`default` stands alone in a re-export"
  );
}

#[test]
fn effect_row_comma_is_a_diagnostic_with_a_plus_fix() {
  let source = "fn withComma() with Async, Js = 1\n";
  let parsed = parse(source, FileKind::Tg);
  assert!(parsed.has_errors(), "a comma row must not parse cleanly");
  let [diagnostic] = parsed.diagnostics() else {
    panic!("expected one diagnostic, got {:?}", parsed.diagnostics());
  };
  assert!(
    diagnostic
      .message()
      .contains("expected `+` between effects"),
    "unexpected message: {}",
    diagnostic.message()
  );
  let [fix] = diagnostic.fixes() else {
    panic!("expected one fix, got {:?}", diagnostic.fixes());
  };
  assert_eq!(fix.message, "replace `,` with `+`");
  let [edit] = fix.edits.as_slice() else {
    panic!("expected one edit, got {:?}", fix.edits);
  };
  let comma = source.find(',').expect("the comma in the source");
  assert_eq!(
    edit.range,
    TextRange::new(
      TextSize::try_from(comma).expect("comma fits"),
      TextSize::try_from(comma + 1).expect("comma fits")
    )
  );
  assert_eq!(edit.replacement, "+");
  // And the `+` spelling itself parses cleanly (ADR-0007).
  let plus_source = "fn withPlus() with Async + Js = 1\n";
  let plus_parse = parse(plus_source, FileKind::Tg);
  assert!(
    !plus_parse.has_errors(),
    "a `+` row must parse cleanly: {:?}",
    plus_parse.diagnostics()
  );
}

#[test]
fn removed_keywords_are_ordinary_identifiers_and_contracts_are_attributes() {
  // `do`, `requires` and `ensures` are no longer keywords (ADR-0008,
  // ADR-0029): they bind and read as ordinary names.
  let source = "let do = 1\nlet requires = 2\nlet ensures = 3\n\
                fn f(do, requires, ensures) = do + requires + ensures\n";
  let parsed = parse(source, FileKind::Tg);
  assert!(
    !parsed.has_errors(),
    "`do`/`requires`/`ensures` as identifiers must parse cleanly: {:?}",
    parsed.diagnostics()
  );
  // Contracts use `#[...]` attributes under the existing syntax.
  let source = "#[requires(valid: index < xs.length)]\n\
                #[ensures(hit: result == Some(index))]\n\
                #[total]\n\
                fn find(xs: Array<Int>, index: Int) = index\n";
  let parsed = parse(source, FileKind::Tg);
  assert!(
    !parsed.has_errors(),
    "contract attributes must parse cleanly: {:?}",
    parsed.diagnostics()
  );
}
