//! Bracket-pair matching and multiline decisions.

use rustc_hash::FxHashMap;
use togi_syntax::TogiSyntaxKind;

use super::{
  INDENT,
  MAX_WIDTH,
  spacing::{flat_len, pair_category},
  tokens::{Pair, PairCategory, Tok},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Break {
  Inline,
  Structural(usize),
  Continuation(usize),
}

pub fn match_pairs(
  toks: &mut [Tok],
) -> (Vec<Pair>, FxHashMap<usize, usize>, FxHashMap<usize, usize>) {
  let mut pairs: Vec<Pair> = Vec::new();
  let mut opener_stack: Vec<usize> = Vec::new();
  let mut enclosing: Vec<Option<usize>> = vec![None; toks.len()];
  let mut open_to_pair: FxHashMap<usize, usize> = FxHashMap::default();
  let mut close_to_pair: FxHashMap<usize, usize> = FxHashMap::default();
  for (index, tok) in toks.iter().enumerate() {
    match tok.kind {
      TogiSyntaxKind::L_PAREN | TogiSyntaxKind::L_CURLY | TogiSyntaxKind::L_BRACK => {
        enclosing[index] = opener_stack.last().copied();
        let pair_index = pairs.len();
        pairs.push(Pair {
          open: index,
          close: usize::MAX,
          category: pair_category(tok.parent),
          multiline: false,
          empty: true,
          top_commas: Vec::new(),
          insert_trailing_comma: false,
          drop_commas: Vec::new(),
          width_decided: false,
          measured: false,
        });
        open_to_pair.insert(index, pair_index);
        opener_stack.push(pair_index);
      },
      TogiSyntaxKind::R_PAREN | TogiSyntaxKind::R_CURLY | TogiSyntaxKind::R_BRACK => {
        if let Some(pair_index) = opener_stack.pop() {
          pairs[pair_index].close = index;
          close_to_pair.insert(index, pair_index);
          enclosing[index] = Some(pair_index);
        }
      },
      _ => {
        enclosing[index] = opener_stack.last().copied();
      },
    }
  }
  for (index, enclosed) in enclosing.iter().enumerate() {
    toks[index].enclosing_pair = *enclosed;
  }
  for pair in &mut pairs {
    if pair.close == usize::MAX {
      continue;
    }
    let inner_depth = toks[pair.open].depth_before + 1;
    pair.empty = pair.close == pair.open + 1;
    for (offset, tok) in toks[pair.open + 1 .. pair.close].iter().enumerate() {
      if tok.kind == TogiSyntaxKind::COMMA && tok.depth_before == inner_depth {
        pair.top_commas.push(pair.open + 1 + offset);
      }
    }
  }
  (pairs, open_to_pair, close_to_pair)
}

pub fn finish_pairs(toks: &[Tok], pairs: &mut [Pair], block_counts: &FxHashMap<usize, usize>) {
  let mut order: Vec<usize> = (0 .. pairs.len()).collect();
  order.sort_by_key(|&index| pairs[index].close - pairs[index].open);
  for &pair_index in &order {
    let (open, close, category) = {
      let pair = &pairs[pair_index];
      (pair.open, pair.close, pair.category)
    };
    if close == usize::MAX {
      continue;
    }
    // The closer's own trailing line comment (`g(x) // c`) is outside
    // the pair and must not explode it; a line comment leading the
    // closer still forces multiline via `orig_multi` below.
    let has_line_comment = (open + 1 .. close).any(|index| toks[index].has_line_comment());
    let has_multi_token = (open + 1 .. close).any(|index| toks[index].text.contains('\n'));
    let orig_multi = (open + 1 ..= close).any(|index| toks[index].leading_newlines > 0);
    let child_multi = pairs.iter().enumerate().any(|(other_index, other)| {
      other_index != pair_index && other.multiline && other.open > open && other.close < close
    });
    let boundary = toks[open].boundary_start;
    let prefix = flat_len(toks, boundary, close + 1) + INDENT * toks[open].depth_before;
    let too_long = prefix > MAX_WIDTH;
    let empty = close == open + 1;
    let stmts = block_counts.get(&open).copied().unwrap_or(0);
    let single_force = orig_multi || has_line_comment || has_multi_token || child_multi;
    let multiline = match category {
      PairCategory::Block =>
        has_line_comment
          || (!empty && (orig_multi || has_multi_token || child_multi || too_long || stmts > 1)),
      PairCategory::OpList =>
        has_line_comment || (!empty && (orig_multi || child_multi || too_long)),
      PairCategory::Arms | PairCategory::CommaList | PairCategory::TupleList =>
        has_line_comment || (!empty && (orig_multi || has_multi_token || child_multi || too_long)),
      // Singles (grouping/indexing brackets) carry no width term at
      // all, so there is no width heuristic to migrate: only forced
      // layout breaks them, by design.
      PairCategory::Single => !empty && single_force,
    };
    // Pairs inside a template interpolation never break by width or by a
    // child's breaks: their width measurement starts at the enclosing
    // statement boundary and so counts preceding string text, and a break
    // inside a single-line interpolation would terminate the string (and
    // not round-trip). Inside a multi-line template only the original
    // layout (an original line break, or a line comment) may keep a pair
    // multiline. Commas inside interpolations are preserved as written.
    let multiline = if toks[open].in_single_line_template {
      false
    } else if toks[open].in_template_element {
      !empty && (orig_multi || has_line_comment)
    } else {
      multiline
    };
    // Call arguments not forced multiline by the original layout, a
    // line comment, a multi-token token, or a forced child are
    // printed through a dprint condition region instead of the width
    // prefix heuristic (`too_long`): the flat layout overflows at
    // width 100 or it does not. The region cannot be used for
    // parameter lists: the printer rolls back to the flat layout's
    // possible-newline save point when *following* same-line content
    // (a long body or return type) crosses the width, so the
    // parameters are pulled open by text outside the pair (measured:
    // `fn view(a) = <div title='<long template>'>` expands its `(a)`,
    // and `function_signatures` stopped being idempotent). Parameter
    // lists — and the other comma-list families gated by parent below
    // — therefore measure their fit at build time instead (a trial
    // flat replay judged by the actual emission column), which by
    // construction never looks at following content. Template
    // interpolations keep the explicit decision above (no width
    // breaks are generated inside them).
    let forced = has_line_comment || (!empty && (orig_multi || has_multi_token || child_multi));
    let width_decided = category == PairCategory::CommaList
      && toks[open].parent == Some(TogiSyntaxKind::TOGI_CALL_ARGUMENTS)
      && !empty
      && !forced
      && toks[close].leading_comments.is_empty()
      && !toks[open].in_template_element
      && !toks[open].in_single_line_template;
    // `TOGI_ATTRIBUTE_ARGUMENTS` is deliberately absent: expanding an
    // attribute list leaves the following item at a continuation
    // indent on reformat (non-idempotent), so attributes keep the
    // explicit heuristic until that interaction is fixed. Blocks are
    // measured only with at most one statement: several statements
    // always break (the explicit `stmts > 1` rule) regardless of fit.
    let measured_family = is_measured_family(category, toks[open].parent, stmts);
    let measured = measured_family
      && !empty
      && !forced
      && toks[close].leading_comments.is_empty()
      && !toks[open].in_template_element
      && !toks[open].in_single_line_template;
    pairs[pair_index].width_decided = width_decided;
    pairs[pair_index].measured = measured;
    pairs[pair_index].multiline = multiline && !width_decided && !measured;
    let top_commas = pairs[pair_index].top_commas.clone();
    let ends_with_comma =
      !top_commas.is_empty() && *top_commas.last().expect("non-empty checked") == close - 1;
    let element_count = if empty {
      0
    } else if ends_with_comma {
      top_commas.len()
    } else {
      top_commas.len() + 1
    };
    if width_decided || measured {
      // Trailing-comma insert/drop is part of the width layout: the
      // expanded layout inserts it, the flat layout drops a trailing
      // comma (only when comment-free, as below).
    } else if category == PairCategory::Arms && multiline {
      pairs[pair_index].drop_commas = top_commas;
    } else if matches!(category, PairCategory::CommaList | PairCategory::TupleList) {
      if multiline {
        pairs[pair_index].insert_trailing_comma =
          !empty && !ends_with_comma && !toks[close - 1].trailing_line_comment;
      } else if ends_with_comma
        && !(category == PairCategory::TupleList && element_count == 1)
        && top_commas.iter().all(|&comma| !toks[comma].has_comment())
      {
        let last = *top_commas.last().expect("non-empty checked");
        pairs[pair_index].drop_commas.push(last);
      }
    }
    if toks[open].in_template_element {
      pairs[pair_index].drop_commas.clear();
      pairs[pair_index].insert_trailing_comma = false;
    }
  }
}

/// Families whose width fit is measured at build time (see
/// `Formatter::emit_measured_pair`): comma-list/tuple parents gated
/// one by one, single-statement blocks (several statements always
/// break), arms, and op lists. Attributes are excluded (see the
/// gate comment in `finish_pairs`).
fn is_measured_family(
  category: PairCategory,
  parent: Option<TogiSyntaxKind>,
  stmts: usize,
) -> bool {
  (matches!(category, PairCategory::CommaList | PairCategory::TupleList)
    && matches!(
      parent,
      Some(
        TogiSyntaxKind::TOGI_PARAMETERS
          | TogiSyntaxKind::TOGI_ARRAY_EXPRESSION
          | TogiSyntaxKind::TOGI_ARRAY_PATTERN
          | TogiSyntaxKind::TOGI_RECORD_EXPRESSION
          | TogiSyntaxKind::TOGI_RECORD_PATTERN
          | TogiSyntaxKind::TOGI_RECORD_TYPE
          | TogiSyntaxKind::TOGI_STRUCT_FIELDS
          | TogiSyntaxKind::TOGI_VARIANT_FIELDS
          | TogiSyntaxKind::TOGI_VARIANT_PATTERN_ARGUMENTS
          | TogiSyntaxKind::TOGI_TUPLE_EXPRESSION
          | TogiSyntaxKind::TOGI_TUPLE_PATTERN
          | TogiSyntaxKind::TOGI_TUPLE_TYPE
          | TogiSyntaxKind::TOGI_NAMED_IMPORTS
          | TogiSyntaxKind::TOGI_EXPORT_NAMED_DECLARATION
          | TogiSyntaxKind::TOGI_FUNCTION_TYPE_PARAMETERS
          | TogiSyntaxKind::TOGI_ENUM_DECLARATION
      )
    ))
    || (category == PairCategory::Block && stmts <= 1)
    || category == PairCategory::Arms
    || category == PairCategory::OpList
}
