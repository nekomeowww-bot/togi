use super::{
  Db,
  Diagnostic,
  Expr,
  HandlerClause,
  Item,
  Package,
  SourceFile,
  TextRange,
  UNRESOLVED_NAME_CODE,
  derive_codec_diagnostics,
  infer_body,
  infer_body_diagnostics,
  signature_diagnostics,
};

/// Every type diagnostic of a module (signatures and bodies), in source
/// order.
#[salsa::tracked(returns(clone), no_eq)]
pub fn module_type_diagnostics(db: &dyn Db, package: Package, file: SourceFile) -> Vec<Diagnostic> {
  let tree = togi_hir::module_item_tree(db, file);
  let mut diagnostics = Vec::new();
  for item in &tree.items {
    diagnostics.extend(signature_diagnostics(db, package, file, item.id()));
    diagnostics.extend(infer_body_diagnostics(db, package, file, item.id()));
  }
  diagnostics.extend(derive_codec_diagnostics(db, package, file, &tree));
  // Cascade reduction, as in `togi_hir::module_diagnostics`: a type
  // diagnostic inside an item whose parse failed repeats the syntax
  // error in other words — suppress it (the syntax diagnostic stands).
  let parsed = togi_db::parse(db, file);
  if !parsed.diagnostics().is_empty() {
    let with = togi_hir::module_item_tree_with_source_map(db, file);
    let syntax_ranges: Vec<TextRange> = parsed
      .diagnostics()
      .iter()
      .filter_map(Diagnostic::range)
      .collect();
    let overlaps = |a: TextRange, b: TextRange| a.start() <= b.end() && b.start() <= a.end();
    let suppressed: Vec<TextRange> = with
      .source_map
      .items
      .iter()
      .map(|item| item.range)
      .filter(|range| syntax_ranges.iter().any(|syntax| overlaps(*range, *syntax)))
      .collect();
    if !suppressed.is_empty() {
      diagnostics.retain(|diagnostic| {
        diagnostic.range().is_none_or(|range| {
          !suppressed
            .iter()
            .any(|suppressed| overlaps(range, *suppressed))
        })
      });
    }
  }
  diagnostics.sort_by_key(|diagnostic| {
    diagnostic
      .range()
      .map_or(0, |range| u32::from(range.start()))
  });
  diagnostics
}

/// Every diagnostic of a module, from every stage, in source order:
/// `togi_hir::module_diagnostics` (syntax, lowering, name resolution)
/// plus this crate's type diagnostics. This is the gate emission checks
/// (`emit_js` refuses while it is non-empty).
#[salsa::tracked(returns(clone), no_eq)]
pub fn module_diagnostics(db: &dyn Db, package: Package, file: SourceFile) -> Vec<Diagnostic> {
  let mut diagnostics = togi_hir::module_diagnostics(db, package, file);
  diagnostics.extend(module_type_diagnostics(db, package, file));
  // The built-in `decode::<T>(…)` is bound by inference, not by name
  // resolution, so resolution's `unknown name decode` stands next to
  // the (valid) call: drop that one diagnostic where a recorded
  // decode call's callee range covers it.
  let mut decode_ranges: Vec<TextRange> = Vec::new();
  // Likewise `resume` in a `ctl` clause body (ADR-0016): bound by
  // inference, not by name resolution, so resolution's `unknown name
  // resume` stands next to the valid call; drop it where a recorded
  // `ctl` clause body's range covers it.
  let mut resume_ranges: Vec<TextRange> = Vec::new();
  let tree = togi_hir::module_item_tree(db, file);
  for item in &tree.items {
    let item_id = match item {
      Item::Function(item) => item.id,
      Item::TopLevel(item) => item.id,
      Item::ExportDefault(item) => item.id,
      _ => continue,
    };
    let types = infer_body(db, package, file, item_id);
    if types.decode_calls.is_empty() && types.ctl_handle_effects.is_empty() {
      continue;
    }
    let with = togi_hir::function_body_with_source_map(db, file, item_id);
    for (call_id, _) in &types.decode_calls {
      let Some(Expr::Call { callee, .. }) = with.body.exprs.get(call_id.index()) else {
        continue;
      };
      if let Some(range) = with.source_map.expr_ranges.get(callee.index()) {
        decode_ranges.push(*range);
      }
    }
    for (handle_id, ctl_pairs) in &types.ctl_handle_effects {
      let Some(Expr::Handle { clauses, .. }) = with.body.exprs.get(handle_id.index()) else {
        continue;
      };
      for clause in clauses {
        let HandlerClause::Operation {
          name,
          body: clause_body,
          ..
        } = clause
        else {
          continue;
        };
        if ctl_pairs.iter().any(|(_, op)| op == name)
          && let Some(range) = with.source_map.expr_ranges.get(clause_body.index())
        {
          resume_ranges.push(*range);
        }
      }
    }
  }
  if !decode_ranges.is_empty() {
    diagnostics.retain(|diagnostic| {
      !(diagnostic.code() == UNRESOLVED_NAME_CODE
        && diagnostic.message().contains("`decode`")
        && diagnostic.range().is_some_and(|range| {
          decode_ranges
            .iter()
            .any(|decode| (decode.start() .. decode.end()).contains(&range.start()))
        }))
    });
  }
  if !resume_ranges.is_empty() {
    diagnostics.retain(|diagnostic| {
      !(diagnostic.code() == UNRESOLVED_NAME_CODE
        && diagnostic.message().contains("`resume`")
        && diagnostic.range().is_some_and(|range| {
          resume_ranges
            .iter()
            .any(|clause| (clause.start() .. clause.end()).contains(&range.start()))
        }))
    });
  }
  diagnostics.sort_by_key(|diagnostic| {
    diagnostic
      .range()
      .map_or(0, |range| u32::from(range.start()))
  });
  diagnostics
}
