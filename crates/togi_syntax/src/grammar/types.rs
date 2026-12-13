//! Types: named types with arguments, record types, literal types and unions,
//! tuple and parenthesized types, function types with effect rows, and
//! refinement types `T where expr` (ADR-0029).
//!
//! A `<` in type position is always a generic bracket and a `|` separates union
//! members; expressions never reach this module except as refinement
//! predicates, where the closing `>` of an enclosing type argument list is
//! told apart from a `>` operator by what follows it (see `expression.rs`).

use biome_parser::{
  CompletedMarker,
  Parser,
  diagnostic::expected_node,
  parse_lists::ParseSeparatedList,
  parsed_syntax::ParsedSyntax::{self, Absent, Present},
};

use super::{
  expect_closing_brace,
  expression::diagnose_foreign_string_literal,
  list::Delimited,
  parse_expression,
  parse_name,
};
use crate::diagnostics::{Fix, TextEdit};
#[allow(
  clippy::enum_glob_use,
  reason = "syntax kinds read like grammar terminals"
)]
use crate::{
  TogiSyntaxKind::{self, *},
  parser::TogiParser,
};

/// A type, with unions and refinements around the primary forms:
/// `'a' | Int where 0 <= self | 'b'`.
pub fn parse_type(p: &mut TogiParser) -> ParsedSyntax {
  let Present(first) = parse_refinement_type(p) else {
    return Absent;
  };
  if !p.at(T![|]) {
    return Present(first);
  }
  let list = first.precede(p);
  // Inside a pipe-closure parameter annotation (`|x: Int| …`) a `|` closes
  // the parameters instead of opening the next union member.
  while !p.in_pipe_parameters() && p.eat(T![|]) {
    parse_refinement_type(p).or_add_diagnostic(p, |p, range| expected_node("type", range, p));
  }
  let list = list.complete(p, TOGI_UNION_TYPE_LIST);
  Present(list.precede(p).complete(p, TOGI_UNION_TYPE))
}

/// A primary type with an optional `where` refinement.
fn parse_refinement_type(p: &mut TogiParser) -> ParsedSyntax {
  let Present(primary) = parse_primary_type(p) else {
    return Absent;
  };
  if !p.at(T![where]) {
    return Present(primary);
  }
  let m = primary.precede(p);
  p.bump(T![where]);
  parse_expression(p).or_add_diagnostic(p, |p, range| expected_node("expression", range, p));
  Present(m.complete(p, TOGI_REFINEMENT_TYPE))
}

fn parse_primary_type(p: &mut TogiParser) -> ParsedSyntax {
  // `boolean` / `void` / `null` are the TS spellings: diagnosed at the name
  // with a fix to the togi type (the reference type still parses).
  let habit_name = (p.at(IDENT)
    && matches!(p.cur_text(), "boolean" | "void" | "null")
    && p.lookahead(1) != T![.]
    && p.lookahead(1) != T![<])
  .then(|| (p.cur_range(), p.cur_text().to_owned()));
  let parsed = match p.cur() {
    IDENT => parse_reference_type(p),
    T!['{'] => parse_record_type(p),
    T!['('] => parse_tuple_or_parenthesized_type(p),
    T![fn] => parse_function_type(p),
    TOGI_STRING_LITERAL
    | TOGI_RAW_STRING_LITERAL
    | TOGI_MULTILINE_STRING_LITERAL
    | TOGI_RAW_MULTILINE_STRING_LITERAL
    | TOGI_NUMBER_LITERAL
    | T![true]
    | T![false] => {
      if p.cur().is_plain_string_literal() {
        diagnose_foreign_string_literal(p);
      }
      let m = p.start();
      p.bump_any();
      m.complete(p, TOGI_LITERAL_TYPE)
    },
    _ => return Absent,
  };
  if let Some((range, name)) = habit_name {
    let (replacement, hint) = match name.as_str() {
      "boolean" => ("Bool", "write `Bool`"),
      "void" => ("()", "write `()` when there is no return value"),
      _ => ("None", "write `None` for an absent `Option` value"),
    };
    p.error(
      p.err_builder(format!("`{name}` is not a togi type"), range)
        .with_hint(hint),
    );
    p.add_fix(range, Fix {
      message: format!("replace `{name}` with `{replacement}`"),
      edits: vec![TextEdit {
        range,
        replacement: replacement.to_owned(),
      }],
    });
  }
  // `T[]` and `T?` are the TS spellings of `Array<T>` and `Option<T>`: the
  // brackets stay flat under the enclosing node, with a fix that wraps the
  // type it follows.
  loop {
    let type_start = parsed.range(p).start();
    if p.at(T!['[']) && p.lookahead(1) == T![']'] {
      let open = p.cur_range();
      p.bump(T!['[']);
      let close = p.cur_range();
      p.bump(T![']']);
      let range = biome_rowan::TextRange::new(open.start(), close.end());
      p.error(
        p.err_builder("`[]` after a type is not togi syntax", range)
          .with_hint("write `Array<T>`: `Array<Int>`"),
      );
      p.add_fix(range, Fix {
        message: "rewrite `T[]` as `Array<T>`".to_owned(),
        edits: vec![
          TextEdit {
            range: biome_rowan::TextRange::empty(type_start),
            replacement: "Array<".to_owned(),
          },
          TextEdit {
            range,
            replacement: ">".to_owned(),
          },
        ],
      });
    } else if p.at(T![?]) {
      let range = p.cur_range();
      p.bump(T![?]);
      p.error(
        p.err_builder("`?` after a type is not togi syntax", range)
          .with_hint("write `Option<T>`: `Option<String>`"),
      );
      p.add_fix(range, Fix {
        message: "rewrite `T?` as `Option<T>`".to_owned(),
        edits: vec![
          TextEdit {
            range: biome_rowan::TextRange::empty(type_start),
            replacement: "Option<".to_owned(),
          },
          TextEdit {
            range,
            replacement: ">".to_owned(),
          },
        ],
      });
    } else {
      break;
    }
  }
  Present(parsed)
}

