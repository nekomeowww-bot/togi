//! Patterns: what `let`, `if let` and `for` bind. Ticket 04 scope is the
//! wildcard, identifiers (optionally `mut`), tuples and simple variant calls
//! such as `Some(x)`; ticket 05 adds literals, named fields and records.
//!
//! A bare name with no arguments is an identifier pattern, so a nullary
//! variant written bare (`None`) binds as an identifier for now; a name
//! followed by `(` or `::` is a variant pattern.

use biome_parser::{
  CompletedMarker,
  Parser,
  diagnostic::expected_node,
  parse_lists::ParseSeparatedList,
  parsed_syntax::ParsedSyntax::{self, Absent, Present},
};

use super::{expression::parse_path_segment_list, list::Delimited, parse_name};
#[allow(
  clippy::enum_glob_use,
  reason = "syntax kinds read like grammar terminals"
)]
use crate::{TogiSyntaxKind::*, parser::TogiParser};

pub fn parse_pattern(p: &mut TogiParser) -> ParsedSyntax {
  let marker = match p.cur() {
    IDENT if p.cur_text() == "_" => {
      let m = p.start();
      p.bump(IDENT);
      m.complete(p, TOGI_WILDCARD_PATTERN)
    },
    IDENT if p.lookahead(1) == T!['('] || p.lookahead(1) == T![::] => parse_variant_pattern(p),
    T![mut] | IDENT => parse_identifier_pattern(p),
    T!['('] => parse_tuple_pattern(p),
    _ => return Absent,
  };
  Present(marker)
}

/// `mut? name`
fn parse_identifier_pattern(p: &mut TogiParser) -> CompletedMarker {
  let m = p.start();
  if p.at(T![mut]) {
    p.bump(T![mut]);
  }
  parse_name(p).or_add_diagnostic(p, |p, range| expected_node("name", range, p));
  m.complete(p, TOGI_IDENTIFIER_PATTERN)
}

/// `(a, b)`; a parenthesised single pattern is a one-element tuple pattern.
fn parse_tuple_pattern(p: &mut TogiParser) -> CompletedMarker {
  let m = p.start();
  p.bump(T!['(']);
  p.with_newlines(false, |p| {
    Delimited {
      list_kind: TOGI_PATTERN_LIST,
      close: T![')'],
      element_name: "pattern",
      bogus_kind: TOGI_BOGUS_PATTERN,
      parse_element: parse_pattern,
    }
    .parse_list(p);
  });
  p.expect(T![')']);
  m.complete(p, TOGI_TUPLE_PATTERN)
}

/// `Some(x)`, `Shape::Circle(radius)`, `Shape::Empty`
fn parse_variant_pattern(p: &mut TogiParser) -> CompletedMarker {
  let m = p.start();
  parse_path_segment_list(p);
  if p.at(T!['(']) {
    let arguments = p.start();
    p.bump(T!['(']);
    p.with_newlines(false, |p| {
      Delimited {
        list_kind: TOGI_PATTERN_LIST,
        close: T![')'],
        element_name: "pattern",
        bogus_kind: TOGI_BOGUS_PATTERN,
        parse_element: parse_pattern,
      }
      .parse_list(p);
    });
    p.expect(T![')']);
    arguments.complete(p, TOGI_VARIANT_PATTERN_ARGUMENTS);
  }
  m.complete(p, TOGI_VARIANT_PATTERN)
}
