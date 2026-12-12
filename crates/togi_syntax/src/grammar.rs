//! Grammar rules. Each rule emits `biome_parser` events; the tree shape they
//! produce must match `togi.ungram`.

use biome_parser::{
  CompletedMarker,
  Parser,
  TokenSet,
  diagnostic::expected_node,
  parse_lists::ParseNodeList,
  parse_recovery::{RecoveryError, RecoveryResult},
  parsed_syntax::ParsedSyntax::{self, Absent, Present},
  token_set,
};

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

struct ItemList;

impl ParseNodeList for ItemList {
  type Kind = TogiSyntaxKind;
  type Parser<'source> = TogiParser<'source>;

  const LIST_KIND: Self::Kind = TOGI_ITEM_LIST;

  fn parse_element(&mut self, p: &mut Self::Parser<'_>) -> ParsedSyntax {
    let item = parse_item(p);
    if item.is_present() && !p.at(EOF) && !p.has_preceding_line_break() {
      p.error(p.err_builder("expected a line break after the item", p.cur_range()));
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

/// `fn name() = expr`
fn parse_fn_declaration(p: &mut TogiParser) -> CompletedMarker {
  let m = p.start();
  p.bump(T![fn]);
  if parse_name(p).is_absent() {
    p.error(expected_node("function name", p.cur_range(), p));
  }
  p.expect(T!['(']);
  p.expect(T![')']);
  p.expect(T![=]);
  if parse_expression(p).is_absent() {
    p.error(expected_node("expression", p.cur_range(), p));
  }
  m.complete(p, TOGI_FN_DECLARATION)
}

fn parse_name(p: &mut TogiParser) -> ParsedSyntax {
  if !p.at(IDENT) {
    return Absent;
  }
  let m = p.start();
  p.bump(IDENT);
  Present(m.complete(p, TOGI_NAME))
}

fn parse_expression(p: &mut TogiParser) -> ParsedSyntax {
  match p.cur() {
    TOGI_NUMBER_LITERAL => {
      let m = p.start();
      p.bump(TOGI_NUMBER_LITERAL);
      Present(m.complete(p, TOGI_NUMBER_LITERAL_EXPRESSION))
    },
    ERROR_TOKEN => {
      // The lexer already reported it.
      let m = p.start();
      p.bump(ERROR_TOKEN);
      Present(m.complete(p, TOGI_BOGUS_EXPRESSION))
    },
    _ => Absent,
  }
}
