use biome_parser::{
  CompletedMarker,
  Marker,
  Parser,
  diagnostic::expected_node,
  parsed_syntax::ParsedSyntax::{self, Absent, Present},
  token_source::TokenSource,
};
use biome_rowan::{TextRange, TextSize};

/// `'text {expr} text'`; the lexer splits it into a head, middle chunks and a
/// tail. A backtick template string lexes the same way and parses into this
/// node (ADR-0008), except that each chunk ends with `${`
/// rather than `{`: the diagnostic's fix swaps the backticks for single
/// quotes and drops each `$`, so the result is an ordinary togi string.
/// `'${'` in a togi string: the `$` is literal text and only `{…}`
/// interpolates, which is rarely what the JS habit means — diagnosed at
/// the `$` with a fix that drops it.
use super::parse_expression;
use super::{escape_single_quotes, sub_range};
#[allow(
  clippy::enum_glob_use,
  reason = "syntax kinds read like grammar terminals"
)]
use crate::{
  TogiSyntaxKind::*,
  diagnostics::{Fix, FixSafety, TextEdit},
  parser::TogiParser,
};
pub(super) fn diagnose_template_dollar(p: &mut TogiParser, dollar_range: TextRange) {
  p.error(
    p.err_builder("`${` is not togi syntax in a togi string", dollar_range)
      .with_hint("togi interpolation is `{expr}` without the `$`: drop the `$`"),
  );
  p.add_fix(dollar_range, Fix {
    safety: FixSafety::Exact,
    message: "drop the `$`".to_owned(),
    edits: vec![TextEdit {
      range: dollar_range,
      replacement: String::new(),
    }],
  });
}

/// Whether the current token ends an interpolation element (the text up to
/// the next `{`, or the string's tail).
pub(super) fn at_template_chunk(p: &mut TogiParser) -> bool {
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
#[derive(Debug, Clone, Copy)]
pub(super) struct TemplateFailure {
  brace_range: TextRange,
  diagnostics_before: usize,
  fixes_before: usize,
  multiline: bool,
  completed_elements: usize,
}

pub(super) fn fail_template_at_brace(
  p: &mut TogiParser,
  m: Marker,
  elements: Marker,
  element: Marker,
  failure: TemplateFailure,
) -> CompletedMarker {
  let TemplateFailure {
    brace_range,
    diagnostics_before,
    fixes_before,
    multiline,
    completed_elements,
  } = failure;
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
    safety: FixSafety::Exact,
    message: fix_message.to_owned(),
    edits,
  });
  completed
}

/// Fix edits converting a backtick template's head chunk to a togi string:
/// swap the opening backtick for `'`, escape bare `'`s in the text, and
/// swap a trailing `${` for `{`.
pub(super) fn backtick_head_edits(
  head_text: &str,
  head_range: TextRange,
  edits: &mut Vec<TextEdit>,
) {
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
pub(super) fn diagnose_template_interpolation(
  p: &mut TogiParser,
  parsed: ParsedSyntax,
  double_brace: bool,
) {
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

pub(in crate::grammar) fn parse_template(p: &mut TogiParser) -> CompletedMarker {
  parse_template_inner(p, false)
}

/// A backtick template directly after a tag (a name followed by a
/// backtick template): it parses into the same template node, but the
/// plain backtick-string diagnostic is
/// suppressed — the caller reports the whole tag-plus-template span as
/// `togi/habit-tagged-template` instead.
pub(in crate::grammar) fn parse_tagged_template(p: &mut TogiParser) -> CompletedMarker {
  parse_template_inner(p, true)
}

fn parse_template_inner(p: &mut TogiParser, tagged: bool) -> CompletedMarker {
  let m = p.start();
  let head_text = p.cur_text().to_owned();
  let head_range = p.cur_range();
  let multiline = p.cur() == TOGI_MULTILINE_STRING_HEAD;
  let backtick = head_text.starts_with('`');
  let mut edits: Vec<TextEdit> = Vec::new();
  if backtick && !tagged {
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
      return fail_template_at_brace(p, m, elements, element, TemplateFailure {
        brace_range,
        diagnostics_before,
        fixes_before,
        multiline,
        completed_elements,
      });
    }
    diagnose_template_interpolation(p, parsed, double_brace);
    match p.cur() {
      TOGI_STRING_MIDDLE | TOGI_MULTILINE_STRING_MIDDLE => {
        if backtick {
          if !tagged {
            collect_backtick_chunk_edits(p, &mut edits, true);
          }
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
        if backtick && !tagged {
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
  if backtick && !tagged {
    let range = completed.range(p);
    p.error(
      p.err_builder("backtick template strings are not togi syntax", range)
        .with_hint("togi strings use single quotes: '…{expr}…'"),
    );
    p.add_fix(range, Fix {
      safety: FixSafety::Exact,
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
pub(super) fn collect_backtick_chunk_edits(
  p: &mut TogiParser,
  edits: &mut Vec<TextEdit>,
  middle: bool,
) {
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
