//! Types. Only named types with type arguments so far; ticket 06 adds the rest.

use biome_parser::{
  Parser,
  diagnostic::expected_node,
  parse_lists::ParseSeparatedList,
  parsed_syntax::ParsedSyntax::{self, Absent, Present},
};

use super::{list::Delimited, parse_name};
#[allow(
  clippy::enum_glob_use,
  reason = "syntax kinds read like grammar terminals"
)]
use crate::{TogiSyntaxKind::*, parser::TogiParser};

pub fn parse_type(p: &mut TogiParser) -> ParsedSyntax {
  if !p.at(IDENT) {
    return Absent;
  }
  let m = p.start();
  let names = p.start();
  parse_name(p).ok();
  while p.at(T![.]) {
    p.bump(T![.]);
    parse_name(p).or_add_diagnostic(p, |p, range| expected_node("type name", range, p));
  }
  names.complete(p, TOGI_TYPE_NAME_LIST);
  if p.at(T![<]) {
    parse_type_arguments(p);
  }
  Present(m.complete(p, TOGI_REFERENCE_TYPE))
}

/// `<T, U>`
pub fn parse_type_arguments(p: &mut TogiParser) {
  let m = p.start();
  p.bump(T![<]);
  p.with_newlines(false, |p| {
    Delimited {
      list_kind: TOGI_TYPE_ARGUMENT_LIST,
      close: T![>],
      element_name: "type",
      bogus_kind: TOGI_BOGUS_TYPE,
      parse_element: parse_type,
    }
    .parse_list(p);
  });
  p.expect(T![>]);
  m.complete(p, TOGI_TYPE_ARGUMENTS);
}
