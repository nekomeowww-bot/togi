use biome_parser::{
  CompletedMarker,
  Parser,
  diagnostic::expected_node,
  parsed_syntax::ParsedSyntax::{Absent, Present},
};
use biome_rowan::TextRange;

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
use super::parse_expression;
use super::{
  super::{parse_block, parse_parameter, parse_parameters},
  match_expr::{at_record_start, parse_arm_body},
  operators::parse_unary,
};
#[allow(
  clippy::enum_glob_use,
  reason = "syntax kinds read like grammar terminals"
)]
use crate::{
  TogiSyntaxKind::*,
  diagnostics::{Fix, FixSafety, TextEdit},
  grammar::types::{parse_effect_row, parse_return_type},
  parser::TogiParser,
};
pub(super) fn parse_fn_closure(p: &mut TogiParser) -> CompletedMarker {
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
    safety: FixSafety::Exact,
    message: "rewrite the closure as an arrow closure".to_owned(),
    edits,
  });
  completed
}
/// The signature parts after `fn`: the parameters, then the ranges of any
/// return type and effect row, which arrows do not
/// have and the fix therefore drops.
pub(super) fn parse_fn_closure_signature(p: &mut TogiParser) -> Vec<TextRange> {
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
pub(super) enum FnClosureBodyFix {
  Equals(TextRange),
  Block {
    start: TextRange,
    end: TextRange,
    record: bool,
  },
  Missing,
}
pub(super) fn parse_fn_closure_body(p: &mut TogiParser) -> FnClosureBodyFix {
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
pub(super) fn fn_closure_body_edits(body_fix: FnClosureBodyFix, edits: &mut Vec<TextEdit>) {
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
pub(super) fn parse_prefix_habit(p: &mut TogiParser, word: &str, suffix: &str) -> CompletedMarker {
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
    safety: FixSafety::Exact,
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
/// Whether `async` at the cursor starts an async arrow closure:
/// `async (…) => …`, `async x => …` or `async mut x => …`. A call to a
/// value named `async` (`async()` / `async(1)`) has no `=>` after its
/// parameter-shaped head, and a bare-ident closure over a parameter
/// named `async` (`async => …`) is the plain arrow form, so neither
/// fires.
pub(super) fn async_arrow_ahead(p: &mut TogiParser) -> bool {
  if p.lookahead(1) == T!['('] {
    let mut depth = 0_i32;
    for index in 1 .. 512 {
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
    return false;
  }
  (p.lookahead(1) == IDENT && p.lookahead(2) == T![=>])
    || (p.lookahead(1) == T![mut] && p.lookahead(2) == IDENT && p.lookahead(3) == T![=>])
}
/// `async () => …` / `async x => …`: the JavaScript async-arrow habit.
/// The closure parses normally (parameters, `=>`, body, as for a plain
/// arrow) inside a bogus expression under the one `togi/habit-async`
/// diagnostic, whose fix drops `async`; without this the head reads as
/// a call to a path named `async` and the `=>` cascades as a syntax
/// error. The caller has checked [`async_arrow_ahead`].
pub(super) fn parse_async_arrow_closure(p: &mut TogiParser) -> CompletedMarker {
  let m = p.start();
  let range = p.cur_range();
  p.bump(IDENT);
  if p.at(T!['(']) {
    parse_parameters(p);
  } else {
    let _ = parse_parameter(p);
  }
  let arrow_range = p.cur_range();
  p.expect(T![=>]);
  parse_arm_body(p, arrow_range);
  let completed = m.complete(p, TOGI_BOGUS_EXPRESSION);
  p.error(
    p.err_builder("`async` is not togi syntax", range)
      .with_hint(
        "a closure is async when it awaits: drop `async`, declare the effect \
         where needed (`fn name() with Async { … }`), and use `.await` inside",
      ),
  );
  p.add_fix(range, Fix {
    safety: FixSafety::Exact,
    message: "drop `async`".to_owned(),
    edits: vec![TextEdit {
      range,
      replacement: String::new(),
    }],
  });
  completed
}
/// Whether the `(…)` at the cursor is an arrow closure's parameter list:
/// the token after its matching `)` is `=>`. Otherwise the parentheses
/// are a parenthesized expression or a tuple. Bracket kinds nest, so a
/// typed parameter (`(x: (Int, Int)) => …`) still finds its match; a
/// `((a)) => …` head matches here too and then fails as a parameter list.
pub(super) fn arrow_parameters_ahead(p: &mut TogiParser) -> bool {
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
pub(super) fn parse_arrow_closure_ident(p: &mut TogiParser) -> CompletedMarker {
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
pub(super) fn parse_arrow_closure_parameters(p: &mut TogiParser) -> CompletedMarker {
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
pub(super) fn parse_foreign_expression(p: &mut TogiParser) -> CompletedMarker {
  let m = p.start();
  super::super::items::parse_foreign_form(p, m, TOGI_BOGUS_EXPRESSION)
}
