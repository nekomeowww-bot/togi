use biome_parser::{
  CompletedMarker,
  Parser,
  diagnostic::expected_node,
  parsed_syntax::ParsedSyntax::{self, Absent, Present},
  token_set,
  token_source::TokenSource,
};
use biome_rowan::TextRange;

/// Binding power and node kind of an infix operator, lowest first.
/// Composition `>>` (power 2) binds tighter than the pipe (1) and looser
/// than every binary operator, so `x |> f >> g` and `f >> g |> h` need no
/// parentheses (ADR-0008). It is not in this table: its token is two
/// adjacent `>`s (see [`at_compose`]), never one `>>` token from the lexer.
use super::parse_expression;
use super::{
  at_expression_end,
  at_type_argument_close,
  match_expr::parse_match_expression,
  postfix::parse_postfix,
  primary::parse_primary,
};
#[allow(
  clippy::enum_glob_use,
  reason = "syntax kinds read like grammar terminals"
)]
use crate::{
  TogiSyntaxKind::{self, *},
  diagnostics::{Fix, FixSafety, TextEdit},
  parser::TogiParser,
};
pub(super) const fn infix(kind: TogiSyntaxKind) -> Option<(u8, TogiSyntaxKind)> {
  let found = match kind {
    T![|>] => (1, TOGI_PIPE_EXPRESSION),
    T![..] | T![..=] => (3, TOGI_RANGE_EXPRESSION),
    T![||] => (4, TOGI_BINARY_EXPRESSION),
    T![&&] => (5, TOGI_BINARY_EXPRESSION),
    T![==] | T![!=] => (6, TOGI_BINARY_EXPRESSION),
    T![<] | T![>] | T![<=] | T![>=] => (7, TOGI_BINARY_EXPRESSION),
    T![+] | T![-] => (8, TOGI_BINARY_EXPRESSION),
    T![*] | T![/] | T![%] => (9, TOGI_BINARY_EXPRESSION),
    T![**] => (10, TOGI_BINARY_EXPRESSION),
    _ => return None,
  };
  Some(found)
}

/// Binding power of `>>` composition (see [`infix`]).
pub(super) const COMPOSE_POWER: u8 = 2;

/// Whether the cursor is the `>>` composition operator (ADR-0008): two
/// `>` tokens with nothing between them. The lexer deliberately never
/// emits `>>` as one token, so the closing angles of
/// `Option<Option<Int>>` in type position stay two `>`s; only here, in
/// expression position, do adjacent `>` `>` combine. A spaced `> >` is
/// two comparisons (and then a missing operand), as written.
pub(super) fn at_compose(p: &mut TogiParser) -> bool {
  p.at(T![>]) && p.lookahead(1) == T![>] && adjacent_byte(p, p.cur_range(), b'>')
}