/// `Int`, `THREE.Mesh`, with optional `<...>` arguments: `Array<Array<Int>>`.
pub fn parse_reference_type(p: &mut TogiParser) -> CompletedMarker {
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
  m.complete(p, TOGI_REFERENCE_TYPE)
}

/// `<T, U>`
pub fn parse_type_arguments(p: &mut TogiParser) {
  let m = p.start();
  p.bump(T![<]);
  p.with_type_arguments(|p| {
    p.with_newlines(false, |p| {
      // Inside `<…>` a `|` is a union separator again, even within a
      // pipe-closure parameter annotation.
      p.with_pipe_parameters(false, |p| {
        Delimited {
          list_kind: TOGI_TYPE_ARGUMENT_LIST,
          close: T![>],
          element_name: "type",
          bogus_kind: TOGI_BOGUS_TYPE,
          parse_element: parse_type,
        }
        .parse_list(p);
      });
    });
  });
  p.expect(T![>]);
  m.complete(p, TOGI_TYPE_ARGUMENTS);
}

/// `{ name: String, email: Option<String> }`. A hand-rolled field list:
/// `;` between fields is the TypeScript habit (ADR-0008), diagnosed with
/// a fix to `,` and remapped so the field list still parses; fields
/// separated only by a line break get the add-a-comma habit.
fn parse_record_type(p: &mut TogiParser) -> CompletedMarker {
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

fn is_field_name_start(p: &mut TogiParser) -> bool {
  p.at(IDENT) || TogiSyntaxKind::from_keyword(p.cur_text()).is_some()
}

/// A field name: an identifier or a keyword remapped to an identifier, so that
/// a variant field may be called `type` (ADR-0020).
pub fn parse_field_name(p: &mut TogiParser) {
  let m = p.start();
  p.bump_remap(IDENT);
  m.complete(p, TOGI_NAME);
}

/// `(A, B)`, `(A,)` and `()` are tuples; `(A)` groups.
fn parse_tuple_or_parenthesized_type(p: &mut TogiParser) -> CompletedMarker {
  let m = p.start();
  p.bump(T!['(']);
  let is_tuple = p.with_newlines(false, |p| {
    p.with_pipe_parameters(false, |p| {
      let list = p.start();
      if p.at(T![')']) {
        list.complete(p, TOGI_TUPLE_TYPE_ELEMENT_LIST);
        return true;
      }
      parse_type(p).or_add_diagnostic(p, |p, range| expected_node("type", range, p));
      if !p.at(T![,]) {
        list.abandon(p);
        return false;
      }
      while p.eat(T![,]) && !p.at(T![')']) {
        parse_type(p).or_add_diagnostic(p, |p, range| expected_node("type", range, p));
      }
      list.complete(p, TOGI_TUPLE_TYPE_ELEMENT_LIST);
      true
    })
  });
  p.expect(T![')']);
  m.complete(
    p,
    if is_tuple {
      TOGI_TUPLE_TYPE
    } else {
      TOGI_PARENTHESIZED_TYPE
    },
  )
}

/// `fn(T, U) -> V with e`
fn parse_function_type(p: &mut TogiParser) -> CompletedMarker {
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

fn parse_effect(p: &mut TogiParser) -> ParsedSyntax {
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

/// `<T, e>`
pub fn parse_type_parameters(p: &mut TogiParser) -> ParsedSyntax {
  if !p.at(T![<]) {
    return Absent;
  }
  let m = p.start();
  p.bump(T![<]);
  p.with_newlines(false, |p| {
    Delimited {
      list_kind: TOGI_GENERIC_PARAMETER_LIST,
      close: T![>],
      element_name: "type parameter",
      bogus_kind: TOGI_BOGUS_TYPE,
      parse_element: parse_generic_parameter,
    }
    .parse_list(p);
  });
  p.expect(T![>]);
  Present(m.complete(p, TOGI_TYPE_PARAMETERS))
}

fn parse_generic_parameter(p: &mut TogiParser) -> ParsedSyntax {
  if !p.at(IDENT) {
    return Absent;
  }
  let m = p.start();
  parse_name(p).ok();
  Present(m.complete(p, TOGI_GENERIC_PARAMETER))
}
