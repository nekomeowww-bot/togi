//! Grammar rules. Each rule emits `biome_parser` events; the tree shape they
//! produce must match `togi.ungram`.

mod expression;
mod jsx;
mod list;
mod pattern;
mod types;

use biome_parser::{
  CompletedMarker,
  Marker,
  Parser,
  TokenSet,
  diagnostic::expected_node,
  parse_lists::{ParseNodeList, ParseSeparatedList},
  parse_recovery::{ParseRecoveryTokenSet, RecoveryError, RecoveryResult},
  parsed_syntax::ParsedSyntax::{self, Absent, Present},
  token_set,
};

pub use self::expression::parse_expression;
use self::{
  expression::literal,
  list::Delimited,
  pattern::parse_pattern,
  types::{parse_field, parse_reference_type, parse_type, parse_type_parameters},
};
use crate::grammar::types::{parse_effect_row, parse_effect_sum, parse_return_type};
#[allow(
  clippy::enum_glob_use,
  reason = "syntax kinds read like grammar terminals"
)]
use crate::{
  TogiSyntaxKind::{self, *},
  parser::TogiParser,
};

/// Tokens that can start an item at the top level: a declaration, an import
/// or export, a doc comment or attribute, a top-level `let`, or the start of
/// an expression or assignment statement. Item recovery stops at the next
/// line that starts with one of these, so a junk line between items stays one
/// bogus item without swallowing the statement after it.
const ITEM_START: TokenSet<TogiSyntaxKind> = token_set![
  T![effect],
  T![fn],
  T![struct],
  T![enum],
  T![type],
  T![import],
  T![export],
  T![let],
  T![if],
  T![new],
  T![unsafe],
  T![self],
  T![true],
  T![false],
  T![#],
  T!['('],
  T!['['],
  T!['{'],
  T![-],
  T![+],
  T![!],
  IDENT,
  TOGI_NUMBER_LITERAL,
  TOGI_STRING_LITERAL,
  TOGI_STRING_HEAD,
  ERROR_TOKEN
];

pub fn parse_module(p: &mut TogiParser) {
  let m = p.start();
  p.eat(UNICODE_BOM);
  ItemList.parse_list(p);
  m.complete(p, TOGI_MODULE);
}

/// Reports a second statement or item on the same line (ADR-0008).
pub fn expect_line_break(p: &mut TogiParser, what: &str, end: TogiSyntaxKind) {
  if !p.at(EOF) && !p.at(end) && !p.has_preceding_line_break() {
    p.error(p.err_builder(
      format!("expected a line break after the {what}"),
      p.cur_range(),
    ));
  }
}

struct ItemList;

impl ParseNodeList for ItemList {
  type Kind = TogiSyntaxKind;
  type Parser<'source> = TogiParser<'source>;

  const LIST_KIND: Self::Kind = TOGI_ITEM_LIST;

  fn parse_element(&mut self, p: &mut Self::Parser<'_>) -> ParsedSyntax {
    let item = parse_item(p);
    if item.is_present() {
      expect_line_break(p, "item", EOF);
    }
    item
  }

  fn is_at_list_end(&self, p: &mut Self::Parser<'_>) -> bool {
    p.at(EOF)
  }

  fn recover(&mut self, p: &mut Self::Parser<'_>, parsed: ParsedSyntax) -> RecoveryResult {
    if let Present(item) = parsed {
      return Ok(item);
    }
    if p.at(EOF) {
      return Err(RecoveryError::Eof);
    }
    p.error(expected_node("item", p.cur_range(), p));
    // Skip to the next line that starts with an item, keeping the skipped tokens
    // in a bogus item so that nothing is lost.
    let m = p.start();
    p.bump_any();
    while !(p.at(EOF) || p.has_preceding_line_break() && p.at_ts(ITEM_START)) {
      p.bump_any();
    }
    Ok(m.complete(p, TOGI_BOGUS_ITEM))
  }
}

fn parse_item(p: &mut TogiParser) -> ParsedSyntax {
  if p.at(T![import]) {
    return Present(parse_import_declaration(p));
  }
  let m = p.start();
  let has_attributes = parse_attributes(p).is_present();
  let has_export = p.at(T![export]);
  if has_export {
    p.bump(T![export]);
  }
  if has_export {
    match p.cur() {
      T!['{'] => return Present(parse_export_named_declaration(p, m)),
      T![*] => return Present(parse_export_all_declaration(p, m)),
      T![default] => return Present(parse_export_default_declaration(p, m)),
      _ => {},
    }
  }
  match p.cur() {
    T![fn] => Present(parse_fn_declaration(p, m)),
    T![struct] => Present(parse_struct_declaration(p, m)),
    T![enum] => Present(parse_enum_declaration(p, m)),
    T![type] => Present(parse_type_alias_declaration(p, m)),
    T![effect] => Present(parse_effect_declaration(p, m)),
    _ =>
      if has_attributes || has_export {
        p.error(p.err_builder(
          "expected a declaration after the attribute or `export`",
          p.cur_range(),
        ));
        m.abandon(p);
        Absent
      } else {
        m.abandon(p);
        parse_top_level_statement(p)
      },
  }
}

/// A top-level `let`, assignment or expression statement: module-level code
/// runs as in JavaScript (`app.get(...)`, ADR-0018), reusing the block
/// statement nodes. `return` and `for` stay block-only.
fn parse_top_level_statement(p: &mut TogiParser) -> ParsedSyntax {
  match p.cur() {
    T![let] => Present(parse_let_statement(p)),
    _ => parse_expression_or_assignment_statement(p),
  }
}

/// `import { a, b } from 'x'`, `import X from 'x'` or
/// `import * as X from 'x'` (ADR-0018, ADR-0031). `import type` is not togi
/// syntax: it fails here and gets a habit diagnostic in ticket 10.
fn parse_import_declaration(p: &mut TogiParser) -> CompletedMarker {
  let m = p.start();
  p.bump(T![import]);
  parse_import_specifiers(p)
    .or_add_diagnostic(p, |p, range| expected_node("import specifiers", range, p));
  if parse_module_source_clause(p).is_absent() {
    p.error(p.err_builder("expected `from` and a module string", p.cur_range()));
  }
  m.complete(p, TOGI_IMPORT_DECLARATION)
}

fn parse_import_specifiers(p: &mut TogiParser) -> ParsedSyntax {
  match p.cur() {
    IDENT => {
      let m = p.start();
      parse_name(p).ok();
      Present(m.complete(p, TOGI_IMPORT_DEFAULT_SPECIFIER))
    },
    T![*] => {
      let m = p.start();
      p.bump(T![*]);
      p.expect(T![as]);
      parse_name(p).or_add_diagnostic(p, |p, range| expected_node("namespace name", range, p));
      Present(m.complete(p, TOGI_NAMESPACE_SPECIFIER))
    },
    T!['{'] => {
      let m = p.start();
      p.bump(T!['{']);
      p.with_newlines(false, |p| {
        Delimited {
          list_kind: TOGI_IMPORT_SPECIFIER_LIST,
          close: T!['}'],
          element_name: "import specifier",
          bogus_kind: TOGI_BOGUS,
          parse_element: parse_import_specifier,
        }
        .parse_list(p);
      });
      p.expect(T!['}']);
      Present(m.complete(p, TOGI_NAMED_IMPORTS))
    },
    _ => Absent,
  }
}

/// `a` or `a as b` inside an import or export list.
fn parse_module_specifier(p: &mut TogiParser, kind: TogiSyntaxKind) -> ParsedSyntax {
  if !p.at(IDENT) {
    return Absent;
  }
  let m = p.start();
  parse_name(p).ok();
  if p.at(T![as]) {
    p.bump(T![as]);
    parse_name(p).or_add_diagnostic(p, |p, range| expected_node("name", range, p));
  }
  Present(m.complete(p, kind))
}

fn parse_import_specifier(p: &mut TogiParser) -> ParsedSyntax {
  parse_module_specifier(p, TOGI_IMPORT_SPECIFIER)
}

fn parse_export_specifier(p: &mut TogiParser) -> ParsedSyntax {
  parse_module_specifier(p, TOGI_EXPORT_SPECIFIER)
}

/// `from './math.tg'`; the source is a plain string literal, never a template.
fn parse_module_source_clause(p: &mut TogiParser) -> ParsedSyntax {
  if !p.at(T![from]) {
    return Absent;
  }
  let m = p.start();
  p.bump(T![from]);
  if p.at(TOGI_STRING_LITERAL) {
    literal(p, TOGI_STRING_LITERAL_EXPRESSION);
  } else {
    p.error(p.err_builder("expected a module string", p.cur_range()));
  }
  Present(m.complete(p, TOGI_MODULE_SOURCE_CLAUSE))
}

/// `export { a, b } from './a.tg'`, or without `from` to export local names
/// (ADR-0018). The marker already holds any doc comments, attributes and the
/// `export` token.
fn parse_export_named_declaration(p: &mut TogiParser, m: Marker) -> CompletedMarker {
  p.bump(T!['{']);
  p.with_newlines(false, |p| {
    Delimited {
      list_kind: TOGI_EXPORT_SPECIFIER_LIST,
      close: T!['}'],
      element_name: "export specifier",
      bogus_kind: TOGI_BOGUS,
      parse_element: parse_export_specifier,
    }
    .parse_list(p);
  });
  p.expect(T!['}']);
  parse_module_source_clause(p).ok();
  m.complete(p, TOGI_EXPORT_NAMED_DECLARATION)
}

/// `export * from './a.tg'` or `export * as ns from './a.tg'` (ADR-0018).
fn parse_export_all_declaration(p: &mut TogiParser, m: Marker) -> CompletedMarker {
  p.bump(T![*]);
  if p.at(T![as]) {
    p.bump(T![as]);
    parse_name(p).or_add_diagnostic(p, |p, range| expected_node("namespace name", range, p));
  }
  parse_module_source_clause(p).ok();
  m.complete(p, TOGI_EXPORT_ALL_DECLARATION)
}

/// `export default expr` (ADR-0018). The expression must start on the same
/// line, as with `return`: a value on the next line is the next item.
fn parse_export_default_declaration(p: &mut TogiParser, m: Marker) -> CompletedMarker {
  p.bump(T![default]);
  if p.has_preceding_line_break() {
    p.error(p.err_builder("expected an expression after `default`", p.cur_range()));
  } else {
    parse_expression(p).or_add_diagnostic(p, |p, range| expected_node("expression", range, p));
  }
  m.complete(p, TOGI_EXPORT_DEFAULT_DECLARATION)
}

/// `#[...]` attributes on an item or variant (ADR-0009). Doc comments
/// (ADR-0010) are trivia, so they need no rule here; see `doc_comments.rs`.
fn parse_attributes(p: &mut TogiParser) -> ParsedSyntax {
  if !p.at(T![#]) {
    return Absent;
  }
  let m = p.start();
  let list = p.start();
  while p.at(T![#]) {
    parse_attribute(p);
  }
  list.complete(p, TOGI_ATTRIBUTE_LIST);
  Present(m.complete(p, TOGI_ATTRIBUTES))
}

fn parse_attribute(p: &mut TogiParser) {
  let m = p.start();
  p.bump(T![#]);
  p.expect(T!['[']);
  parse_name(p).or_add_diagnostic(p, |p, range| expected_node("attribute name", range, p));
  if p.at(T!['(']) {
    let arguments = p.start();
    p.bump(T!['(']);
    p.with_newlines(false, |p| {
      Delimited {
        list_kind: TOGI_ATTRIBUTE_ARGUMENT_LIST,
        close: T![')'],
        element_name: "attribute argument",
        bogus_kind: TOGI_BOGUS,
        parse_element: parse_attribute_argument,
      }
      .parse_list(p);
    });
    p.expect(T![')']);
    arguments.complete(p, TOGI_ATTRIBUTE_ARGUMENTS);
  }
  p.expect(T![']']);
  m.complete(p, TOGI_ATTRIBUTE);
}

fn parse_attribute_argument(p: &mut TogiParser) -> ParsedSyntax {
  if p.at(IDENT) && p.lookahead(1) == T![=] {
    let m = p.start();
    parse_name(p).ok();
    p.bump(T![=]);
    parse_expression(p).or_add_diagnostic(p, |p, range| expected_node("expression", range, p));
    return Present(m.complete(p, TOGI_ATTRIBUTE_ASSIGNMENT));
  }
  parse_expression(p)
}

/// `fn name(params) -> Type with e requires ... ensures ... = expr`, or a
/// method `fn Type::name(self, ...)`.
fn parse_fn_declaration(p: &mut TogiParser, m: Marker) -> CompletedMarker {
  p.bump(T![fn]);
  if at_method_receiver(p) {
    parse_method_receiver(p).ok();
  }
  parse_name(p).or_add_diagnostic(p, |p, range| expected_node("function name", range, p));
  parse_type_parameters(p).ok();
  parse_parameters(p);
  parse_return_type(p).ok();
  parse_effect_row(p).ok();
  parse_contract_clauses(p).ok();
  parse_function_body(p);
  m.complete(p, TOGI_FN_DECLARATION)
}

/// Whether the tokens at the cursor are a method receiver: a type name,
/// dotted or with arguments, followed by `::` (`Type::`, `Map<K, V>::`).
/// A plain `name<T>(...)` is a generic function, not a method, so the angle
/// brackets are skipped as a balanced run.
fn at_method_receiver(p: &mut TogiParser) -> bool {
  if !p.at(IDENT) {
    return false;
  }
  let mut index = 1;
  while p.lookahead(index) == T![.] && p.lookahead(index + 1) == IDENT {
    index += 2;
  }
  if p.lookahead(index) == T![<] {
    let mut depth = 0_usize;
    loop {
      match p.lookahead(index) {
        T![<] => depth += 1,
        T![>] => {
          depth -= 1;
          if depth == 0 {
            index += 1;
            break;
          }
        },
        EOF => return false,
        _ => {},
      }
      index += 1;
    }
  }
  p.lookahead(index) == T![::]
}

/// `Type::`, the receiver of a method declaration.
fn parse_method_receiver(p: &mut TogiParser) -> ParsedSyntax {
  let m = p.start();
  parse_reference_type(p);
  p.bump(T![::]);
  Present(m.complete(p, TOGI_METHOD_RECEIVER))
}

/// `requires expr` and `ensures expr` clauses, in any order, between a
/// function's signature and its body (ADR-0029). `result` in an `ensures`
/// clause is an ordinary name.
pub fn parse_contract_clauses(p: &mut TogiParser) -> ParsedSyntax {
  if !p.at(T![requires]) && !p.at(T![ensures]) {
    return Absent;
  }
  let m = p.start();
  let list = p.start();
  while p.at(T![requires]) || p.at(T![ensures]) {
    let clause = p.start();
    let kind = if p.at(T![requires]) {
      p.bump(T![requires]);
      TOGI_REQUIRES_CLAUSE
    } else {
      p.bump(T![ensures]);
      TOGI_ENSURES_CLAUSE
    };
    parse_expression(p).or_add_diagnostic(p, |p, range| expected_node("expression", range, p));
    clause.complete(p, kind);
  }
  list.complete(p, TOGI_CONTRACT_CLAUSE_LIST);
  Present(m.complete(p, TOGI_CONTRACT_CLAUSES))
}

/// `struct Order(items: Array<Item>)` or the newtype `struct UserId(String)`.
fn parse_struct_declaration(p: &mut TogiParser, m: Marker) -> CompletedMarker {
  p.bump(T![struct]);
  parse_name(p).or_add_diagnostic(p, |p, range| expected_node("struct name", range, p));
  parse_type_parameters(p).ok();
  if p.at(T!['(']) {
    let fields = p.start();
    p.bump(T!['(']);
    p.with_newlines(false, |p| {
      Delimited {
        list_kind: TOGI_FIELD_LIST,
        close: T![')'],
        element_name: "field",
        bogus_kind: TOGI_BOGUS,
        parse_element: parse_field,
      }
      .parse_list(p);
    });
    p.expect(T![')']);
    fields.complete(p, TOGI_STRUCT_FIELDS);
  }
  m.complete(p, TOGI_STRUCT_DECLARATION)
}

/// `enum Shape { Circle(radius: Number), Empty }` (ADR-0020).
fn parse_enum_declaration(p: &mut TogiParser, m: Marker) -> CompletedMarker {
  p.bump(T![enum]);
  parse_name(p).or_add_diagnostic(p, |p, range| expected_node("enum name", range, p));
  parse_type_parameters(p).ok();
  p.expect(T!['{']);
  p.with_newlines(false, |p| {
    Delimited {
      list_kind: TOGI_VARIANT_LIST,
      close: T!['}'],
      element_name: "variant",
      bogus_kind: TOGI_BOGUS,
      parse_element: parse_enum_variant,
    }
    .parse_list(p);
  });
  p.expect(T!['}']);
  m.complete(p, TOGI_ENUM_DECLARATION)
}

fn parse_enum_variant(p: &mut TogiParser) -> ParsedSyntax {
  if !p.at(IDENT) && !p.at(T![#]) {
    return Absent;
  }
  let m = p.start();
  parse_attributes(p).ok();
  parse_name(p).or_add_diagnostic(p, |p, range| expected_node("variant name", range, p));
  if p.at(T!['(']) {
    let fields = p.start();
    p.bump(T!['(']);
    p.with_newlines(false, |p| {
      Delimited {
        list_kind: TOGI_FIELD_LIST,
        close: T![')'],
        element_name: "field",
        bogus_kind: TOGI_BOGUS,
        parse_element: parse_field,
      }
      .parse_list(p);
    });
    p.expect(T![')']);
    fields.complete(p, TOGI_VARIANT_FIELDS);
  }
  Present(m.complete(p, TOGI_ENUM_VARIANT))
}

/// `type User = { name: String }`: `type` only ever names a structural type.
fn parse_type_alias_declaration(p: &mut TogiParser, m: Marker) -> CompletedMarker {
  p.bump(T![type]);
  parse_name(p).or_add_diagnostic(p, |p, range| expected_node("type name", range, p));
  parse_type_parameters(p).ok();
  if p.expect(T![=]) {
    parse_type(p).or_add_diagnostic(p, |p, range| expected_node("type", range, p));
  }
  m.complete(p, TOGI_TYPE_ALIAS_DECLARATION)
}

/// `effect Log { fn log(message: String) -> () }` (ADR-0016) or the alias
/// `effect App = Async + Js + Log` (ADR-0007). The two shapes share the
/// `effect name` prefix and complete as different node kinds.
fn parse_effect_declaration(p: &mut TogiParser, m: Marker) -> CompletedMarker {
  p.bump(T![effect]);
  parse_name(p).or_add_diagnostic(p, |p, range| expected_node("effect name", range, p));
  if p.at(T![=]) {
    p.bump(T![=]);
    parse_effect_sum(p).or_add_diagnostic(p, |p, range| expected_node("effect name", range, p));
    return m.complete(p, TOGI_EFFECT_ALIAS_DECLARATION);
  }
  if p.at(T!['{']) {
    p.bump(T!['{']);
    p.with_newlines(true, |p| EffectOperationList.parse_list(p));
    p.expect(T!['}']);
  } else {
    p.error(p.err_builder(
      "expected `{` with the effect operations or `=` with an effect alias",
      p.cur_range(),
    ));
  }
  m.complete(p, TOGI_EFFECT_DECLARATION)
}

struct EffectOperationList;

impl ParseNodeList for EffectOperationList {
  type Kind = TogiSyntaxKind;
  type Parser<'source> = TogiParser<'source>;

  const LIST_KIND: Self::Kind = TOGI_EFFECT_OPERATION_LIST;

  fn parse_element(&mut self, p: &mut Self::Parser<'_>) -> ParsedSyntax {
    let operation = parse_effect_operation(p);
    if operation.is_present() {
      expect_line_break(p, "effect operation", T!['}']);
    }
    operation
  }

  fn is_at_list_end(&self, p: &mut Self::Parser<'_>) -> bool {
    p.at(T!['}'])
  }

  fn recover(&mut self, p: &mut Self::Parser<'_>, parsed: ParsedSyntax) -> RecoveryResult {
    parsed.or_recover_with_token_set(
      p,
      &ParseRecoveryTokenSet::new(TOGI_BOGUS, token_set![T!['}']]).enable_recovery_on_line_break(),
      |p, range| expected_node("effect operation", range, p),
    )
  }
}

/// `fn log(message: String) -> ()` or `ctl abort(reason: String) -> Never`.
/// An operation is a signature only: typed parameters and an optional return
/// type (an omitted `-> ()` reads the same as on functions, ADR-0008).
fn parse_effect_operation(p: &mut TogiParser) -> ParsedSyntax {
  let kind = match p.cur() {
    T![fn] => TOGI_EFFECT_FN_OPERATION,
    T![ctl] => TOGI_EFFECT_CTL_OPERATION,
    _ => return Absent,
  };
  let m = p.start();
  p.bump_any();
  parse_name(p).or_add_diagnostic(p, |p, range| expected_node("operation name", range, p));
  parse_parameters(p);
  parse_return_type(p).ok();
  Present(m.complete(p, kind))
}

pub fn parse_name(p: &mut TogiParser) -> ParsedSyntax {
  if !p.at(IDENT) {
    return Absent;
  }
  let m = p.start();
  p.bump(IDENT);
  Present(m.complete(p, TOGI_NAME))
}

/// `(a, b: T)`. A method's first parameter may be `self`.
fn parse_parameters(p: &mut TogiParser) {
  let m = p.start();
  if p.expect(T!['(']) {
    p.with_newlines(false, |p| {
      Delimited {
        list_kind: TOGI_PARAMETER_LIST,
        close: T![')'],
        element_name: "parameter",
        bogus_kind: TOGI_BOGUS,
        parse_element: parse_parameter,
      }
      .parse_list(p);
    });
    p.expect(T![')']);
  }
  m.complete(p, TOGI_PARAMETERS);
}

fn parse_parameter(p: &mut TogiParser) -> ParsedSyntax {
  if !p.at(IDENT) && !p.at(T![self]) {
    return Absent;
  }
  let m = p.start();
  if p.at(T![self]) {
    // `self` is a keyword token; a parameter name is an identifier node, so
    // the token is remapped, as member names after `.` already are.
    let name = p.start();
    p.bump_remap(IDENT);
    name.complete(p, TOGI_NAME);
  } else {
    parse_name(p).ok();
  }
  if p.at(T![:]) {
    parse_type_annotation(p);
  }
  Present(m.complete(p, TOGI_PARAMETER))
}

/// `: Type`; the caller has checked the `:` is next.
fn parse_type_annotation(p: &mut TogiParser) {
  let m = p.start();
  p.bump(T![:]);
  parse_type(p).or_add_diagnostic(p, |p, range| expected_node("type", range, p));
  m.complete(p, TOGI_TYPE_ANNOTATION);
}

/// `= expr` or a block.
fn parse_function_body(p: &mut TogiParser) {
  match p.cur() {
    T![=] => {
      let m = p.start();
      p.bump(T![=]);
      parse_expression(p).or_add_diagnostic(p, |p, range| expected_node("expression", range, p));
      m.complete(p, TOGI_EXPRESSION_BODY);
    },
    T!['{'] => {
      parse_block(p);
    },
    _ => p.error(p.err_builder(
      "expected `=` or `{` to start the function body",
      p.cur_range(),
    )),
  }
}

/// `{ statements }`, where line breaks separate statements.
pub fn parse_block(p: &mut TogiParser) -> CompletedMarker {
  let m = p.start();
  p.bump(T!['{']);
  p.with_newlines(true, |p| StatementList.parse_list(p));
  p.expect(T!['}']);
  m.complete(p, TOGI_BLOCK_EXPRESSION)
}

struct StatementList;

impl ParseNodeList for StatementList {
  type Kind = TogiSyntaxKind;
  type Parser<'source> = TogiParser<'source>;

  const LIST_KIND: Self::Kind = TOGI_STATEMENT_LIST;

  fn parse_element(&mut self, p: &mut Self::Parser<'_>) -> ParsedSyntax {
    let statement = parse_statement(p);
    if statement.is_present() {
      expect_line_break(p, "statement", T!['}']);
    }
    statement
  }

  fn is_at_list_end(&self, p: &mut Self::Parser<'_>) -> bool {
    p.at(T!['}'])
  }

  fn recover(&mut self, p: &mut Self::Parser<'_>, parsed: ParsedSyntax) -> RecoveryResult {
    parsed.or_recover_with_token_set(
      p,
      &ParseRecoveryTokenSet::new(TOGI_BOGUS_STATEMENT, token_set![T!['}']])
        .enable_recovery_on_line_break(),
      |p, range| expected_node("statement", range, p),
    )
  }
}

fn parse_statement(p: &mut TogiParser) -> ParsedSyntax {
  match p.cur() {
    T![let] => Present(parse_let_statement(p)),
    T![return] => Present(parse_return_statement(p)),
    T![for] => Present(parse_for_statement(p)),
    _ => parse_expression_or_assignment_statement(p),
  }
}

/// `let pat (: Type)? = expr (else { ... })?`
///
/// An `else` on the line after the initializer still binds to this `let`:
/// it cannot start a statement, so the newline rule does not end the
/// statement before it.
fn parse_let_statement(p: &mut TogiParser) -> CompletedMarker {
  let m = p.start();
  p.bump(T![let]);
  parse_pattern(p).or_add_diagnostic(p, |p, range| expected_node("pattern", range, p));
  if p.at(T![:]) {
    parse_type_annotation(p);
  }
  if p.at(T![=]) {
    p.bump(T![=]);
    parse_expression(p).or_add_diagnostic(p, |p, range| expected_node("expression", range, p));
  } else {
    p.error(p.err_builder("expected `=` after the pattern", p.cur_range()));
  }
  if p.at(T![else]) {
    let else_clause = p.start();
    p.bump(T![else]);
    if p.at(T!['{']) {
      parse_block(p);
    } else {
      p.error(p.err_builder("expected `{` in the let-else clause", p.cur_range()));
    }
    else_clause.complete(p, TOGI_LET_ELSE_CLAUSE);
  }
  m.complete(p, TOGI_LET_STATEMENT)
}

/// `return` or `return expr`. A value on the next line is a new statement,
/// not the returned value: the newline rule ends the `return`.
fn parse_return_statement(p: &mut TogiParser) -> CompletedMarker {
  let m = p.start();
  p.bump(T![return]);
  if !p.has_preceding_line_break() {
    parse_expression(p).ok();
  }
  m.complete(p, TOGI_RETURN_STATEMENT)
}

/// `for pat in expr { ... }`
fn parse_for_statement(p: &mut TogiParser) -> CompletedMarker {
  let m = p.start();
  p.bump(T![for]);
  parse_pattern(p).or_add_diagnostic(p, |p, range| expected_node("pattern", range, p));
  p.expect(T![in]);
  parse_expression(p).or_add_diagnostic(p, |p, range| expected_node("expression", range, p));
  if p.at(T!['{']) {
    parse_block(p);
  } else {
    p.error(p.err_builder("expected `{` to start the for body", p.cur_range()));
  }
  m.complete(p, TOGI_FOR_STATEMENT)
}

/// An expression statement, or an assignment `target = value` when an `=`
/// follows the expression. Only a path, member or index expression is an
/// assignment target; anything else is diagnosed at the `=`.
fn parse_expression_or_assignment_statement(p: &mut TogiParser) -> ParsedSyntax {
  let m = p.start();
  let expression = parse_expression(p);
  if expression.is_absent() {
    m.abandon(p);
    return Absent;
  }
  if p.at(T![=]) {
    if !matches!(
      expression.kind(p),
      Some(TOGI_PATH_EXPRESSION | TOGI_MEMBER_EXPRESSION | TOGI_INDEX_EXPRESSION)
    ) {
      p.error(p.err_builder(
        "expected a name, member or index to assign to",
        p.cur_range(),
      ));
    }
    p.bump(T![=]);
    parse_expression(p).or_add_diagnostic(p, |p, range| expected_node("expression", range, p));
    return Present(m.complete(p, TOGI_ASSIGNMENT_STATEMENT));
  }
  Present(m.complete(p, TOGI_EXPRESSION_STATEMENT))
}