/// Parses operands joined by operators that bind at least as tightly as
/// `min_power`. Every binary operator is left-associative except `**`,
/// which is right-associative and binds tighter than `*` (ADR-0008).
/// `===`/`!==` are the JavaScript strict-equality habits: diagnosed with a
/// fix to `==`/`!=`, and remapped so the expression parses as that operator.
pub(super) fn parse_binary(p: &mut TogiParser, min_power: u8) -> ParsedSyntax {
  // Every nested expression (parentheses, arrays, records, call and index
  // arguments, closure bodies, blocks) re-enters here, as does each operand
  // of a right-associative operator chain: counting here bounds them all.
  if !p.enter_nesting() {
    return Present(p.bogus_to_eof(TOGI_BOGUS_EXPRESSION));
  }
  let Present(mut left) = parse_unary(p, min_power) else {
    p.exit_nesting();
    return Absent;
  };
  while !at_expression_end(p) && !at_type_argument_close(p) {
    if matches!(p.cur(), T![===] | T![!==]) {
      if min_power > 6 {
        break;
      }
      let strict_range = p.cur_range();
      let (remap, replacement, spelling) = if p.at(T![===]) {
        (T![==], "==", "===")
      } else {
        (T![!=], "!=", "!==")
      };
      let m = left.precede(p);
      p.bump_remap(remap);
      parse_binary(p, 7).or_add_diagnostic(p, |p, range| expected_node("expression", range, p));
      left = m.complete(p, TOGI_BINARY_EXPRESSION);
      p.error(
        p.err_builder(format!("`{spelling}` is not togi syntax"), strict_range)
          .with_hint(format!(
            "togi equality is `{replacement}` (SameValueZero, ADR-0025: `NaN == NaN` is true)"
          )),
      );
      p.add_fix(strict_range, Fix {
        safety: FixSafety::Exact,
        message: format!("replace `{spelling}` with `{replacement}`"),
        edits: vec![TextEdit {
          range: strict_range,
          replacement: replacement.to_owned(),
        }],
      });
      continue;
    }
    // `f >> g`: two adjacent `>`s (see `at_compose`). The first `>` becomes
    // the node's single `>>` token; the second rides along as skipped
    // trivia on the right operand's first token, exactly as a `;` does,
    // so the composed node keeps its three slots.
    if at_compose(p) {
      if COMPOSE_POWER < min_power {
        break;
      }
      let m = left.precede(p);
      p.bump_remap(T![>>]);
      p.parse_as_skipped_trivia_tokens(|p| p.bump(T![>]));
      parse_binary(p, COMPOSE_POWER + 1)
        .or_add_diagnostic(p, |p, range| expected_node("expression", range, p));
      left = m.complete(p, TOGI_COMPOSE_EXPRESSION);
      continue;
    }
    // `expr |> match { … }` (ADR-0008): the subjectless match parses only
    // here, on the right of a pipe (a newline before `|>` or between
    // `|>` and `match` is already past: continuation put us here).
    if p.at(T![|>]) && p.lookahead(1) == T![match] && p.lookahead(2) == T!['{'] {
      if 1 < min_power {
        break;
      }
      let m = left.precede(p);
      p.bump(T![|>]);
      parse_match_expression(p, true);
      left = m.complete(p, TOGI_PIPE_EXPRESSION);
      continue;
    }
    let Some((power, node)) = infix(p.cur()) else {
      break;
    };
    if power < min_power {
      break;
    }
    // JavaScript rejects a unary expression as the left operand of `**`
    // (`-2 ** 2` is a SyntaxError there): diagnose it here, with a fix
    // that parenthesizes the unary operand.
    if p.at(T![**]) && left.kind(p) == TOGI_UNARY_EXPRESSION {
      let left_range = left.range(p);
      let star_range = p.cur_range();
      p.error(
        p.err_builder(
          "a unary expression cannot be the left operand of `**`",
          star_range,
        )
        .with_hint("parenthesize it: `(-2) ** 2`, or negate the power: `-(2 ** 2)`"),
      );
      p.add_fix(star_range, Fix {
        safety: FixSafety::Exact,
        message: "parenthesize the unary operand: `(-2) ** 2`".to_owned(),
        edits: vec![
          TextEdit {
            range: TextRange::empty(left_range.start()),
            replacement: "(".to_owned(),
          },
          TextEdit {
            range: TextRange::empty(left_range.end()),
            replacement: ")".to_owned(),
          },
        ],
      });
    }
    let right_associative = p.at(T![**]);
    let m = left.precede(p);
    p.bump_any();
    parse_binary(p, if right_associative { power } else { power + 1 })
      .or_add_diagnostic(p, |p, range| expected_node("expression", range, p));
    left = m.complete(p, node);
  }
  p.exit_nesting();
  Present(left)
}

pub(super) fn parse_unary(p: &mut TogiParser, min_power: u8) -> ParsedSyntax {
  if p.at_ts(token_set![T![-], T![+], T![!]]) {
    let m = p.start();
    p.bump_any();
    // A unary chain (`- - - …`) recurses here without re-entering
    // `parse_binary`, so it counts its own levels.
    if !p.enter_nesting() {
      p.bogus_to_eof(TOGI_BOGUS_EXPRESSION);
      return Present(m.complete(p, TOGI_UNARY_EXPRESSION));
    }
    parse_unary(p, min_power)
      .or_add_diagnostic(p, |p, range| expected_node("expression", range, p));
    p.exit_nesting();
    return Present(m.complete(p, TOGI_UNARY_EXPRESSION));
  }
  let Present(primary) = parse_primary(p, min_power) else {
    return Absent;
  };
  Present(parse_postfix(p, primary))
}

/// Whether the byte right after `range` in the source is `byte` (adjacent
/// tokens, as in `?.`).
pub(super) fn adjacent_byte(p: &TogiParser, range: TextRange, byte: u8) -> bool {
  p.source()
    .text()
    .as_bytes()
    .get(usize::from(range.end()))
    .is_some_and(|it| *it == byte)
}

