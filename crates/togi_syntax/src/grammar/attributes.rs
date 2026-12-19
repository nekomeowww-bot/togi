use biome_parser::{
  Parser,
  diagnostic::expected_node,
  parse_lists::ParseSeparatedList,
  parsed_syntax::ParsedSyntax::{self, Absent, Present},
};

use super::{expression::parse_expression, list::Delimited, parse_name};
#[allow(
  clippy::enum_glob_use,
  reason = "syntax kinds read like grammar terminals"
)]
use crate::{
  TogiSyntaxKind::*,
  diagnostics::{Fix, FixSafety, TextEdit},
  parser::TogiParser,
};
/// `#[...]` attributes on an item or variant (ADR-0009). Doc comments
/// (ADR-0010) are trivia, so they need no rule here; see `doc_comments.rs`.
pub(super) fn parse_attributes(p: &mut TogiParser) -> ParsedSyntax {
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
pub(super) fn parse_attribute(p: &mut TogiParser) {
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
pub(super) fn parse_attribute_argument(p: &mut TogiParser) -> ParsedSyntax {
  // Named attribute arguments use `:` like record fields (ADR-0009); Rust's
  // `=` gets a diagnostic whose fix is `:`, remapped so the argument parses
  // as a plain named argument either way.
  if p.at(IDENT) && p.lookahead(1) == T![:] {
    let m = p.start();
    parse_name(p).ok();
    p.bump(T![:]);
    parse_expression(p).or_add_diagnostic(p, |p, range| expected_node("expression", range, p));
    return Present(m.complete(p, TOGI_ATTRIBUTE_ASSIGNMENT));
  }
  if p.at(IDENT) && p.lookahead(1) == T![=] {
    let m = p.start();
    parse_name(p).ok();
    let range = p.cur_range();
    p.bump_remap(T![:]);
    parse_expression(p).or_add_diagnostic(p, |p, range| expected_node("expression", range, p));
    let completed = m.complete(p, TOGI_ATTRIBUTE_ASSIGNMENT);
    p.error(
      p.err_builder(
        "expected `:` for a named attribute argument, not `=`",
        range,
      )
      .with_hint("named attribute arguments use `:` like record fields: `reason: '…'`"),
    );
    p.add_fix(range, Fix {
      safety: FixSafety::Exact,
      message: "replace `=` with `:`".to_owned(),
      edits: vec![TextEdit {
        range,
        replacement: ":".to_owned(),
      }],
    });
    return Present(completed);
  }
  parse_expression(p)
}
