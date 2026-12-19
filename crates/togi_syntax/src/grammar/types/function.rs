use biome_parser::{
  CompletedMarker,
  Parser,
  diagnostic::expected_node,
  parse_lists::ParseSeparatedList,
  parsed_syntax::ParsedSyntax::{self, Absent, Present},
};

use super::{
  super::{list::Delimited, parse_name},
  parse_type,
  primary::parse_type_arguments,
};
use crate::diagnostics::{Fix, FixSafety, TextEdit};
#[allow(
  clippy::enum_glob_use,
  reason = "syntax kinds read like grammar terminals"
)]
use crate::{TogiSyntaxKind::*, parser::TogiParser};
/// `fn(T, U) -> V with e`
pub(super) fn parse_function_type(p: &mut TogiParser) -> CompletedMarker {
  let m = p.start();
  p.bump(T![fn]);
  let parameters = p.start();
  if p.expect(T!['(']) {
    p.with_newlines(false, |p| {
      p.with_pipe_parameters(false, |p| {
        Delimited {
          list_kind: TOGI_FUNCTION_TYPE_PARAMETER_LIST,
          close: T![')'],
          element_name: "type",
          bogus_kind: TOGI_BOGUS_TYPE,
          parse_element: parse_type,
        }
        .parse_list(p);
      });
    });
    p.expect(T![')']);
  } else {
    // As in match arms: complete an empty list so the typed
    // `items()` accessor never reads a vacant slot.
    let items = p.start();
    items.complete(p, TOGI_FUNCTION_TYPE_PARAMETER_LIST);
  }
  parameters.complete(p, TOGI_FUNCTION_TYPE_PARAMETERS);
  parse_return_type(p).ok();
  parse_effect_row(p).ok();
  m.complete(p, TOGI_FUNCTION_TYPE)
}

/// `-> Type`. A `: Type` (the TS habit) is remapped to `->` under a
/// diagnostic whose fix rewrites it.
pub fn parse_return_type(p: &mut TogiParser) -> ParsedSyntax {
  if p.at(T![:]) {
    let m = p.start();
    let range = p.cur_range();
    p.bump_remap(T![->]);
    parse_type(p).or_add_diagnostic(p, |p, range| expected_node("type", range, p));
    let completed = m.complete(p, TOGI_RETURN_TYPE);
    p.error(
      p.err_builder("expected `->` for a return type, not `:`", range)
        .with_hint("return types use `-> Type`: `fn name() -> Int = …`"),
    );
    p.add_fix(range, Fix {
      safety: FixSafety::Exact,
      message: "replace `:` with `->`".to_owned(),
      edits: vec![TextEdit {
        range,
        replacement: "->".to_owned(),
      }],
    });
    return Present(completed);
  }
  if !p.at(T![->]) {
    return Absent;
  }
  let m = p.start();
  p.bump(T![->]);
  parse_type(p).or_add_diagnostic(p, |p, range| expected_node("type", range, p));
  Present(m.complete(p, TOGI_RETURN_TYPE))
}

/// `with Async + Js`: a row of effect names and lowercase effect variables
/// (ADR-0007), joined with `+` exactly like an effect alias. A comma gets a
/// diagnostic whose fix replaces it with `+`; the token is remapped to `+`
/// so the row still parses as a plain sum.
pub fn parse_effect_row(p: &mut TogiParser) -> ParsedSyntax {
  if !p.at(T![with]) {
    return Absent;
  }
  let m = p.start();
  p.bump(T![with]);
  parse_effect_sum(p).or_add_diagnostic(p, |p, range| expected_node("effect name", range, p));
  Present(m.complete(p, TOGI_EFFECT_ROW))
}

/// `Async + Js + Log` in an effect row or alias (ADR-0007): a
/// left-associative sum of effect names and variables; a single name is a
/// one-effect alias. A comma between effects is diagnosed with a fix to `+`.
pub fn parse_effect_sum(p: &mut TogiParser) -> ParsedSyntax {
  let Present(first) = parse_effect(p) else {
    return Absent;
  };
  let mut left = first;
  loop {
    if p.at(T![+]) {
      let sum = left.precede(p);
      p.bump(T![+]);
      parse_effect(p).or_add_diagnostic(p, |p, range| expected_node("effect name", range, p));
      left = sum.complete(p, TOGI_EFFECT_SUM);
    } else if p.at(T![,]) && !p.in_delimited_list() {
      let range = p.cur_range();
      p.error(
        p.err_builder("expected `+` between effects, not `,`", range)
          .with_hint("join effects with `+` (`with Async + Log`, `effect App = Async + Log`)"),
      );
      p.add_fix(range, Fix {
        safety: FixSafety::Exact,
        message: "replace `,` with `+`".to_owned(),
        edits: vec![TextEdit {
          range,
          replacement: "+".to_owned(),
        }],
      });
      let sum = left.precede(p);
      p.bump_remap(T![+]);
      parse_effect(p).or_add_diagnostic(p, |p, range| expected_node("effect name", range, p));
      left = sum.complete(p, TOGI_EFFECT_SUM);
    } else {
      break;
    }
  }
  Present(left)
}

pub(super) fn parse_effect(p: &mut TogiParser) -> ParsedSyntax {
  if !p.at(IDENT) {
    return Absent;
  }
  let m = p.start();
  parse_name(p).ok();
  // A generic effect application: `with State<String>` (ADR-0016).
  if p.at(T![<]) {
    parse_type_arguments(p);
  }
  Present(m.complete(p, TOGI_EFFECT))
}
