//! Grammar rules. Each rule emits `biome_parser` events; the tree shape they
//! produce must match `togi.ungram`.

mod expression;
mod list;
mod types;

use biome_parser::{
  CompletedMarker,
  Parser,
  TokenSet,
  diagnostic::expected_node,
  parse_lists::{ParseNodeList, ParseSeparatedList},
  parse_recovery::{ParseRecoveryTokenSet, RecoveryError, RecoveryResult},
  parsed_syntax::ParsedSyntax::{self, Absent, Present},
  token_set,
};

pub use self::expression::parse_expression;
use self::{list::Delimited, types::parse_type};
#[allow(
  clippy::enum_glob_use,
  reason = "syntax kinds read like grammar terminals"
)]
use crate::{
  TogiSyntaxKind::{self, *},
  parser::TogiParser,
};

/// Tokens that can start an item.
const ITEM_START: TokenSet<TogiSyntaxKind> = token_set![T![fn]];

pub fn parse_module(p: &mut TogiParser) {
  let m = p.start();
  p.eat(UNICODE_BOM);
  ItemList.parse_list(p);
  m.complete(p, TOGI_MODULE);
}

/// Reports a second statement or item on the same line (ADR-0008).
fn expect_line_break(p: &mut TogiParser, what: &str, end: TogiSyntaxKind) {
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
  match p.cur() {
    T![fn] => Present(parse_fn_declaration(p)),
    _ => Absent,
  }
}

/// `fn name(params) = expr` or `fn name(params) { ... }`
fn parse_fn_declaration(p: &mut TogiParser) -> CompletedMarker {
  let m = p.start();
  p.bump(T![fn]);
  parse_name(p).or_add_diagnostic(p, |p, range| expected_node("function name", range, p));
  parse_parameters(p);
  parse_function_body(p);
  m.complete(p, TOGI_FN_DECLARATION)
}

pub fn parse_name(p: &mut TogiParser) -> ParsedSyntax {
  if !p.at(IDENT) {
    return Absent;
  }
  let m = p.start();
  p.bump(IDENT);
  Present(m.complete(p, TOGI_NAME))
}

/// `(a, b: T)`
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
  if !p.at(IDENT) {
    return Absent;
  }
  let m = p.start();
  parse_name(p).ok();
  if p.at(T![:]) {
    let annotation = p.start();
    p.bump(T![:]);
    parse_type(p).or_add_diagnostic(p, |p, range| expected_node("type", range, p));
    annotation.complete(p, TOGI_TYPE_ANNOTATION);
  }
  Present(m.complete(p, TOGI_PARAMETER))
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
  let m = p.start();
  if parse_expression(p).is_absent() {
    m.abandon(p);
    return Absent;
  }
  Present(m.complete(p, TOGI_EXPRESSION_STATEMENT))
}
