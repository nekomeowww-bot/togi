//! The one pattern-selector algebra (U2): computing the
//! source-slot selectors reaching each name a pattern binds, and
//! applying a selector to a transferred value.
//!
//! The selector computation is generic over the slot type: the
//! checker's taint analysis uses [`TaintSlot`] (`Field`/`Index`),
//! the module namespace-origin analysis uses `Option<String>`
//! (`Some(field)` per field step, `None` per index step — that
//! analysis only distinguishes field-from-index steps, and its
//! apply step reads only the first step, so carrying whole
//! [`TaintSlot`]s there would add nothing).

use std::collections::{BTreeMap, BTreeSet};

use togi_hir::{ArrayPatternElement, Body, Pattern, PatternId};

use super::TaintSlot;

/// One step of a pattern selector: a record-field step or an
/// indexed-element step.
pub(super) trait SelectorSlot: Clone {
  /// The field step named `name`.
  fn field(name: String) -> Self;

  /// The indexed-element step.
  fn index() -> Self;
}

impl SelectorSlot for TaintSlot {
  fn field(name: String) -> Self {
    Self::Field(name)
  }

  fn index() -> Self {
    Self::Index
  }
}

impl SelectorSlot for Option<String> {
  fn field(name: String) -> Self {
    Some(name)
  }

  fn index() -> Self {
    None
  }
}

/// Every name `pattern` binds in `body`, with the source-slot
/// selectors reaching it (record field names / index for array,
/// tuple and positional elements, outermost first). Renamed binds
/// (`{ g: f2 }`) carry the field's selector, so taint recorded
/// under the field name reaches `f2`. A name bound by several
/// alternatives of an or-pattern carries every alternative's
/// selector: at runtime exactly one alternative matches, so
/// may-analysis consumers (taint, alias) take the union over
/// the list and must-analysis consumers (genuineness) the
/// intersection — never one arbitrary alternative's selector.
/// `is_skipped` drops a bind the caller resolves otherwise (the
/// checker passes its bare-constructor test; the syntactic walks
/// pass a constant `false`).
#[allow(clippy::too_many_lines, reason = "one arm per pattern kind")]
pub(super) fn pattern_bind_selectors<S: SelectorSlot>(
  body: &Body,
  pattern: PatternId,
  is_skipped: &dyn Fn(PatternId, &Pattern) -> bool,
) -> Vec<(String, Vec<Vec<S>>)> {
  fn walk<S: SelectorSlot>(
    body: &Body,
    pattern: PatternId,
    selector: &mut Vec<S>,
    out: &mut Vec<(String, Vec<Vec<S>>)>,
    depth: usize,
    is_skipped: &dyn Fn(PatternId, &Pattern) -> bool,
  ) {
    if depth > 64 {
      return;
    }
    let Some(pat) = body.patterns.get(pattern.index()).cloned() else {
      return;
    };
    if is_skipped(pattern, &pat) {
      return;
    }
    match pat {
      Pattern::Bind { name, .. } | Pattern::Identifier { name, .. } => {
        out.push((name, vec![selector.clone()]));
      },
      Pattern::Tuple(subs) =>
        for sub in subs {
          selector.push(S::index());
          walk(body, sub, selector, out, depth + 1, is_skipped);
          selector.pop();
        },
      Pattern::Or(subs) => {
        // Collect each alternative separately, then give every
        // occurrence of a name bound by more than one
        // alternative the union of all those alternatives'
        // selectors for that name.
        let mut collected: Vec<(String, Vec<Vec<S>>, usize)> = Vec::new();
        for (sub_index, sub) in subs.iter().enumerate() {
          let mut sub_out = Vec::new();
          walk(body, *sub, selector, &mut sub_out, depth + 1, is_skipped);
          collected.extend(
            sub_out
              .into_iter()
              .map(|(name, selectors)| (name, selectors, sub_index)),
          );
        }
        let mut by_name: BTreeMap<String, (BTreeSet<usize>, Vec<Vec<S>>)> = BTreeMap::new();
        for (name, selectors, sub_index) in &collected {
          let (seen, union) = by_name.entry(name.clone()).or_default();
          seen.insert(*sub_index);
          union.extend(selectors.iter().cloned());
        }
        for (name, selectors, _) in &mut collected {
          if let Some((seen, union)) = by_name.get(name)
            && seen.len() > 1
          {
            selectors.clone_from(union);
          }
        }
        out.extend(
          collected
            .into_iter()
            .map(|(name, selectors, _)| (name, selectors)),
        );
      },
      Pattern::Array(elems) =>
        for elem in elems {
          match elem {
            ArrayPatternElement::Pattern(sub) | ArrayPatternElement::Rest(Some(sub)) => {
              selector.push(S::index());
              walk(body, sub, selector, out, depth + 1, is_skipped);
              selector.pop();
            },
            ArrayPatternElement::Rest(None) => {},
          }
        },
      Pattern::Record { fields, .. } =>
        for field in fields {
          selector.push(S::field(field.key.clone()));
          walk(body, field.pattern, selector, out, depth + 1, is_skipped);
          selector.pop();
        },
      Pattern::PathVariant { fields, .. } =>
        for field in fields {
          let bind_name = match body.patterns.get(field.pattern.index()) {
            Some(Pattern::Bind { name, .. } | Pattern::Identifier { name, .. }) =>
              Some(name.clone()),
            _ => None,
          };
          let slot = field
            .name
            .clone()
            .map_or_else(|| bind_name.map_or_else(S::index, S::field), S::field);
          selector.push(slot);
          walk(body, field.pattern, selector, out, depth + 1, is_skipped);
          selector.pop();
        },
      Pattern::Range { start, end, .. } => {
        walk(body, start, selector, out, depth + 1, is_skipped);
        walk(body, end, selector, out, depth + 1, is_skipped);
      },
      Pattern::Wildcard | Pattern::Rest | Pattern::Literal(_) | Pattern::Unsupported { .. } => {},
    }
  }
  let mut out = Vec::new();
  walk(body, pattern, &mut Vec::new(), &mut out, 0, is_skipped);
  out
}

/// A value a pattern selector can be applied to, one step at a
/// time. The step semantics genuinely differ per value kind and
/// live in each type's impl: a dep provenance chains every field
/// step and rejects an index step; a namespace origin names only
/// its first step (deeper steps derive from that member);
/// an entry-reach query matches when any step reaches the entry.
pub(super) trait SelectorValue<S>: Sized {
  /// Whether only the first selector step applies.
  const FIRST_STEP_ONLY: bool;

  /// Applies one selector step to `self`.
  fn selector_step(self, step: &S) -> Option<Self>;
}

/// Applies `selector` to `value` step by step (only the first
/// step when [`SelectorValue::FIRST_STEP_ONLY`]); a step that
/// cannot apply yields `None`.
pub(super) fn apply_selector<S, V: SelectorValue<S>>(value: V, selector: &[S]) -> Option<V> {
  let steps = if V::FIRST_STEP_ONLY {
    &selector[.. selector.len().min(1)]
  } else {
    selector
  };
  let mut current = value;
  for step in steps {
    current = current.selector_step(step)?;
  }
  Some(current)
}
