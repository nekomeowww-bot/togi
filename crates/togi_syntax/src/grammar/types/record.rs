use biome_parser::{
  CompletedMarker,
  Parser,
  diagnostic::expected_node,
  parsed_syntax::ParsedSyntax::{self, Absent, Present},
};

use super::{super::expect_closing_brace, parse_type};
use crate::diagnostics::{Fix, FixSafety, TextEdit};
#[allow(
  clippy::enum_glob_use,
  reason = "syntax kinds read like grammar terminals"
)]
use crate::{
  TogiSyntaxKind::{self, *},
  parser::TogiParser,
};
/// `{ name: String, email: Option<String> }`. A hand-rolled field list:
/// `;` between fields is the TypeScript habit (ADR-0008), diagnosed with
/// a fix to `,` and remapped so the field list still parses; fields
/// separated only by a line break get the add-a-comma habit.
pub(super) fn parse_record_type(p: &mut TogiParser) -> CompletedMarker {
  let m = p.start();
  let open_range = p.cur_range();
  p.bump(T!['{']);
  p.with_newlines(false, |p| {
    p.with_pipe_parameters(false, |p| {
      let list = p.start();
      loop {
        if p.at(T!['}']) || p.at(EOF) {
          break;
        }
        let field = parse_field(p);
        let Present(field) = field else {
          p.error(expected_node("field", p.cur_range(), p));
          while !p.at(T![,]) && !p.at(T![;]) && !p.at(T!['}']) && !p.at(EOF) {
            p.bump_any();
          }
          if p.at(T![;]) {
            p.bump_remap(T![,]);
            continue;
          }
          if !p.eat(T![,]) {
            break;
          }
          continue;
        };
        let field_end = field.range(p).end();
        if p.at(T!['}']) || p.at(EOF) {
          break;
        }
        if p.at(T![;]) {
          let semi_range = p.cur_range();
          p.bump_remap(T![,]);
          p.error(
            p.err_builder("expected `,` between type fields, not `;`", semi_range)
              .with_hint("separate type fields with `,`: `{ a: Int, b: String }`"),
          );
          p.add_fix(semi_range, Fix {
            safety: FixSafety::Exact,
            message: "replace `;` with `,`".to_owned(),
            edits: vec![TextEdit {
              range: semi_range,
              replacement: ",".to_owned(),
            }],
          });
          continue;
        }
        if p.eat(T![,]) {
          continue;
        }
        if is_field_name_start(p) || p.at(T!['{']) || p.at(T!['(']) || p.at(T![fn]) {
          let field_range = p.cur_range();
          p.error(
            p.err_builder("expected `,` between type fields", field_range)
              .with_hint("add a `,` after each field: `{ a: Int, b: String }`"),
          );
          p.add_fix(field_range, Fix {
            safety: FixSafety::Exact,
            message: "add a `,` after the field".to_owned(),
            edits: vec![TextEdit {
              range: biome_rowan::TextRange::empty(field_end),
              replacement: ",".to_owned(),
            }],
          });
          continue;
        }
        p.error(expected_node("field", p.cur_range(), p));
        break;
      }
      list.complete(p, TOGI_FIELD_LIST);
    });
  });
  expect_closing_brace(p, open_range);
  m.complete(p, TOGI_RECORD_TYPE)
}

/// `name: Type` (the name may be any keyword, as in JavaScript), or a bare
/// `Type` for a struct newtype field.
pub fn parse_field(p: &mut TogiParser) -> ParsedSyntax {
  let m = p.start();
  if is_field_name_start(p) && p.lookahead(1) == T![:] {
    parse_field_name(p);
    p.bump(T![:]);
    parse_type(p).or_add_diagnostic(p, |p, range| expected_node("type", range, p));
    return Present(m.complete(p, TOGI_FIELD));
  }
  if parse_type(p).is_absent() {
    m.abandon(p);
    return Absent;
  }
  Present(m.complete(p, TOGI_FIELD))
}

pub(super) fn is_field_name_start(p: &mut TogiParser) -> bool {
  p.at(IDENT) || TogiSyntaxKind::from_keyword(p.cur_text()).is_some()
}

/// A field name: an identifier or a keyword remapped to an identifier, so that
/// a variant field may be called `type` (ADR-0020).
pub fn parse_field_name(p: &mut TogiParser) {
  let m = p.start();
  p.bump_remap(IDENT);
  m.complete(p, TOGI_NAME);
}
