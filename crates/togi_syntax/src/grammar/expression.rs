//! Expressions: a precedence loop over binary operators, prefix operators, and a
//! postfix chain (`.member`, `.await`, `.try`, `?`, calls, indexing) on top of
//! primary expressions.
//!
//! Line breaks follow ADR-0008: where they are significant, a line break ends the
//! expression unless the next line starts with a token that cannot start an
//! expression (a binary-only operator, `.` or `?`).

use biome_parser::{
  CompletedMarker,
  Marker,
  Parser,
  TokenSet,
  diagnostic::expected_node,
  parse_lists::{ParseNodeList, ParseSeparatedList},
  parse_recovery::{ParseRecoveryTokenSet, RecoveryResult},
  parsed_syntax::ParsedSyntax::{self, Absent, Present},
  token_set,
  token_source::TokenSource,
};
use biome_rowan::{TextRange, TextSize};

use super::{
  ASSIGNMENT_OPERATORS,
  eat_semicolons,
  expect_closing_brace,
  expect_line_break,
  jsx::{is_jsx_start, parse_jsx_tag},
  list::Delimited,
  parse_block,
  parse_name,
  parse_parameter,
  parse_parameters,
  parse_type_annotation,
  pattern::parse_pattern,
  scan_delimited,
};
#[allow(
  clippy::enum_glob_use,
  reason = "syntax kinds read like grammar terminals"
)]
use crate::{
  TogiSyntaxKind::{self, *},
  parser::TogiParser,
};
use crate::{
  diagnostics::{Fix, TextEdit},
  grammar::types::{
    parse_effect_row,
    parse_field_name,
    parse_return_type,
    parse_type,
    parse_type_arguments,
  },
};

/// Tokens that continue the expression on the previous line (ADR-0008). `<`,
/// `-`, `+` and `!` are left out on purpose: a line starting with them always
/// starts a new statement. `>>` composition needs no entry of its own: a line
/// starting with `>>` starts with `>`, which is already here.
const CONTINUATION: TokenSet<TogiSyntaxKind> = token_set![
  T![*],
  T![**],
  T![/],
  T![%],
  T![==],
  T![===],
  T![!=],
  T![!==],
  T![>],
  T![<=],
  T![>=],
  T![&&],
  T![||],
  T![|>],
  T![..],
  T![..=],
  T![.],
  T![?],
  T![::],
];

/// The sub-range of `range` at byte offsets `start .. end` (offsets are token
/// relative and small, so they always fit).
fn sub_range(range: TextRange, start: usize, end: usize) -> TextRange {
  TextRange::new(
    range.start() + TextSize::try_from(start).expect("token offsets fit in TextSize"),
    range.start() + TextSize::try_from(end).expect("token offsets fit in TextSize"),
  )
}

/// Edits escaping every unescaped `'` in `text`, whose source range is `base`:
/// a foreign string converted to a togi `'…'` string must not gain a bare
/// quote from its own contents (`"it's"` would otherwise end early).
fn escape_single_quotes(text: &str, base: TextRange) -> Vec<TextEdit> {
  let mut edits = Vec::new();
  let mut escaped = false;
  for (index, character) in text.char_indices() {
    if escaped {
      escaped = false;
    } else if character == '\\' {
      escaped = true;
    } else if character == '\'' {
      let at = sub_range(base, index, index + 1);
      edits.push(TextEdit {
        range: at,
        replacement: "\\'".to_owned(),
      });
    }
  }
  edits
}

/// Diagnoses a double-quoted or backtick plain string token at the cursor
/// (ADR-0008): togi strings use single quotes. The token keeps the
/// `TOGI_STRING_LITERAL` kind and parses as a string literal; the fix swaps
/// the delimiters and escapes any bare `'` inside.
pub(super) fn diagnose_foreign_string_literal(p: &mut TogiParser) {
  let text = p.cur_text().to_owned();
  let Some(delimiter) = text.chars().next().filter(|it| *it == '"' || *it == '`') else {
    return;
  };
  let range = p.cur_range();
  let terminated = text.len() >= 2 && text.ends_with(delimiter);
  let inner_end = if terminated {
    text.len() - 1
  } else {
    text.len()
  };
  let mut edits = vec![TextEdit {
    range: sub_range(range, 0, 1),
    replacement: "'".to_owned(),
  }];
  edits.extend(escape_single_quotes(
    &text[1 .. inner_end],
    sub_range(range, 1, inner_end),
  ));
  if terminated {
    edits.push(TextEdit {
      range: sub_range(range, inner_end, text.len()),
      replacement: "'".to_owned(),
    });
  }
  let (message, hint) = if delimiter == '"' {
    (
      "double-quoted strings are not togi syntax",
      "togi strings use single quotes: '…'",
    )
  } else {
    (
      "backtick template strings are not togi syntax",
      "togi strings use single quotes: '…{expr}…'",
    )
  };
  p.error(p.err_builder(message, range).with_hint(hint));
  p.add_fix(range, Fix {
    message: "rewrite the string with single quotes".to_owned(),
    edits,
  });
}

/// Whether the current token is a keyword usable as a name, as after `.`.
fn at_keyword_name(p: &mut TogiParser) -> bool {
  TogiSyntaxKind::from_keyword(p.cur_text()).is_some()
}

/// Whether a line break before the current token ends the expression.
fn at_expression_end(p: &mut TogiParser) -> bool {
  p.newlines_significant() && p.has_preceding_line_break() && !p.at_ts(CONTINUATION)
}

/// Whether the current token starts an operand (a primary, or a prefix
/// operator applied to one).
pub(super) fn starts_operand(p: &mut TogiParser, lookahead: usize) -> bool {
  match p.lookahead(lookahead) {
    IDENT
    | TOGI_NUMBER_LITERAL
    | TOGI_STRING_LITERAL
    | TOGI_RAW_STRING_LITERAL
    | TOGI_MULTILINE_STRING_LITERAL
    | TOGI_RAW_MULTILINE_STRING_LITERAL
    | TOGI_STRING_HEAD
    | TOGI_MULTILINE_STRING_HEAD
    | ERROR_TOKEN
    | T![true]
    | T![false]
    | T![self]
    | T!['(']
    | T!['[']
    | T!['{']
    | T![-]
    | T![+]
    | T![!]
    | T![new]
    | T![unsafe]
    | T![...]
    | T![handle] => true,
    T![fn] => p.lookahead(lookahead + 1) == T!['('],
    _ => false,
  }
}

/// Inside `<...>` type arguments a `>` closes the brackets unless an operand
/// follows it, in which case it is a `>` operator in a refinement predicate
/// such as `Int where self > 0` (ADR-0029).
fn at_type_argument_close(p: &mut TogiParser) -> bool {
  p.at(T![>]) && p.in_type_arguments() && !starts_operand(p, 1)
}

pub fn parse_expression(p: &mut TogiParser) -> ParsedSyntax {
  parse_binary(p, 0)
}

