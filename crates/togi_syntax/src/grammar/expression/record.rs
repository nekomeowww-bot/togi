use biome_parser::{
  CompletedMarker,
  Parser,
  diagnostic::expected_node,
  parsed_syntax::ParsedSyntax::{self, Absent, Present},
  token_source::TokenSource,
};
use biome_rowan::TextRange;

/// `{ name, key: value, 'Content-Type': value }`. In expression position `{`
/// always starts a record; blocks only appear as bodies.
use super::parse_expression;
use super::{
  super::{expect_closing_brace, parse_block, parse_name},
  at_keyword_name,
  control::parse_spread_expression,
  primary::literal,
};
#[allow(
  clippy::enum_glob_use,
  reason = "syntax kinds read like grammar terminals"
)]
use crate::{
  TogiSyntaxKind::*,
  diagnostics::{Fix, FixSafety, TextEdit},
  grammar::types::parse_field_name,
  parser::TogiParser,
};
pub(super) fn parse_record(p: &mut TogiParser) -> CompletedMarker {
  // `{ let a = …; … }` in expression position is a multi-statement block
  // (the Rust habit): parse it as a block under a diagnostic. There is no
  // `do { … }` form (ADR-0008): a multi-statement computation extracts a
  // local `fn` or uses a block body / closure instead.
  if p.lookahead(1) == T![let] {
    let block = parse_block(p);
    let range = block.range(p);
    p.error(
      p.err_builder("records cannot contain statements", range)
        .with_hint(
          "extract a local `fn` or use a block body / closure for a \
         multi-statement computation: `(() => { … })()`",
        ),
    );
    return block;
  }
  let m = p.start();
  let open_range = p.cur_range();
  p.bump(T!['{']);
  p.with_newlines(false, |p| {
    // A hand-rolled member list: fields separated only by a line break get
    // the add-a-comma habit (ADR-0008) instead of a generic `expected ','`.
    let list = p.start();
    loop {
      if p.at(T!['}']) || p.at(EOF) {
        break;
      }
      let member = parse_record_member(p);
      let Present(member) = member else {
        p.error(expected_node("record field", p.cur_range(), p));
        while !p.at(T![,]) && !p.at(T!['}']) && !p.at(EOF) {
          p.bump_any();
        }
        if !p.eat(T![,]) {
          break;
        }
        continue;
      };
      let member_end = member.range(p).end();
      if p.at(T!['}']) || p.at(EOF) {
        break;
      }
      if p.eat(T![,]) {
        continue;
      }
      if at_record_member_start(p) {
        let field_range = p.cur_range();
        p.error(
          p.err_builder("expected `,` between record fields", field_range)
            .with_hint("add a `,` after each field: `{ a: 1, b: 2 }`"),
        );
        p.add_fix(field_range, Fix {
          safety: FixSafety::Exact,
          message: "add a `,` after the field".to_owned(),
          edits: vec![TextEdit {
            range: TextRange::empty(member_end),
            replacement: ",".to_owned(),
          }],
        });
        continue;
      }
      p.error(expected_node("record field", p.cur_range(), p));
      break;
    }
    list.complete(p, TOGI_RECORD_MEMBER_LIST);
  });
  expect_closing_brace(p, open_range);
  m.complete(p, TOGI_RECORD_EXPRESSION)
}

/// Whether the current token can start a record member: a shorthand or
/// named field, or a spread.
pub(super) fn at_record_member_start(p: &mut TogiParser) -> bool {
  p.at(T![...])
    || ((p.at(IDENT) || at_keyword_name(p) || p.cur().is_plain_string_literal())
      && matches!(p.lookahead(1), T![:] | T![,] | T!['}']))
}