/// Whether a `:` at bracket depth zero follows within the next few tokens —
/// the shape of a ternary `cond ? a : b`, as opposed to a propagate `?`
/// whose statement simply ends or continues with an operator. The scan
/// stops at tokens that end an expression statement or arm.
pub(super) fn ternary_ahead(p: &mut TogiParser) -> bool {
  let mut depth = 0_i32;
  for index in 1 .. 64 {
    match p.lookahead(index) {
      T!['('] | T!['['] | T!['{'] => depth += 1,
      T![')'] | T![']'] | T!['}'] => {
        if depth == 0 {
          return false;
        }
        depth -= 1;
      },
      T![:] if depth == 0 => return true,
      T![,] | T![=>] | T![;] | T![let] | T![return] | T![for] | T![while] | EOF if depth == 0 => {
        return false;
      },
      _ => {},
    }
  }
  false
}

/// Whether a `<…>` type-argument run ahead is closed by a `>` that a call
/// follows (`id<Int>(3)`), as opposed to comparisons.
pub(super) fn turbofish_ahead(p: &mut TogiParser) -> bool {
  let mut depth = 0_i32;
  for index in 0 .. 64 {
    match p.lookahead(index) {
      T![<] => depth += 1,
      T![>] => {
        depth -= 1;
        if depth == 0 {
          return p.lookahead(index + 1) == T!['('];
        }
      },
      EOF | T![;] => return false,
      _ => {},
    }
  }
  false
}

/// TS habits around `?` (ADR-0008): `?.` is propagate-then-access, not
/// optional chaining; `??` and `c ? a : b` are diagnosed and kept in
/// bogus nodes so nothing else cascades. The bool is `true` when the
/// habit consumed the `?`(s) and the caller should continue its loop.
pub(super) fn parse_question_habit(
  p: &mut TogiParser,
  left: CompletedMarker,
) -> (CompletedMarker, bool) {
  if !p.at(T![?]) {
    return (left, false);
  }
  let question_range = p.cur_range();
  // `?.await` / `?.try` chain postfix operators (ADR-0013) and have no
  // optional-chaining reading, so only `?.name` is the habit.
  if adjacent_byte(p, question_range, b'.') && !matches!(p.lookahead(2), T![await] | T![try]) {
    p.error(
      p.err_builder("`?.` is not optional chaining in togi", question_range)
        .with_hint(
          "written without a space, `?.` is `?` (return from the function) \
             followed by a member access; for optional access use a method \
             such as `.map(u => u.city)`, or `match` first: \
             `match user { Some(u) => u.city, None => … }`",
        ),
    );
  } else if p.lookahead(1) == T![?] {
    let m = left.precede(p);
    p.bump(T![?]);
    let second_end = p.cur_range().end();
    p.bump(T![?]);
    match parse_expression(p) {
      Present(_) => {},
      Absent => {
        p.error(expected_node("expression", p.cur_range(), p));
      },
    }
    let completed = m.complete(p, TOGI_BOGUS_EXPRESSION);
    let range = TextRange::new(question_range.start(), second_end);
    // No machine fix: which rewrite is right depends on the operand
    // (an `Option` default, a `Result` default, or a `match`).
    p.error(p.err_builder("`??` is not togi syntax", range).with_hint(
      "for an `Option` use `.unwrapOr(default)`; otherwise use `match` \
             first: `match value { Some(v) => v, None => default }`",
    ));
    return (completed, true);
  } else if ternary_ahead(p) {
    let left_start = left.range(p).start();
    let m = left.precede(p);
    p.bump(T![?]);
    parse_expression(p).or_add_diagnostic(p, |p, range| expected_node("expression", range, p));
    let colon_range = p.cur_range();
    if p.at(T![:]) {
      p.bump(T![:]);
    }
    let else_end = match parse_expression(p) {
      Present(branch) => branch.range(p).end(),
      Absent => colon_range.end(),
    };
    let completed = m.complete(p, TOGI_BOGUS_EXPRESSION);
    p.error(
      p.err_builder("`? :` is not togi syntax", question_range)
        .with_hint("write an `if` expression: `if cond { x } else { y }`"),
    );
    p.add_fix(question_range, Fix {
      safety: FixSafety::Exact,
      message: "rewrite the ternary as an `if` expression".to_owned(),
      edits: vec![
        TextEdit {
          range: TextRange::empty(left_start),
          replacement: "if ".to_owned(),
        },
        TextEdit {
          range: question_range,
          replacement: "{".to_owned(),
        },
        TextEdit {
          range: colon_range,
          replacement: "} else {".to_owned(),
        },
        TextEdit {
          range: TextRange::empty(else_end),
          replacement: "}".to_owned(),
        },
      ],
    });
    return (completed, true);
  }
  (left, false)
}
