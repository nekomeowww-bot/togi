use super::emit::emit_proof_obligation;
use crate::ir::{VExpr, VFunction};

/// One emitted SMT-LIB 2 file: its clause identity plus its contents.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SmtObligation {
  /// `"requires"` or `"ensures"`.
  pub kind: String,
  /// The clause label, when written.
  pub name: Option<String>,
  /// Index among clauses of the same kind (for unnamed clauses).
  pub index: usize,
  /// The clause expression that was negated.
  pub clause_expr: VExpr,
  /// The full `.smt2` script.
  pub content: String,
}

/// Every ensures / return-refinement obligation of `function` that
/// lowered, as SMT-LIB 2 scripts.
#[must_use]
pub fn emit_obligations(function: &VFunction) -> Vec<SmtObligation> {
  let mut out = Vec::new();
  for (index, clause) in function.ensures.iter().enumerate() {
    let Some(expr) = &clause.expr else { continue };
    let Some(content) = emit_proof_obligation(function, expr) else {
      continue;
    };
    out.push(SmtObligation {
      kind: clause.kind.clone(),
      name: clause.name.clone(),
      index,
      clause_expr: expr.clone(),
      content,
    });
  }
  let mut return_index = function.ensures.len();
  for guard in &function.refinements {
    if !guard.is_return {
      continue;
    }
    let Some(expr) = &guard.expr else { continue };
    let Some(content) = emit_proof_obligation(function, expr) else {
      continue;
    };
    out.push(SmtObligation {
      kind: "ensures".to_owned(),
      name: Some("return".to_owned()),
      index: return_index,
      clause_expr: expr.clone(),
      content,
    });
    return_index += 1;
  }
  out
}

/// The clause label used in file names and goal names: the written
/// name when present, else `<kind>_<index>`.
#[must_use]
pub fn clause_label(kind: &str, name: Option<&str>, index: usize) -> String {
  name.map_or_else(|| format!("{kind}_{index}"), ToOwned::to_owned)
}

/// Sanitizes a path component for an emitted file name.
#[must_use]
pub fn sanitize_file_component(text: &str) -> String {
  let cleaned: String = text
    .chars()
    .map(|c| {
      if c.is_alphanumeric() || c == '.' || c == '_' || c == '-' {
        c
      } else {
        '_'
      }
    })
    .collect();
  let cleaned = cleaned.trim_matches(['_', '.', '/']).to_owned();
  if cleaned.is_empty() {
    "_".to_owned()
  } else {
    cleaned
  }
}

/// The file name for one obligation: `<file>.<fn>.<clause>.smt2`.
#[must_use]
pub fn obligation_filename(
  file: &str,
  function: &str,
  kind: &str,
  name: Option<&str>,
  index: usize,
) -> String {
  format!(
    "{}.{}.{}.smt2",
    sanitize_file_component(&file.replace('/', ".")),
    sanitize_file_component(&function.replace("::", ".")),
    sanitize_file_component(&clause_label(kind, name, index)),
  )
}

/// Pairs a clause helper used by tests/callers: the clause expression
/// of an ensures clause by index, if it lowered.
#[must_use]
pub fn ensures_expr(function: &VFunction, index: usize) -> Option<&VExpr> {
  function
    .ensures
    .get(index)
    .and_then(|clause| clause.expr.as_ref())
}