/// Binding power and node kind of an infix operator, lowest first.
/// Composition `>>` (power 2) binds tighter than the pipe (1) and looser
/// than every binary operator, so `x |> f >> g` and `f >> g |> h` need no
/// parentheses (ADR-0008). It is not in this table: its token is two
/// adjacent `>`s (see [`at_compose`]), never one `>>` token from the lexer.
const fn infix(kind: TogiSyntaxKind) -> Option<(u8, TogiSyntaxKind)> {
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
const COMPOSE_POWER: u8 = 2;

/// Whether the cursor is the `>>` composition operator (ADR-0008): two
/// `>` tokens with nothing between them. The lexer deliberately never
/// emits `>>` as one token, so the closing angles of
/// `Option<Option<Int>>` in type position stay two `>`s; only here, in
/// expression position, do adjacent `>` `>` combine. A spaced `> >` is
/// two comparisons (and then a missing operand), as written.
fn at_compose(p: &mut TogiParser) -> bool {
  p.at(T![>]) && p.lookahead(1) == T![>] && adjacent_byte(p, p.cur_range(), b'>')
}

/// Parses operands joined by operators that bind at least as tightly as
/// `min_power`. Every binary operator is left-associative except `**`,
/// which is right-associative and binds tighter than `*` (ADR-0008).
/// `===`/`!==` are the JavaScript strict-equality habits: diagnosed with a
/// fix to `==`/`!=`, and remapped so the expression parses as that operator.
fn parse_binary(p: &mut TogiParser, min_power: u8) -> ParsedSyntax {
  let Present(mut left) = parse_unary(p, min_power) else {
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
  Present(left)
}

fn parse_unary(p: &mut TogiParser, min_power: u8) -> ParsedSyntax {
  if p.at_ts(token_set![T![-], T![+], T![!]]) {
    let m = p.start();
    p.bump_any();
    parse_unary(p, min_power)
      .or_add_diagnostic(p, |p, range| expected_node("expression", range, p));
    return Present(m.complete(p, TOGI_UNARY_EXPRESSION));
  }
  let Present(primary) = parse_primary(p, min_power) else {
    return Absent;
  };
  Present(parse_postfix(p, primary))
}

/// Whether the byte right after `range` in the source is `byte` (adjacent
/// tokens, as in `?.`).
fn adjacent_byte(p: &TogiParser, range: TextRange, byte: u8) -> bool {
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
fn ternary_ahead(p: &mut TogiParser) -> bool {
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
fn turbofish_ahead(p: &mut TogiParser) -> bool {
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
fn parse_question_habit(p: &mut TogiParser, left: CompletedMarker) -> (CompletedMarker, bool) {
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

/// `.member`, `.await`, `.try`, `?`, calls and indexing, in any order.
fn parse_postfix(p: &mut TogiParser, mut left: CompletedMarker) -> CompletedMarker {
  loop {
    if at_expression_end(p) {
      return left;
    }
    let (new_left, consumed) = parse_question_habit(p, left);
    left = new_left;
    if consumed {
      continue;
    }
    // `Config { host, port }` is named-field construction (ADR-0008):
    // a path callee followed by a brace run of named/shorthand fields.
    if p.at(T!['{'])
      && matches!(left.kind(p), TOGI_PATH_EXPRESSION | TOGI_MEMBER_EXPRESSION)
      && at_brace_constructor(p, left.range(p))
    {
      left = parse_brace_constructor(p, left);
      continue;
    }
    left = match p.cur() {
      T![.] => parse_dot(p, left),
      T![?] => {
        let m = left.precede(p);
        p.bump(T![?]);
        m.complete(p, TOGI_PROPAGATE_EXPRESSION)
      },
      T!['('] => {
        // `Point(x: 1, y: 2)`: a named argument on a constructor-shaped
        // callee (a path whose last segment is PascalCase) can only be
        // named-field construction, which uses braces (ADR-0008).
        let open_range = p.cur_range();
        let paren_named = matches!(left.kind(p), TOGI_PATH_EXPRESSION | TOGI_MEMBER_EXPRESSION)
          && path_last_segment_uppercase(p, left.range(p))
          && scan_delimited(p).has_named;
        let m = left.precede(p);
        parse_call_arguments(p);
        let completed = m.complete(p, TOGI_CALL_EXPRESSION);
        if paren_named {
          let range = completed.range(p);
          let close_range = TextRange::new(range.end() - TextSize::from(1_u32), range.end());
          let source = p.source().text();
          let callee = source
            .get(usize::from(range.start()) .. usize::from(open_range.start()))
            .unwrap_or_default()
            .trim()
            .to_owned();
          p.error(
            p.err_builder("fields use `{ … }`, not `( … )`", open_range)
              .with_hint(format!(
                "construct the fields in braces: `{callee} {{ … }}`"
              )),
          );
          p.add_fix(open_range, Fix {
            message: "replace `( … )` with `{ … }`".to_owned(),
            edits: vec![
              TextEdit {
                range: open_range,
                replacement: "{".to_owned(),
              },
              TextEdit {
                range: close_range,
                replacement: "}".to_owned(),
              },
            ],
          });
        }
        completed
      },
      T!['['] => {
        let m = left.precede(p);
        p.bump(T!['[']);
        p.with_newlines(false, |p| {
          p.with_struct_literals_banned(false, |p| {
            parse_expression(p)
              .or_add_diagnostic(p, |p, range| expected_node("expression", range, p));
          });
        });
        p.expect(T![']']);
        m.complete(p, TOGI_INDEX_EXPRESSION)
      },
      // `value as Type` is only allowed inside `unsafe { }` (ADR-0004): there
      // it is a cast expression. Everywhere else it is a TypeScript/Rust cast
      // habit (ADR-0008), kept in a bogus expression with a hint saying what
      // to write instead. `as` in import/export specifier lists never reaches
      // the expression grammar.
      T![as] => {
        let range = p.cur_range();
        let in_unsafe = p.in_unsafe();
        let m = left.precede(p);
        p.bump(T![as]);
        if in_unsafe {
          parse_type(p).or_add_diagnostic(p, |p, range| expected_node("type", range, p));
          m.complete(p, TOGI_CAST_EXPRESSION)
        } else {
          p.error(
            p.err_builder("`as` casts are not togi syntax outside `unsafe`", range)
              .with_hint(
                "convert the value explicitly: write a conversion function \
               (`fn toInt(value) -> Int = …`) or `Type::from(value)`, and call that; \
               `as` is only allowed inside `unsafe { … }` (ADR-0004)",
              ),
          );
          parse_type(p).or_add_diagnostic(p, |p, range| expected_node("type", range, p));
          m.complete(p, TOGI_BOGUS_EXPRESSION)
        }
      },
      _ => return left,
    };
  }
}

/// `.await`, `.try` or `.member`. `.try(` is a member call (`Promise.try(fn)`),
/// since calling a `Result` would be meaningless.
fn parse_dot(p: &mut TogiParser, left: CompletedMarker) -> CompletedMarker {
  let m = left.precede(p);
  p.bump(T![.]);
  match p.cur() {
    T![await] => {
      p.bump(T![await]);
      m.complete(p, TOGI_AWAIT_EXPRESSION)
    },
    T![try] if p.lookahead(1) != T!['('] => {
      p.bump(T![try]);
      m.complete(p, TOGI_TRY_EXPRESSION)
    },
    _ => {
      parse_member_name(p);
      if p.at(T![::]) && p.lookahead(1) == T![<] {
        parse_turbofish(p);
      } else if p.at(T![<]) && turbofish_ahead(p) {
        diagnose_missing_turbofish(p);
      }
      m.complete(p, TOGI_MEMBER_EXPRESSION)
    },
  }
}

/// A member name after `.`: any identifier or keyword, as in JavaScript.
pub(super) fn parse_member_name(p: &mut TogiParser) {
  if p.at(IDENT) || TogiSyntaxKind::from_keyword(p.cur_text()).is_some() {
    let m = p.start();
    p.bump_remap(IDENT);
    m.complete(p, TOGI_NAME);
  } else {
    p.error(expected_node("member name", p.cur_range(), p));
  }
}

/// `id<Int>(3)`: the type arguments without the turbofish `::`. Parsed as
/// plain type arguments under a diagnostic whose fix inserts the `::`.
fn diagnose_missing_turbofish(p: &mut TogiParser) {
  let lt_range = p.cur_range();
  parse_type_arguments(p);
  p.error(
    p.err_builder("expected `::` before the type arguments", lt_range)
      .with_hint("explicit type arguments use turbofish syntax: `id::<Int>(3)`"),
  );
  p.add_fix(lt_range, Fix {
    message: "insert `::` for turbofish syntax".to_owned(),
    edits: vec![TextEdit {
      range: TextRange::empty(lt_range.start()),
      replacement: "::".to_owned(),
    }],
  });
}

/// `::<T>`
fn parse_turbofish(p: &mut TogiParser) {
  let m = p.start();
  p.bump(T![::]);
  parse_type_arguments(p);
  m.complete(p, TOGI_TURBOFISH);
}

/// `(a, name: b)`
fn parse_call_arguments(p: &mut TogiParser) {
  let m = p.start();
  p.bump(T!['(']);
  p.with_newlines(false, |p| {
    // Inside `(…)` a struct literal's `{` cannot clash with a body block.
    p.with_struct_literals_banned(false, |p| {
      Delimited {
        list_kind: TOGI_ARGUMENT_LIST,
        close: T![')'],
        element_name: "argument",
        bogus_kind: TOGI_BOGUS_EXPRESSION,
        parse_element: parse_argument,
      }
      .parse_list(p);
    });
  });
  p.expect(T![')']);
  m.complete(p, TOGI_CALL_ARGUMENTS);
}

/// Whether the path in `range` ends in a `PascalCase` segment (a
/// constructor name, qualified or not), ignoring any turbofish.
fn path_last_segment_uppercase(p: &TogiParser, range: TextRange) -> bool {
  let source = p.source().text();
  let callee = source
    .get(usize::from(range.start()) .. usize::from(range.end()))
    .unwrap_or_default()
    .trim();
  let callee = callee.split("::<").next().unwrap_or(callee);
  callee
    .rsplit("::")
    .next()
    .unwrap_or(callee)
    .rsplit('.')
    .next()
    .unwrap_or(callee)
    .trim()
    .chars()
    .next()
    .is_some_and(char::is_uppercase)
}

/// Whether the `{` at the cursor opens brace-field construction arguments
/// rather than a block: the callee path ends in a `PascalCase` segment (a
/// constructor, not a condition variable) and the first thing inside is
/// a named or shorthand field, a spread, or nothing. A block after
/// `if`/`while`/`match` fails one of the two halves.
fn at_brace_constructor(p: &mut TogiParser, callee_range: TextRange) -> bool {
  if !path_last_segment_uppercase(p, callee_range) {
    return false;
  }
  match p.lookahead(1) {
    T!['}'] | T![...] | T![..] => true,
    first if first == IDENT || first.is_plain_string_literal() || first.is_keyword() => {
      matches!(p.lookahead(2), T![:] | T![,] | T!['}'])
    },
    // A positional literal (`P { 1, 2 }`) is construction too, so the
    // unnamed-construction diagnostic can name its fields.
    TOGI_NUMBER_LITERAL | T![true] | T![false] => {
      matches!(p.lookahead(2), T![,] | T!['}'])
    },
    _ => false,
  }
}

/// `Config { host, port }`: named-field construction (ADR-0008). The
/// brace contents parse as ordinary call arguments under a call node;
/// resolution checks the callee really is a named-field constructor.
/// In a header expression (`if`/`while`/`for`/`match`/`handle`) a bare
/// struct literal would clash with the body block's `{`, so it is
/// diagnosed there with a fix that parenthesizes the whole literal.
fn parse_brace_constructor(p: &mut TogiParser, left: CompletedMarker) -> CompletedMarker {
  let open_range = p.cur_range();
  let banned = p.struct_literal_banned();
  let m = left.precede(p);
  let arguments = p.start();
  p.bump(T!['{']);
  p.with_newlines(false, |p| {
    Delimited {
      list_kind: TOGI_ARGUMENT_LIST,
      close: T!['}'],
      element_name: "argument",
      bogus_kind: TOGI_BOGUS_EXPRESSION,
      parse_element: parse_brace_argument,
    }
    .parse_list(p);
  });
  p.expect(T!['}']);
  arguments.complete(p, TOGI_CALL_ARGUMENTS);
  let completed = m.complete(p, TOGI_CALL_EXPRESSION);
  if banned {
    let range = completed.range(p);
    let callee_range = TextRange::new(range.start(), open_range.start());
    let source = p.source().text();
    let callee = source
      .get(usize::from(callee_range.start()) .. usize::from(callee_range.end()))
      .unwrap_or_default()
      .trim()
      .to_owned();
    p.error(
      p.err_builder(
        "a struct literal here would clash with the body block",
        open_range,
      )
      .with_hint(format!(
        "parenthesize the struct literal: `({callee} {{ … }})`"
      )),
    );
    p.add_fix(open_range, Fix {
      message: "parenthesize the struct literal".to_owned(),
      edits: vec![
        TextEdit {
          range: TextRange::empty(range.start()),
          replacement: "(".to_owned(),
        },
        TextEdit {
          range: TextRange::empty(range.end()),
          replacement: ")".to_owned(),
        },
      ],
    });
  }
  completed
}

/// One brace-construction argument: an ordinary argument, except that
/// Rust's `..base` spread gets the habit diagnostic whose fix is `...`
/// (the token is remapped so the argument parses as a plain spread).
fn parse_brace_argument(p: &mut TogiParser) -> ParsedSyntax {
  if p.at(T![..]) {
    let range = p.cur_range();
    let m = p.start();
    p.bump_remap(T![...]);
    parse_expression(p).or_add_diagnostic(p, |p, range| expected_node("expression", range, p));
    let completed = m.complete(p, TOGI_SPREAD_EXPRESSION);
    p.error(
      p.err_builder("`..` is not spread syntax", range)
        .with_hint("spread uses `...`, as in JavaScript: `Point { ...p, x: 5 }`"),
    );
    p.add_fix(range, Fix {
      message: "replace `..` with `...`".to_owned(),
      edits: vec![TextEdit {
        range,
        replacement: "...".to_owned(),
      }],
    });
    return Present(completed);
  }
  parse_argument(p)
}

fn parse_argument(p: &mut TogiParser) -> ParsedSyntax {
  // A named argument's name may be any keyword, like a record key below
  // (`send(type: 'chat')`).
  if (p.at(IDENT) || at_keyword_name(p)) && p.lookahead(1) == T![:] {
    let m = p.start();
    parse_field_name(p);
    p.bump(T![:]);
    parse_expression(p).or_add_diagnostic(p, |p, range| expected_node("expression", range, p));
    return Present(m.complete(p, TOGI_NAMED_ARGUMENT));
  }
  parse_expression(p)
}

fn parse_primary(p: &mut TogiParser, min_power: u8) -> ParsedSyntax {
  let parsed = match p.cur() {
    TOGI_NUMBER_LITERAL => literal(p, TOGI_NUMBER_LITERAL_EXPRESSION),
    TOGI_STRING_LITERAL
    | TOGI_RAW_STRING_LITERAL
    | TOGI_MULTILINE_STRING_LITERAL
    | TOGI_RAW_MULTILINE_STRING_LITERAL => literal(p, TOGI_STRING_LITERAL_EXPRESSION),
    T![true] | T![false] => literal(p, TOGI_BOOLEAN_LITERAL_EXPRESSION),
    TOGI_STRING_HEAD | TOGI_MULTILINE_STRING_HEAD => parse_template(p),
    // `return`/`break`/`continue` are `Never` expressions (ADR-0008): as a
    // primary they are usable as a match-arm body or an `= expr` body.
    // In statement position the statement forms below (in `mod.rs`) win,
    // because statements are parsed before expression statements.
    T![return] => parse_return_expression(p, min_power),
    T![break] => literal(p, TOGI_BREAK_EXPRESSION),
    T![continue] => literal(p, TOGI_CONTINUE_EXPRESSION),
    IDENT if p.cur_text() == "throw" => parse_throw_habit(p, TOGI_BOGUS_EXPRESSION),
    IDENT if p.cur_text() == "switch" && switch_ahead(p) =>
      parse_switch_habit(p, TOGI_BOGUS_EXPRESSION),
    IDENT if p.cur_text() == "typeof" => parse_typeof_habit(p),
    IDENT if p.cur_text() == "null" => parse_null_habit(p),
    T![/] => parse_regex_habit(p),
    IDENT if p.lookahead(1) == T![=>] => parse_arrow_closure_ident(p),
    T![mut] if p.lookahead(1) == IDENT && p.lookahead(2) == T![=>] => parse_arrow_closure_ident(p),
    IDENT | T![self] => parse_path(p),
    T!['('] if arrow_parameters_ahead(p) => parse_arrow_closure_parameters(p),
    T!['('] => parse_parenthesized_or_tuple(p),
    T![await] => parse_prefix_habit(p, "await", ".await"),
    T![try] => parse_prefix_habit(p, "try", ".try"),
    T!['['] => parse_array(p),
    T!['{'] => parse_record(p),
    T![fn] if p.lookahead(1) == T!['('] => parse_fn_closure(p),
    T![|] | T![||] => parse_pipe_closure(p),
    T![class] | T![impl] => parse_foreign_expression(p),
    T![new] => parse_new(p),
    T![...] => parse_spread_expression(p),
    T![unsafe] => parse_unsafe_expression(p),
    T![<] if is_jsx_start(p) => parse_jsx_tag(p, true),
    T![if] => parse_if_expression(p),
    T![match] => parse_match_expression(p, false),
    T![handle] => parse_handle_expression(p),
    ERROR_TOKEN => {
      // `@` is silent in the lexer so the attribute habit is the only
      // diagnostic here (see `parse_at_attribute` in `mod.rs`); other
      // error tokens were already reported by the lexer.
      if p.cur_text() == "@" {
        let range = p.cur_range();
        p.error(
          p.err_builder("`@` is not togi syntax", range)
            .with_hint("attributes use `#[…]`: write `#[test]`"),
        );
      }
      literal(p, TOGI_BOGUS_EXPRESSION)
    },
    _ => return Absent,
  };
  Present(parsed)
}

/// `return expr` as an expression (ADR-0008). The value must start on the
/// same line, as for the statement form; it parses at the binding power the
/// caller is already inside.
fn parse_return_expression(p: &mut TogiParser, min_power: u8) -> CompletedMarker {
  let m = p.start();
  p.bump(T![return]);
  if !p.has_preceding_line_break() {
    parse_binary(p, min_power).ok();
  } else if starts_operand(p, 0) {
    p.error(
      p.err_builder(
        "an expression on the line after `return` is a new statement",
        p.cur_range(),
      )
      .with_hint(
        "put the value on the same line as the `return`: `return value`; \
         a line break after `return` ends it",
      ),
    );
  }
  m.complete(p, TOGI_RETURN_EXPRESSION)
}

/// `throw e`: there is no `throw` statement in togi (ADR-0013). Kept in a
/// bogus node (statement or expression, by `kind`) under a diagnostic whose
/// fix rewrites it to `panic(e)`.
pub(super) fn parse_throw_habit(p: &mut TogiParser, kind: TogiSyntaxKind) -> CompletedMarker {
  let m = p.start();
  let range = p.cur_range();
  p.bump(IDENT);
  let operand_end = match parse_expression(p) {
    Present(operand) => operand.range(p).end(),
    Absent => {
      p.error(expected_node("expression", p.cur_range(), p));
      range.end()
    },
  };
  let completed = m.complete(p, kind);
  p.error(
    p.err_builder("`throw` is not togi syntax", range)
      .with_hint("fail hard with the built-in `panic(message)`, or return an `Err(…)` (ADR-0013)"),
  );
  p.add_fix(range, Fix {
    message: "rewrite `throw e` as `panic(e)`".to_owned(),
    edits: vec![
      TextEdit {
        range,
        replacement: "panic(".to_owned(),
      },
      TextEdit {
        range: TextRange::empty(operand_end),
        replacement: ")".to_owned(),
      },
    ],
  });
  completed
}

/// Whether a `switch` head follows: a parenthesized or bare subject and a
/// `{` at bracket depth zero within the next few tokens. A variable named
/// `switch` with no block after it stays a path.
pub(super) fn switch_ahead(p: &mut TogiParser) -> bool {
  let mut depth = 0_i32;
  for index in 1 .. 64 {
    match p.lookahead(index) {
      T!['('] | T!['['] => depth += 1,
      T![')'] | T![']'] => depth -= 1,
      T!['{'] if depth == 0 => return true,
      EOF => return false,
      _ => {},
    }
  }
  false
}

/// `switch (x) { case 1: … }`: the JavaScript habit for `match` (ADR-0008).
/// The whole form stays in one bogus node (statement or expression, by
/// `kind`); there is no mechanical fix (`case` bodies and `break` do not
/// map onto arms one-to-one).
pub(super) fn parse_switch_habit(p: &mut TogiParser, kind: TogiSyntaxKind) -> CompletedMarker {
  let m = p.start();
  let range = p.cur_range();
  p.bump(IDENT);
  if p.at(T!['(']) {
    let mut depth = 0_usize;
    loop {
      if p.at(EOF) {
        break;
      }
      if p.at(T!['(']) {
        depth += 1;
      } else if p.at(T![')']) {
        depth -= 1;
      }
      p.bump_any();
      if depth == 0 {
        break;
      }
    }
  } else {
    parse_expression(p).ok();
  }
  if p.at(T!['{']) {
    let mut depth = 0_usize;
    loop {
      if p.at(EOF) {
        break;
      }
      if p.at(T!['{']) {
        depth += 1;
      } else if p.at(T!['}']) {
        depth -= 1;
      }
      p.bump_any();
      if depth == 0 {
        break;
      }
    }
  }
  let completed = m.complete(p, kind);
  p.error(
    p.err_builder("`switch` is not togi syntax", range)
      .with_hint("use `match`: `match x { 1 => 'one', _ => 'other' }`"),
  );
  completed
}

/// `typeof x`: the JavaScript habit for a type test (ADR-0008). The operand
/// parses normally inside a bogus expression, so `typeof x == 'string'`
/// keeps its binary shape under the one habit diagnostic.
fn parse_typeof_habit(p: &mut TogiParser) -> CompletedMarker {
  let m = p.start();
  let range = p.cur_range();
  p.bump(IDENT);
  match parse_unary(p, 0) {
    Present(_) => {},
    Absent => {
      p.error(expected_node("expression", p.cur_range(), p));
    },
  }
  let completed = m.complete(p, TOGI_BOGUS_EXPRESSION);
  p.error(
    p.err_builder("`typeof` is not togi syntax", range)
      .with_hint(
        "test a value's type with a type-test pattern: \
       `match x { String(s) => …, _ => … }`",
      ),
  );
  completed
}

/// `null` as a value: the JavaScript habit (ADR-0008). togi's absent
/// `Option` value is `None`; `undefined` stays the JS global it is.
fn parse_null_habit(p: &mut TogiParser) -> CompletedMarker {
  let m = p.start();
  let range = p.cur_range();
  p.bump(IDENT);
  let completed = m.complete(p, TOGI_BOGUS_EXPRESSION);
  p.error(
    p.err_builder("`null` is not a togi value", range)
      .with_hint(
        "write `None` for an absent `Option` value; `undefined` is accepted \
       as a JS global, but togi has no `null`",
      ),
  );
  p.add_fix(range, Fix {
    message: "replace `null` with `None`".to_owned(),
    edits: vec![TextEdit {
      range,
      replacement: "None".to_owned(),
    }],
  });
  completed
}

/// `/…/flags` in operand position: the JavaScript regex-literal habit
/// (ADR-0008). The token source re-lexes the whole run as one token, so
/// its contents produce no lexer cascade; the fix rewrites it as
/// `new RegExp(r'…')` (a plain string with escapes when the pattern
/// contains a `'`, and the flags as the second argument).
fn parse_regex_habit(p: &mut TogiParser) -> CompletedMarker {
  let Some(range) = p.re_lex_regex() else {
    // A lone `/` with no closing slash on the line: keep the generic
    // missing-expression diagnostic the caller would have produced.
    let m = p.start();
    let slash = p.cur_range();
    p.bump_any();
    let completed = m.complete(p, TOGI_BOGUS_EXPRESSION);
    p.error(expected_node("expression", slash, p));
    return completed;
  };
  let m = p.start();
  p.bump_any();
  let completed = m.complete(p, TOGI_BOGUS_EXPRESSION);
  let text = &p.source().text()[usize::from(range.start()) .. usize::from(range.end())];
  let (content, flags) = text.rfind('/').map_or(("", ""), |closing| {
    (&text[1 .. closing], &text[closing + 1 ..])
  });
  let pattern = if content.contains('\'') {
    let escaped = content.replace('\\', "\\\\").replace('\'', "\\'");
    format!("'{escaped}'")
  } else {
    format!("r'{content}'")
  };
  let replacement = if flags.is_empty() {
    format!("new RegExp({pattern})")
  } else {
    format!("new RegExp({pattern}, '{flags}')")
  };
  p.error(
    p.err_builder("regular-expression literals are not togi syntax", range)
      .with_hint("build the pattern with `new RegExp(r'…')`: `new RegExp(r'\\s+')`"),
  );
  p.add_fix(range, Fix {
    message: "rewrite the regex literal as `new RegExp(r'…')`".to_owned(),
    edits: vec![TextEdit { range, replacement }],
  });
  completed
}

/// A node holding exactly the current token.
pub(super) fn literal(p: &mut TogiParser, kind: TogiSyntaxKind) -> CompletedMarker {
  // Double-quoted and backtick plain strings lex as string literals; flag
  // them here so every string-literal position (expressions, module sources,
  // record keys) gets the habit diagnostic (ADR-0008).
  if kind == TOGI_STRING_LITERAL_EXPRESSION {
    diagnose_foreign_string_literal(p);
  }
  let m = p.start();
  p.bump_any();
  m.complete(p, kind)
}

/// `'text {expr} text'`; the lexer splits it into a head, middle chunks and a
/// tail. A backtick template string lexes the same way and parses into this
/// node (ADR-0008), except that each chunk ends with `${`
/// rather than `{`: the diagnostic's fix swaps the backticks for single
/// quotes and drops each `$`, so the result is an ordinary togi string.
/// `'${'` in a togi string: the `$` is literal text and only `{…}`
/// interpolates, which is rarely what the JS habit means — diagnosed at
/// the `$` with a fix that drops it.
fn diagnose_template_dollar(p: &mut TogiParser, dollar_range: TextRange) {
  p.error(
    p.err_builder("`${` is not togi syntax in a togi string", dollar_range)
      .with_hint("togi interpolation is `{expr}` without the `$`: drop the `$`"),
  );
  p.add_fix(dollar_range, Fix {
    message: "drop the `$`".to_owned(),
    edits: vec![TextEdit {
      range: dollar_range,
      replacement: String::new(),
    }],
  });
}

/// Whether the current token ends an interpolation element (the text up to
/// the next `{`, or the string's tail).
fn at_template_chunk(p: &mut TogiParser) -> bool {
  matches!(
    p.cur(),
    TOGI_STRING_MIDDLE
      | TOGI_STRING_TAIL
      | TOGI_MULTILINE_STRING_MIDDLE
      | TOGI_MULTILINE_STRING_TAIL
  )
}

/// A template whose interpolation failed to parse was probably literal text
/// with a brace in it (`'{"a": 1}'`, `'{}'`, CSS): drop the errors inside
/// the interpolation (including any "double-quoted string" report for text
/// that was never a string) and report the `{` once. The string becomes a
/// bogus expression holding every token, and recovery eats the rest of the
/// interpolation so the tokens after the string still parse. `m` is the
/// template's marker, `elements` and `element` the open list and element
/// markers inside it.
#[allow(clippy::too_many_arguments)]
fn fail_template_at_brace(
  p: &mut TogiParser,
  m: Marker,
  elements: Marker,
  element: Marker,
  brace_range: TextRange,
  diagnostics_before: usize,
  fixes_before: usize,
  multiline: bool,
  completed_elements: usize,
) -> CompletedMarker {
  p.truncate_diagnostics(diagnostics_before, fixes_before);
  element.abandon(p);
  elements.abandon(p);
  let mut more_interp = false;
  loop {
    match p.cur() {
      TOGI_STRING_MIDDLE | TOGI_MULTILINE_STRING_MIDDLE => {
        more_interp = true;
        p.bump_any();
        break;
      },
      TOGI_STRING_TAIL | TOGI_MULTILINE_STRING_TAIL => {
        p.bump_any();
        break;
      },
      EOF => break,
      _ if !multiline && p.has_preceding_line_break() => break,
      _ => p.bump_any(),
    }
  }
  let completed = m.complete(p, TOGI_BOGUS_EXPRESSION);
  let range = completed.range(p);
  let (start, end) = (usize::from(range.start()), usize::from(range.end()));
  let source = p.source().text();
  let interior = if end >= start + 2 {
    source.get(start + 1 .. end - 1).unwrap_or("")
  } else {
    ""
  };
  // A raw string keeps the text exactly, but only when nothing else in the
  // string interpolates or escapes (or would end a raw string early);
  // otherwise escaping this one brace is the smaller change.
  let raw_ok = !multiline
    && completed_elements == 0
    && !more_interp
    && !interior.contains('\\')
    && !interior.contains('\'');
  let (fix_message, edits) = if raw_ok {
    ("rewrite the string as a raw string `r'…'`", vec![
      TextEdit {
        range: TextRange::empty(range.start()),
        replacement: "r".to_owned(),
      },
    ])
  } else {
    ("escape the `{` as `\\{`", vec![TextEdit {
      range: TextRange::empty(brace_range.start()),
      replacement: "\\".to_owned(),
    }])
  };
  p.error(p.err_builder(crate::BRACE_INTERPOLATION_MESSAGE, brace_range));
  p.add_fix(brace_range, Fix {
    message: fix_message.to_owned(),
    edits,
  });
  completed
}

/// Fix edits converting a backtick template's head chunk to a togi string:
/// swap the opening backtick for `'`, escape bare `'`s in the text, and
/// swap a trailing `${` for `{`.
fn backtick_head_edits(head_text: &str, head_range: TextRange, edits: &mut Vec<TextEdit>) {
  edits.push(TextEdit {
    range: sub_range(head_range, 0, 1),
    replacement: "'".to_owned(),
  });
  let inner_end = head_text.len().saturating_sub(2);
  let inner = if head_text.ends_with("${") {
    &head_text[1 .. inner_end]
  } else {
    &head_text[1 ..]
  };
  edits.extend(escape_single_quotes(
    inner,
    sub_range(head_range, 1, 1 + inner.len()),
  ));
  if head_text.ends_with("${") {
    edits.push(TextEdit {
      range: sub_range(head_range, inner_end, head_text.len()),
      replacement: "{".to_owned(),
    });
  }
}

/// Diagnostics for one template interpolation that the brace-failure path
/// did not claim: a record interpolation right after the opening brace
/// (`'{{x}}'`, the Python/C# escaping habit) or no expression at all.
fn diagnose_template_interpolation(p: &mut TogiParser, parsed: ParsedSyntax, double_brace: bool) {
  match parsed {
    Present(expression) =>
      if double_brace && expression.kind(p) == TOGI_RECORD_EXPRESSION {
        let range = expression.range(p);
        p.error(
          p.err_builder("`{{` starts a record interpolation in a togi string", range)
            .with_hint(
              "a literal brace is written `\\{`; to interpolate a record, \
             write `{ ({ … }) }` with spaces around it",
            ),
        );
      },
    Absent => {
      p.error(expected_node("expression", p.cur_range(), p));
    },
  }
}

pub(super) fn parse_template(p: &mut TogiParser) -> CompletedMarker {
  let m = p.start();
  let head_text = p.cur_text().to_owned();
  let head_range = p.cur_range();
  let multiline = p.cur() == TOGI_MULTILINE_STRING_HEAD;
  let backtick = head_text.starts_with('`');
  let mut edits: Vec<TextEdit> = Vec::new();
  if backtick {
    backtick_head_edits(&head_text, head_range, &mut edits);
  }
  // `'${x}'` is the JS habit: the `$` is literal text here, and only the
  // `{x}` interpolates — diagnosed per chunk with a fix that drops the `$`.
  if !backtick && head_text.ends_with("${") && !head_text.ends_with("\\${") {
    diagnose_template_dollar(
      p,
      sub_range(head_range, head_text.len() - 2, head_text.len() - 1),
    );
  }
  p.bump_any();
  let elements = p.start();
  let mut prev_chunk_end = head_range.end();
  let mut completed_elements = 0_usize;
  loop {
    let element = p.start();
    // The `{` of this interpolation is the last byte of the previous chunk.
    // `'{{x}}'` is the Python/C# escaping habit: `{{` with no space starts a
    // record interpolation, not a literal brace.
    let brace_range = TextRange::new(prev_chunk_end - TextSize::from(1_u32), prev_chunk_end);
    let double_brace = p.at(T!['{']) && p.cur_range().start() == prev_chunk_end;
    let diagnostics_before = p.diagnostics_len();
    let fixes_before = p.fixes_len();
    let parsed = p.with_newlines(false, |p| {
      p.with_struct_literals_banned(false, |p| parse_expression(p))
    });
    let inner_failed = parsed.is_absent() || p.diagnostics_len() > diagnostics_before;
    // A string the lexer already gave up on (its line ended, or the file
    // did) keeps the lexer's diagnostic; there is no interpolation left to
    // blame a brace for.
    let unterminated =
      !at_template_chunk(p) && (p.at(EOF) || (!multiline && p.has_preceding_line_break()));
    let junk_after = !at_template_chunk(p) && !unterminated;
    if (inner_failed || junk_after) && !backtick && !unterminated {
      return fail_template_at_brace(
        p,
        m,
        elements,
        element,
        brace_range,
        diagnostics_before,
        fixes_before,
        multiline,
        completed_elements,
      );
    }
    diagnose_template_interpolation(p, parsed, double_brace);
    match p.cur() {
      TOGI_STRING_MIDDLE | TOGI_MULTILINE_STRING_MIDDLE => {
        if backtick {
          collect_backtick_chunk_edits(p, &mut edits, true);
        } else {
          let text = p.cur_text().to_owned();
          let range = p.cur_range();
          prev_chunk_end = range.end();
          if text.ends_with("${") && !text.ends_with("\\${") {
            diagnose_template_dollar(p, sub_range(range, text.len() - 2, text.len() - 1));
          }
        }
        p.bump_any();
        element.complete(p, TOGI_TEMPLATE_ELEMENT);
        completed_elements += 1;
      },
      TOGI_STRING_TAIL | TOGI_MULTILINE_STRING_TAIL => {
        if backtick {
          collect_backtick_chunk_edits(p, &mut edits, false);
        }
        p.bump_any();
        element.complete(p, TOGI_TEMPLATE_ELEMENT);
        break;
      },
      _ => {
        // An unterminated string, which the lexer already reported, or junk in
        // the interpolation (a backtick template, whose own diagnostic below
        // covers it).
        if !p.has_preceding_line_break() && !p.at(EOF) {
          p.error(p.err_builder("expected `}` to close the interpolation", p.cur_range()));
        }
        element.complete(p, TOGI_TEMPLATE_ELEMENT);
        break;
      },
    }
  }
  elements.complete(p, TOGI_TEMPLATE_ELEMENT_LIST);
  let completed = m.complete(p, TOGI_TEMPLATE_EXPRESSION);
  if backtick {
    let range = completed.range(p);
    p.error(
      p.err_builder("backtick template strings are not togi syntax", range)
        .with_hint("togi strings use single quotes: '…{expr}…'"),
    );
    p.add_fix(range, Fix {
      message: "rewrite the template string with single quotes and `{expr}`".to_owned(),
      edits,
    });
  }
  completed
}

/// Fix edits for one chunk of a backtick template after an interpolation: the
/// chunk starts with the closing `}`, holds raw text (whose bare `'`s are
/// escaped), and ends with `${` (a middle chunk) or the closing backtick (the
/// tail).
fn collect_backtick_chunk_edits(p: &mut TogiParser, edits: &mut Vec<TextEdit>, middle: bool) {
  let text = p.cur_text().to_owned();
  let range = p.cur_range();
  let terminator = if middle { 2 } else { 1 };
  let terminated = if middle {
    text.ends_with("${")
  } else {
    text.ends_with('`')
  };
  let inner_end = if terminated {
    text.len().saturating_sub(terminator)
  } else {
    text.len()
  };
  if text.len() > 1 {
    edits.extend(escape_single_quotes(
      &text[1 .. inner_end],
      sub_range(range, 1, inner_end),
    ));
  }
  if terminated {
    let replacement = if middle { "{" } else { "'" };
    edits.push(TextEdit {
      range: sub_range(range, inner_end, text.len()),
      replacement: replacement.to_owned(),
    });
  }
}

/// `name`, `Type::item`, `self`, with an optional turbofish.
fn parse_path(p: &mut TogiParser) -> CompletedMarker {
  let m = p.start();
  parse_path_segment_list(p);
  if p.at(T![::]) {
    parse_turbofish(p);
  } else if p.at(T![<]) && turbofish_ahead(p) {
    diagnose_missing_turbofish(p);
  }
  m.complete(p, TOGI_PATH_EXPRESSION)
}

/// `name (:: segment)*`, stopping before a turbofish `::<`. Shared with
/// variant patterns (`Shape::Circle(radius)`).
pub(super) fn parse_path_segment_list(p: &mut TogiParser) -> CompletedMarker {
  let segments = p.start();
  parse_path_segment(p);
  while p.at(T![::]) && p.lookahead(1) != T![<] {
    p.bump(T![::]);
    // After `::`, any keyword is a name, as after `.` (`Map::new`, `Int::from`).
    if p.at(T![self]) {
      literal(p, TOGI_SELF);
    } else if p.at(IDENT) || TogiSyntaxKind::from_keyword(p.cur_text()).is_some() {
      parse_member_name(p);
    } else {
      p.error(expected_node("name", p.cur_range(), p));
      break;
    }
  }
  segments.complete(p, TOGI_PATH_SEGMENT_LIST)
}

fn parse_path_segment(p: &mut TogiParser) {
  if p.at(T![self]) {
    literal(p, TOGI_SELF);
  } else {
    parse_name(p).ok();
  }
}

/// `(expr)`, `()`, `(a,)` or `(a, b)`. An assignment inside the
/// parentheses (`(x = 2)`) is the JavaScript habit: assignment is a
/// statement, not a value (ADR-0008), so the whole form stays bogus under
/// one diagnostic.
fn parse_parenthesized_or_tuple(p: &mut TogiParser) -> CompletedMarker {
  let m = p.start();
  p.bump(T!['(']);
  // (left range, operator range) when the assignment habit fires.
  let mut assignment: Option<(TextRange, TextRange)> = None;
  let is_tuple = p.with_newlines(false, |p| {
    // Parenthesized, a struct literal is safe in a header (ADR-0008).
    p.with_struct_literals_banned(false, |p| parse_parenthesized_contents(p, &mut assignment))
  });
  p.expect(T![')']);
  if let Some((left_range, eq_range)) = assignment {
    let completed = m.complete(p, TOGI_BOGUS_EXPRESSION);
    let source = p.source().text();
    let left = source
      .get(usize::from(left_range.start()) .. usize::from(left_range.end()))
      .unwrap_or_default()
      .trim();
    p.error(
      p.err_builder("assignment is a statement, not a value", eq_range)
        .with_hint(format!(
          "write the assignment as its own statement: `{left} = …`"
        )),
    );
    return completed;
  }
  m.complete(
    p,
    if is_tuple {
      TOGI_TUPLE_EXPRESSION
    } else {
      TOGI_PARENTHESIZED_EXPRESSION
    },
  )
}

/// The contents of `( … )` after the opening paren: `()` / `(a,)` /
/// `(a, b)` tuples, one parenthesized expression, or the assignment
/// habit (recorded in `assignment`).
fn parse_parenthesized_contents(
  p: &mut TogiParser,
  assignment: &mut Option<(TextRange, TextRange)>,
) -> bool {
  let list = p.start();
  if p.at(T![')']) {
    list.complete(p, TOGI_TUPLE_ELEMENT_LIST);
    return true;
  }
  let first = parse_expression(p);
  let first_range = match &first {
    Present(expression) => Some(expression.range(p)),
    Absent => None,
  };
  first.or_add_diagnostic(p, |p, range| expected_node("expression", range, p));
  if p.at_ts(ASSIGNMENT_OPERATORS) {
    *assignment = Some((first_range.unwrap_or_else(|| p.cur_range()), p.cur_range()));
    p.bump_any();
    parse_expression(p).or_add_diagnostic(p, |p, range| expected_node("expression", range, p));
    list.abandon(p);
    return false;
  }
  if !p.at(T![,]) {
    list.abandon(p);
    return false;
  }
  while p.eat(T![,]) && !p.at(T![')']) {
    parse_expression(p).or_add_diagnostic(p, |p, range| expected_node("expression", range, p));
  }
  list.complete(p, TOGI_TUPLE_ELEMENT_LIST);
  true
}

fn parse_array(p: &mut TogiParser) -> CompletedMarker {
  let m = p.start();
  p.bump(T!['[']);
  p.with_newlines(false, |p| {
    p.with_struct_literals_banned(false, |p| {
      Delimited {
        list_kind: TOGI_ARRAY_ELEMENT_LIST,
        close: T![']'],
        element_name: "expression",
        bogus_kind: TOGI_BOGUS_EXPRESSION,
        parse_element: parse_expression,
      }
      .parse_list(p);
    });
  });
  p.expect(T![']']);
  m.complete(p, TOGI_ARRAY_EXPRESSION)
}

/// `{ name, key: value, 'Content-Type': value }`. In expression position `{`
/// always starts a record; blocks only appear as bodies.
fn parse_record(p: &mut TogiParser) -> CompletedMarker {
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
fn at_record_member_start(p: &mut TogiParser) -> bool {
  p.at(T![...])
    || ((p.at(IDENT) || at_keyword_name(p) || p.cur().is_plain_string_literal())
      && matches!(p.lookahead(1), T![:] | T![,] | T!['}']))
}

#[allow(
  clippy::too_many_lines,
  reason = "one rule per record-member habit (method shorthand, spreads, fields)"
)]
fn parse_record_member(p: &mut TogiParser) -> ParsedSyntax {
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

/// `fn(x) = x * 2` or `fn(x) { ... }` in expression position: the removed
/// closure form (ADR-0008 "Functional forms"). It stays parseable in its
/// own node — with the same optional return type and effect row
/// as a named function — only so the `togi/habit-fn-closure`
/// diagnostic can rewrite it to an arrow: drop `fn`, `=` becomes `=>`, a
/// block body gains `=>` before its `{`, and any return type or effect row
/// (which arrows do not have) are dropped. A block that
/// reads as record fields becomes a parenthesized record body instead,
/// `x => ({ ... })`. The `= expr` body is a full expression: it extends
/// as far as possible, pipes included, like an arrow body.
fn parse_fn_closure(p: &mut TogiParser) -> CompletedMarker {
  let m = p.start();
  let fn_range = p.cur_range();
  p.bump(T![fn]);
  let drop_ranges = parse_fn_closure_signature(p);
  let body_fix = parse_fn_closure_body(p);
  let completed = m.complete(p, TOGI_FN_CLOSURE_EXPRESSION);
  let range = completed.range(p);
  let mut edits = vec![TextEdit {
    range: fn_range,
    replacement: String::new(),
  }];
  edits.extend(drop_ranges.into_iter().map(|drop_range| TextEdit {
    range: drop_range,
    replacement: String::new(),
  }));
  fn_closure_body_edits(body_fix, &mut edits);
  p.error(
    p.err_builder("`fn` closures are not togi syntax", range)
      .with_hint(
        "write closures as arrows: `x => …`, `(x, y) => …` or `() => …` \
         (a block body is `x => { … }`)",
      ),
  );
  p.add_fix(range, Fix {
    message: "rewrite the closure as an arrow closure".to_owned(),
    edits,
  });
  completed
}

/// The signature parts after `fn`: the parameters, then the ranges of any
/// return type and effect row, which arrows do not
/// have and the fix therefore drops.
fn parse_fn_closure_signature(p: &mut TogiParser) -> Vec<TextRange> {
  parse_parameters(p);
  let mut drop_ranges = Vec::new();
  if let Present(return_type) = parse_return_type(p) {
    drop_ranges.push(return_type.range(p));
  }
  if let Present(effects) = parse_effect_row(p) {
    drop_ranges.push(effects.range(p));
  }
  drop_ranges
}

/// How a `fn` closure's body head is rewritten: `=` becomes `=>`, or an
/// insertion at the block's `{` (with parentheses when the block reads
/// as record fields).
#[derive(Clone, Copy)]
enum FnClosureBodyFix {
  Equals(TextRange),
  Block {
    start: TextRange,
    end: TextRange,
    record: bool,
  },
  Missing,
}

fn parse_fn_closure_body(p: &mut TogiParser) -> FnClosureBodyFix {
  if p.at(T![=]) {
    let body = p.start();
    let eq_range = p.cur_range();
    p.bump(T![=]);
    if parse_expression(p).is_absent() {
      p.error(
        p.err_builder("expected an expression after `=`", eq_range)
          .with_hint("add the expression on the same line as the `=`"),
      );
    }
    body.complete(p, TOGI_EXPRESSION_BODY);
    FnClosureBodyFix::Equals(eq_range)
  } else if p.at(T!['{']) {
    let record = at_record_start(p);
    let diagnostics_before = p.diagnostics_len();
    let fixes_before = p.fixes_len();
    let block = parse_block(p);
    let range = block.range(p);
    if record {
      // The block's own errors (the `:` after the field name) are the
      // habit's cascade: the one diagnostic in `parse_fn_closure` stands instead.
      p.truncate_diagnostics(diagnostics_before, fixes_before);
    }
    FnClosureBodyFix::Block {
      start: TextRange::new(range.start(), range.start()),
      end: range,
      record,
    }
  } else {
    p.error(p.err_builder(
      "expected `=` or `{` to start the function body",
      p.cur_range(),
    ));
    FnClosureBodyFix::Missing
  }
}

/// The edits rewriting a `fn` closure's body head to an arrow's.
fn fn_closure_body_edits(body_fix: FnClosureBodyFix, edits: &mut Vec<TextEdit>) {
  match body_fix {
    FnClosureBodyFix::Equals(eq_range) => edits.push(TextEdit {
      range: eq_range,
      replacement: "=>".to_owned(),
    }),
    FnClosureBodyFix::Block {
      start,
      record: false,
      ..
    } => edits.push(TextEdit {
      range: start,
      replacement: "=> ".to_owned(),
    }),
    FnClosureBodyFix::Block {
      start,
      end,
      record: true,
    } => {
      edits.push(TextEdit {
        range: start,
        replacement: "=> (".to_owned(),
      });
      edits.push(TextEdit {
        range: TextRange::empty(end.end()),
        replacement: ")".to_owned(),
      });
    },
    FnClosureBodyFix::Missing => {},
  }
}

/// `await e` / `try e`: the TS prefix habit. The operand parses normally
/// inside a bogus expression; the fix moves the keyword to the postfix
/// form (`.await` / `.try`).
fn parse_prefix_habit(p: &mut TogiParser, word: &str, suffix: &str) -> CompletedMarker {
  let m = p.start();
  let keyword_range = p.cur_range();
  p.bump_any();
  let operand_start = p.cur_range().start();
  let operand_end = match parse_unary(p, 0) {
    Present(operand) => operand.range(p).end(),
    Absent => {
      p.error(expected_node("expression", p.cur_range(), p));
      keyword_range.end()
    },
  };
  let completed = m.complete(p, TOGI_BOGUS_EXPRESSION);
  p.error(
    p.err_builder(format!("prefix `{word}` is not togi syntax"), keyword_range)
      .with_hint(format!("write the postfix form: `value{suffix}`")),
  );
  p.add_fix(keyword_range, Fix {
    message: format!("rewrite `{word} e` as `e{suffix}`"),
    edits: vec![
      TextEdit {
        range: TextRange::new(keyword_range.start(), operand_start),
        replacement: String::new(),
      },
      TextEdit {
        range: TextRange::empty(operand_end),
        replacement: suffix.to_owned(),
      },
    ],
  });
  completed
}

/// Whether the `(…)` at the cursor is an arrow closure's parameter list:
/// the token after its matching `)` is `=>`. Otherwise the parentheses
/// are a parenthesized expression or a tuple. Bracket kinds nest, so a
/// typed parameter (`(x: (Int, Int)) => …`) still finds its match; a
/// `((a)) => …` head matches here too and then fails as a parameter list.
fn arrow_parameters_ahead(p: &mut TogiParser) -> bool {
  let mut depth = 0_i32;
  for index in 0 .. 512 {
    match p.lookahead(index) {
      T!['('] | T!['['] | T!['{'] => depth += 1,
      T![')'] | T![']'] | T!['}'] => {
        depth -= 1;
        if depth == 0 {
          return p.lookahead(index + 1) == T![=>];
        }
        if depth < 0 {
          return false;
        }
      },
      EOF => return false,
      _ => {},
    }
  }
  false
}

/// `x => e`: one bare-name parameter, no parentheses (ADR-0008). The
/// caller has checked that `=>` follows the name; in a match arm the
/// left of `=>` is a pattern instead, so arms never reach this rule.
fn parse_arrow_closure_ident(p: &mut TogiParser) -> CompletedMarker {
  let m = p.start();
  // One bare parameter (`x => …`, `mut x => …`): the full parameter rule,
  // so a bare `mut` binds like a parenthesized one.
  let _ = parse_parameter(p);
  let arrow_range = p.cur_range();
  p.bump(T![=>]);
  parse_arm_body(p, arrow_range);
  m.complete(p, TOGI_CLOSURE_EXPRESSION)
}

/// `(a, b) => e`, `(x: Int) => e` or `() => e`: a parenthesized parameter
/// list. The caller has checked with [`arrow_parameters_ahead`] that the
/// matching `)` is followed by `=>`.
fn parse_arrow_closure_parameters(p: &mut TogiParser) -> CompletedMarker {
  let m = p.start();
  parse_parameters(p);
  let arrow_range = p.cur_range();
  // `expect`, not `bump`: a malformed parameter list (`((a)) => …`) may
  // leave the cursor short of the `=>`, and that is a diagnostic, not a panic.
  p.expect(T![=>]);
  parse_arm_body(p, arrow_range);
  m.complete(p, TOGI_CLOSURE_EXPRESSION)
}

/// A `class`/`impl` form in expression position, kept flat in a bogus
/// expression (see `parse_foreign_form` in `mod.rs`).
fn parse_foreign_expression(p: &mut TogiParser) -> CompletedMarker {
  let m = p.start();
  super::parse_foreign_form(p, m, TOGI_BOGUS_EXPRESSION)
}

/// `|x| x * 2`, `|x: Int| { … }` or `|| 1`: the Rust closure habit (ADR-0008).
/// The fix rewrites the pipes to an arrow: one plain parameter loses both
/// pipes (`x => …`), any other parameter list keeps parentheses
/// (`(x, y) => …`, `(x: Int) => …`), and `||` becomes `() =>`. A `mut`
/// parameter drops its `mut`, which arrows do not have. After `|…|` a
/// `{` starts a block, as after `=>`.
fn parse_pipe_closure(p: &mut TogiParser) -> CompletedMarker {
  let m = p.start();
  let mut edits: Vec<TextEdit> = Vec::new();
  let empty = p.at(T![||]);
  let mut closing: Option<TextRange> = None;
  // Whether a single parameter is written bare in the fix (`x => …`):
  // exactly one parameter with neither `mut` nor a type annotation.
  let mut bare_single = false;
  if empty {
    closing = Some(p.cur_range());
    p.bump(T![||]);
    let list = p.start();
    list.complete(p, TOGI_PIPE_PARAMETER_LIST);
  } else {
    let opening = p.cur_range();
    p.bump(T![|]);
    let list = p.start();
    let mut mut_ranges = Vec::new();
    let mut parameters = 0_usize;
    let mut annotated = false;
    if !p.at(T![|]) && !p.at(EOF) {
      (parameters, mut_ranges, annotated) = parse_pipe_parameters(p);
    }
    list.complete(p, TOGI_PIPE_PARAMETER_LIST);
    bare_single = parameters == 1 && mut_ranges.is_empty() && !annotated;
    edits.push(TextEdit {
      range: opening,
      replacement: if bare_single {
        String::new()
      } else {
        "(".to_owned()
      },
    });
    edits.extend(mut_ranges.into_iter().map(|range| TextEdit {
      range,
      replacement: String::new(),
    }));
    if p.at(T![|]) {
      closing = Some(p.cur_range());
      p.bump(T![|]);
    } else {
      p.error(p.err_builder(
        "expected `|` to close the closure parameters",
        p.cur_range(),
      ));
    }
  }
  if p.at(T!['{']) {
    parse_block(p);
  } else {
    parse_expression(p).or_add_diagnostic(p, |p, range| expected_node("expression", range, p));
  }
  if let Some(closing_range) = closing {
    let replacement = if empty {
      "() =>"
    } else if bare_single {
      " =>"
    } else {
      ") =>"
    };
    edits.push(TextEdit {
      range: closing_range,
      replacement: replacement.to_owned(),
    });
  }
  let completed = m.complete(p, TOGI_PIPE_CLOSURE_EXPRESSION);
  let range = completed.range(p);
  p.error(
    p.err_builder("`|x|` closures are not togi syntax", range)
      .with_hint("write closures as arrows: `x => …`, `(x, y) => …` or `() => …`"),
  );
  p.add_fix(range, Fix {
    message: "rewrite the closure as an arrow closure".to_owned(),
    edits,
  });
  completed
}

/// The parameters between the pipes of a pipe closure, comma-separated
/// like a `fn` parameter list. Returns the parameter count, the ranges
/// of any `mut` keywords, and whether any parameter carries a type
/// annotation — everything the arrow fix needs to choose between the
/// bare (`x => …`) and parenthesized (`(x) => …`) spellings.
fn parse_pipe_parameters(p: &mut TogiParser) -> (usize, Vec<TextRange>, bool) {
  let mut count = 0_usize;
  let mut mut_ranges = Vec::new();
  let mut annotated = false;
  loop {
    if p.at(EOF) || p.at(T![|]) {
      break;
    }
    let parameter = p.start();
    if p.at(T![mut]) {
      mut_ranges.push(p.cur_range());
      p.bump(T![mut]);
    }
    if parse_name(p).is_absent() {
      p.error(expected_node("parameter name", p.cur_range(), p));
      parameter.abandon(p);
      break;
    }
    count += 1;
    if p.at(T![:]) {
      annotated = true;
      p.with_pipe_parameters(true, |p| {
        parse_type_annotation(p);
      });
    }
    parameter.complete(p, TOGI_PIPE_PARAMETER);
    if !p.eat(T![,]) || p.at(T![|]) {
      break;
    }
  }
  (count, mut_ranges, annotated)
}

/// `new THREE.Mesh(a, b)`: the callee is a path with member accesses but no
/// calls, so that the arguments belong to `new`.
fn parse_new(p: &mut TogiParser) -> CompletedMarker {
  let m = p.start();
  p.bump(T![new]);
  if p.at(IDENT) {
    let mut callee = parse_path(p);
    while p.at(T![.]) {
      let member = callee.precede(p);
      p.bump(T![.]);
      parse_member_name(p);
      callee = member.complete(p, TOGI_MEMBER_EXPRESSION);
    }
  } else {
    p.error(expected_node("class name", p.cur_range(), p));
  }
  if p.at(T!['(']) {
    parse_call_arguments(p);
  } else {
    p.error(p.err_builder("expected `(` with the constructor arguments", p.cur_range()));
  }
  m.complete(p, TOGI_NEW_EXPRESSION)
}

/// `unsafe { ... }`: an expression wrapping a block (ADR-0024 uses it as a
/// value, `unsafe { Array::fromJsUnchecked(jsArray) }`), so it works anywhere
/// an expression does, including as a statement. The block's own statements
/// follow the usual newline rule.
fn parse_unsafe_expression(p: &mut TogiParser) -> CompletedMarker {
  let m = p.start();
  p.bump(T![unsafe]);
  if p.at(T!['{']) {
    p.with_unsafe(|p| {
      parse_block(p);
    });
  } else {
    p.error(p.err_builder("expected `{` after `unsafe`", p.cur_range()));
  }
  m.complete(p, TOGI_UNSAFE_EXPRESSION)
}

/// `...base` in a record, array or call arguments, as in JavaScript
/// (ADR-0008). The argument is a full expression, so it stops at the comma
/// that separates list elements.
pub(super) fn parse_spread_expression(p: &mut TogiParser) -> CompletedMarker {
  let m = p.start();
  p.bump(T![...]);
  parse_expression(p).or_add_diagnostic(p, |p, range| expected_node("expression", range, p));
  m.complete(p, TOGI_SPREAD_EXPRESSION)
}

/// `if cond { ... }`, `if let pat = expr { ... }`, each with an optional
/// `else` branch (`else { ... }` or `else if ...`). An `else` on the line
/// after the closing `}` still binds to this `if`: it cannot start a
/// statement, so the newline rule does not end the expression before it.
fn parse_if_expression(p: &mut TogiParser) -> CompletedMarker {
  let m = p.start();
  p.bump(T![if]);
  parse_if_condition(p);
  if p.at(T!['{']) {
    parse_block(p);
  } else {
    p.error(p.err_builder("expected `{` to start the if body", p.cur_range()));
  }
  if p.at(T![else]) {
    let else_clause = p.start();
    p.bump(T![else]);
    if p.at(T![if]) {
      parse_if_expression(p);
    } else if p.at(T!['{']) {
      parse_block(p);
    } else {
      p.error(p.err_builder("expected `{` or `if` after `else`", p.cur_range()));
    }
    else_clause.complete(p, TOGI_ELSE_CLAUSE);
  }
  m.complete(p, TOGI_IF_EXPRESSION)
}

/// An `if` condition: a plain expression, or `let pat = expr`. The condition
/// expression stops before the `{` that opens the body, because a block is
/// not an infix or postfix continuation.
pub(super) fn parse_if_condition(p: &mut TogiParser) {
  // A bare struct literal here would clash with the body block (ADR-0008).
  p.with_struct_literals_banned(true, |p| parse_if_condition_inner(p));
}

fn parse_if_condition_inner(p: &mut TogiParser) {
  let m = p.start();
  if p.at(T![let]) {
    p.bump(T![let]);
    parse_pattern(p).or_add_diagnostic(p, |p, range| expected_node("pattern", range, p));
    if p.at(T![=]) {
      super::parse_expression_after_eq(p).ok();
    } else {
      p.expect(T![=]);
      parse_expression(p).or_add_diagnostic(p, |p, range| expected_node("expression", range, p));
    }
    m.complete(p, TOGI_LET_CONDITION);
  } else {
    parse_expression(p).or_add_diagnostic(p, |p, range| expected_node("expression", range, p));
    m.complete(p, TOGI_EXPRESSION_CONDITION);
  }
}

/// `match subject { pattern (if guard)? => body }`; like `if`, an
/// expression. The subject stops before the `{` that opens the arms,
/// because a block is not an infix or postfix continuation. Inside the
/// braces line breaks are significant again, whatever the context outside
/// is, so that arms stay separated by newlines (and a `-1` arm is not glued
/// to the body before it).
fn parse_match_expression(p: &mut TogiParser, subjectless_ok: bool) -> CompletedMarker {
  let m = p.start();
  let match_range = p.cur_range();
  p.bump(T![match]);
  if p.at(T!['{']) {
    // No subject: only the `expr |> match { … }` form (ADR-0008) allows
    // it, and the caller (`parse_binary`, at a `|>`) is the only place
    // that passes `subjectless_ok`. The arms still parse either way.
    if !subjectless_ok {
      p.error(
        p.err_builder("a `match` needs a subject", match_range)
          .with_hint(
            "write the subject first: `match value { … }`, or pipe into \
             the match: `value |> match { … }`",
          ),
      );
    }
  } else {
    // A bare struct literal subject would clash with the arms block.
    p.with_struct_literals_banned(true, |p| {
      parse_expression(p).or_add_diagnostic(p, |p, range| expected_node("expression", range, p));
    });
  }
  let mut open_range = None;
  if p.at(T!['{']) {
    open_range = Some(p.cur_range());
    p.bump(T!['{']);
    p.with_newlines(true, |p| MatchArmList.parse_list(p));
  } else {
    p.error(p.err_builder("expected `{` to start the match arms", p.cur_range()));
    // Still complete an (empty) arms list: the typed `arms()`
    // accessor reads the slot as a list node and panics when the
    // slot is empty, so a missing `{` must not leave it vacant.
    let arms = p.start();
    arms.complete(p, TOGI_MATCH_ARM_LIST);
  }
  match open_range {
    Some(open_range) => expect_closing_brace(p, open_range),
    None => {
      p.expect(T!['}']);
    },
  }
  m.complete(p, TOGI_MATCH_EXPRESSION)
}

struct MatchArmList;

impl ParseNodeList for MatchArmList {
  type Kind = TogiSyntaxKind;
  type Parser<'source> = TogiParser<'source>;

  const LIST_KIND: Self::Kind = TOGI_MATCH_ARM_LIST;

  fn parse_element(&mut self, p: &mut Self::Parser<'_>) -> ParsedSyntax {
    parse_match_arm(p)
  }

  fn is_at_list_end(&self, p: &mut Self::Parser<'_>) -> bool {
    p.at(T!['}']) || p.at(EOF)
  }

  fn recover(&mut self, p: &mut Self::Parser<'_>, parsed: ParsedSyntax) -> RecoveryResult {
    // Recovery stops at the next line break, so a broken arm never swallows
    // the arms after it.
    parsed.or_recover_with_token_set(
      p,
      &ParseRecoveryTokenSet::new(TOGI_BOGUS_MATCH_ARM, token_set![T!['}']])
        .enable_recovery_on_line_break(),
      |p, range| expected_node("match arm", range, p),
    )
  }
}

/// `pattern (if guard)? => body`. The body is an expression, so one that
/// starts with `{` is a record literal, as everywhere in expression
/// position.
fn parse_match_arm(p: &mut TogiParser) -> ParsedSyntax {
  if p.at(T!['}']) || p.at(EOF) {
    return Absent;
  }
  let m = p.start();
  if parse_pattern(p).is_absent() {
    p.error(expected_node("pattern", p.cur_range(), p));
    if !p.at(T![=>]) {
      // Let the list recover: skip the rest of this arm's line as bogus.
      m.abandon(p);
      return Absent;
    }
  }
  if p.at(T![if]) {
    let guard = p.start();
    p.bump(T![if]);
    parse_expression(p).or_add_diagnostic(p, |p, range| expected_node("expression", range, p));
    guard.complete(p, TOGI_MATCH_GUARD);
  }
  let arrow_range = p.cur_range();
  p.expect(T![=>]);
  parse_arm_body(p, arrow_range);
  // A comma after an arm (including a trailing one) separates arms on one
  // line; without one, the next arm must start on a new line. The comma
  // belongs to the arm node, so the arm list holds nothing but arms.
  if !p.eat(T![,]) && !eat_semicolons(p, T!['}']) {
    expect_line_break(p, "match arm", T!['}']);
  }
  Present(m.complete(p, TOGI_MATCH_ARM))
}

/// The body after `=>`: `{` starts a block, anything else is an expression,
/// so a record value is written `({ … })`. A line ending in `=>` continues
/// on the next line, like a line ending in `=` (ADR-0008): the body may
/// start there. The one exception is a missing body, where the next line
/// starts the next arm (`pattern => …`): that is reported at the `=>` and
/// nothing is consumed, so the next arm still parses as an arm.
pub(super) fn parse_arm_body(p: &mut TogiParser, arrow_range: TextRange) {
  if p.has_preceding_line_break() && next_line_starts_arm(p) {
    p.error(
      p.err_builder("expected an expression after `=>`", arrow_range)
        .with_hint("add the arm body after the `=>` (a record value is written `({ … })`)"),
    );
  } else if p.at(T!['{']) && at_record_start(p) {
    // `=> { value: v }`: a `{` after `=>` starts a block, so a body that
    // looks like record fields is the record habit — parse it as a record
    // under a diagnostic whose fix parenthesizes it.
    let record = parse_record(p);
    let range = record.range(p);
    p.error(
      p.err_builder("a `{` after `=>` starts a block, not a record", range)
        .with_hint("wrap the record in parentheses: `({ value: v })`"),
    );
    p.add_fix(range, Fix {
      message: "wrap the record in parentheses".to_owned(),
      edits: vec![
        TextEdit {
          range: TextRange::empty(range.start()),
          replacement: "(".to_owned(),
        },
        TextEdit {
          range: TextRange::empty(range.end()),
          replacement: ")".to_owned(),
        },
      ],
    });
  } else if p.at(T!['{']) {
    parse_block(p);
  } else {
    parse_expression(p).or_add_diagnostic(p, |p, range| expected_node("expression", range, p));
  }
}

/// Whether the line at the cursor (just after a `=>` at a line end) starts
/// another arm: a `=>` at bracket depth zero within the next few tokens,
/// before a comma or the closing `}`. A body expression on that line has no
/// top-level `=>`, so it is not mistaken for an arm.
fn next_line_starts_arm(p: &mut TogiParser) -> bool {
  let mut depth = 0_i32;
  for index in 0 .. 32 {
    let (kind, line_break) = p.lookahead_with_line_break(index);
    // The scan stays on the line the body would start on: a token after a
    // further line break belongs to a later arm, not to this line's shape.
    if index > 0 && line_break && depth == 0 {
      return false;
    }
    match kind {
      T!['('] | T!['['] | T!['{'] => depth += 1,
      T![')'] | T![']'] => depth -= 1,
      T!['}'] => {
        if depth == 0 {
          return true;
        }
        depth -= 1;
      },
      T![=>] if depth == 0 => return true,
      T![,] if depth == 0 => return false,
      EOF => return true,
      _ => {},
    }
  }
  false
}

/// Whether the `{` at the cursor opens record fields (`name: value`)
/// rather than a block: an identifier, keyword or string key followed
/// by `:`.
pub(super) fn at_record_start(p: &mut TogiParser) -> bool {
  let first = p.lookahead(1);
  (first == IDENT || first.is_plain_string_literal() || first.is_keyword())
    && p.lookahead(2) == T![:]
}

/// `handle expr { clauses }` (ADR-0007): an expression that interprets the
/// effects performed by `expr`. The handled expression stops before the `{`
/// that opens the clauses, because a block is not an infix or postfix
/// continuation.
fn parse_handle_expression(p: &mut TogiParser) -> CompletedMarker {
  let m = p.start();
  p.bump(T![handle]);
  // A bare struct literal here would clash with the clauses block.
  p.with_struct_literals_banned(true, |p| {
    parse_expression(p).or_add_diagnostic(p, |p, range| expected_node("expression", range, p));
  });
  if p.at(T!['{']) {
    let open_range = p.cur_range();
    p.bump(T!['{']);
    p.with_newlines(true, |p| HandlerClauseList.parse_list(p));
    expect_closing_brace(p, open_range);
  } else {
    p.error(p.err_builder("expected `{` to start the handler clauses", p.cur_range()));
  }
  m.complete(p, TOGI_HANDLE_EXPRESSION)
}

struct HandlerClauseList;

impl ParseNodeList for HandlerClauseList {
  type Kind = TogiSyntaxKind;
  type Parser<'source> = TogiParser<'source>;

  const LIST_KIND: Self::Kind = TOGI_HANDLER_CLAUSE_LIST;

  fn parse_element(&mut self, p: &mut Self::Parser<'_>) -> ParsedSyntax {
    parse_handler_clause(p)
  }

  fn is_at_list_end(&self, p: &mut Self::Parser<'_>) -> bool {
    p.at(T!['}'])
  }

  fn recover(&mut self, p: &mut Self::Parser<'_>, parsed: ParsedSyntax) -> RecoveryResult {
    parsed.or_recover_with_token_set(
      p,
      &ParseRecoveryTokenSet::new(TOGI_BOGUS, token_set![T!['}']]).enable_recovery_on_line_break(),
      |p, range| expected_node("handler clause", range, p),
    )
  }
}

/// `abort(reason) => Err(reason)` or the result-transforming
/// `return(order) => Ok(order)` (ADR-0007). The parameters are the operation's
/// argument binders, spelled like a parameter list; what a `ctl` clause binds
/// as `resume` is a semantic question the parser does not settle (ADR-0016
/// names it, but gives it no binder syntax).
///
/// Clauses are separated by line breaks, like statements: neither a trailing
/// comma nor the `;` of ADR-0007's one-line spelling is accepted here.
fn parse_handler_clause(p: &mut TogiParser) -> ParsedSyntax {
  let m = p.start();
  let kind = match p.cur() {
    T![return] => {
      p.bump(T![return]);
      TOGI_RETURN_CLAUSE
    },
    IDENT => {
      parse_name(p).ok();
      TOGI_OPERATION_CLAUSE
    },
    _ => {
      m.abandon(p);
      return Absent;
    },
  };
  parse_parameters(p);
  let arrow_range = p.cur_range();
  p.expect(T![=>]);
  parse_arm_body(p, arrow_range);
  // As with match arms, a comma (trailing included) separates clauses on one
  // line; without one, the next clause must start on a new line.
  if !p.eat(T![,]) && !eat_semicolons(p, T!['}']) {
    expect_line_break(p, "handler clause", T!['}']);
  }
  Present(m.complete(p, kind))
}