#[allow(
  clippy::too_many_lines,
  reason = "one rule per record-member habit (method shorthand, spreads, fields)"
)]
pub(super) fn parse_record_member(p: &mut TogiParser) -> ParsedSyntax {
  // `{ greet() { … } }` is the object method shorthand habit (ADR-0008):
  // in togi a method is a field holding a closure, `greet: () => { … }`.
  // The name, parameter list and block stay flat in a bogus member; the
  // fix inserts `: ` before the parameter list and ` =>` after it.
  if (p.at(IDENT) || at_keyword_name(p)) && p.lookahead(1) == T!['('] {
    let m = p.start();
    let name_range = p.cur_range();
    if p.at(IDENT) {
      parse_name(p).ok();
    } else {
      parse_field_name(p);
    }
    let name_end = name_range.end();
    let mut depth = 0_usize;
    let mut params_end = name_end;
    loop {
      if p.at(EOF) {
        break;
      }
      if p.at(T!['(']) {
        depth += 1;
      } else if p.at(T![')']) {
        depth -= 1;
        params_end = p.cur_range().end();
      }
      p.bump_any();
      if depth == 0 {
        break;
      }
    }
    if p.at(T!['{']) {
      parse_block(p);
    }
    let completed = m.complete(p, TOGI_BOGUS);
    let range = completed.range(p);
    let name = p.source().text()[usize::from(range.start()) .. usize::from(name_end)]
      .trim()
      .to_owned();
    p.error(
      p.err_builder("object method shorthand is not togi syntax", range)
        .with_hint(format!(
          "write the method as a field holding a closure: `{name}: () => {{ … }}`"
        )),
    );
    p.add_fix(range, Fix {
      safety: FixSafety::Exact,
      message: format!("rewrite the method as `{name}: () => {{ … }}`"),
      edits: vec![
        TextEdit {
          range: TextRange::empty(name_end),
          replacement: ": ".to_owned(),
        },
        TextEdit {
          range: TextRange::empty(params_end),
          replacement: " =>".to_owned(),
        },
      ],
    });
    return Present(completed);
  }
  // Spread, as in JavaScript: `{ ...base, b: 3 }` (ADR-0008). Rust's
  // `{ ..base }` gets a diagnostic whose fix is `...`; the token is remapped
  // to `...` so the member parses as a plain spread either way.
  if p.at(T![...]) {
    return Present(parse_spread_expression(p));
  }
  if p.at(T![..]) {
    let range = p.cur_range();
    let m = p.start();
    p.bump_remap(T![...]);
    parse_expression(p).or_add_diagnostic(p, |p, range| expected_node("expression", range, p));
    let completed = m.complete(p, TOGI_SPREAD_EXPRESSION);
    p.error(
      p.err_builder("`..` is not spread syntax in a record", range)
        .with_hint("spread uses `...`, as in JavaScript: `{ ...base }`"),
    );
    p.add_fix(range, Fix {
      safety: FixSafety::Exact,
      message: "replace `..` with `...`".to_owned(),
      edits: vec![TextEdit {
        range,
        replacement: "...".to_owned(),
      }],
    });
    return Present(completed);
  }
  let m = p.start();
  // A key may be any keyword (`{ type: 'chat' }` as a value, as patterns
  // already accepted); it is remapped to an identifier name, like member
  // names after `.`.
  let named_key = (p.at(IDENT) || at_keyword_name(p)) && p.lookahead(1) == T![:];
  match p.cur() {
    IDENT if p.lookahead(1) != T![:] => {
      parse_name(p).ok();
      Present(m.complete(p, TOGI_SHORTHAND_RECORD_FIELD))
    },
    _ if named_key || p.cur().is_plain_string_literal() => {
      if p.cur().is_plain_string_literal() {
        literal(p, TOGI_STRING_LITERAL_EXPRESSION);
      } else {
        parse_field_name(p);
      }
      p.expect(T![:]);
      // Inside `{…}` a struct literal is safe in a header (ADR-0008).
      p.with_struct_literals_banned(false, |p| {
        parse_expression(p).or_add_diagnostic(p, |p, range| expected_node("expression", range, p));
      });
      Present(m.complete(p, TOGI_RECORD_FIELD))
    },
    _ => {
      m.abandon(p);
      Absent
    },
  }
}
