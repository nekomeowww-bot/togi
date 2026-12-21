use super::{
  BTreeMap,
  BTreeSet,
  Body,
  Db,
  Diagnostic,
  Expr,
  HandlerClause,
  Item,
  MISSING_EXPORT_CODE,
  Package,
  PatternId,
  SourceFile,
  Statement,
  TextRange,
  UNRESOLVED_NAME_CODE,
  derive_codec_diagnostics,
  infer_body,
  infer_body_diagnostics,
  pattern_names,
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
  diagnostics.extend(entry_boundary_diagnostics(db, package, file, &tree));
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
  sort_diagnostics(&mut diagnostics);
  diagnostics
}

/// ADR-0031 entry-module boundary for bare specifiers: when a bare
/// import resolves (through the named package's `package.json`
/// `exports`, or the importing package's own name) to a togi source
/// entry module, only that entry's expanded exports — its own
/// exports plus what its re-exports bring in — are public; importing
/// any other name (e.g. one defined in a non-entry sibling module
/// and not re-exported) is `togi/missing-export`. Built `.js`/`.d.ts`
/// entries and unmatched subpaths stay with their existing checks
/// (shadow type checking and `togi_hir`'s `exports` boundary).
/// A namespace import of such an entry is checked at its member
/// accesses instead: `aa.secret()` names entry export `secret`
/// exactly like a named import would, so a member the entry does
/// not export (ADR-0031's expanded set) is `togi/missing-export`
/// at the access. Namespace imports of external JS deps resolve
/// to no source entry (`None` above) and stay unchecked here.
/// Relative intra-package imports are unaffected:
/// an exported item is visible to every module of its package
/// (ADR-0031's first half).
fn entry_boundary_diagnostics(
  db: &dyn Db,
  package: Package,
  file: SourceFile,
  tree: &togi_hir::ModuleItemTree,
) -> Vec<Diagnostic> {
  let mut cache: BTreeMap<String, Option<BTreeSet<String>>> = BTreeMap::new();
  let mut diagnostics = Vec::new();
  // Namespace aliases backed by a source entry: (local, source, exports).
  let mut namespaces: Vec<(String, String, BTreeSet<String>)> = Vec::new();
  let with = togi_hir::module_item_tree_with_source_map(db, file);
  for item in &tree.items {
    let Item::Import(item) = item else {
      continue;
    };
    let Some(source) = item.source.as_deref() else {
      continue;
    };
    if crate::pkg_interface::split_bare(source).is_none() {
      continue;
    }
    let exports = cache
      .entry(source.to_owned())
      .or_insert_with(|| crate::pkg_interface::bare_source_entry_exports(db, package, source));
    let Some(exports) = exports else {
      continue;
    };
    let item_map = with.source_map.item(item.id);
    for (binding, range) in item.bindings.iter().zip(&item_map.imports) {
      if binding.kind == togi_hir::ImportBindingKind::Namespace {
        namespaces.push((binding.local.clone(), source.to_owned(), exports.clone()));
        continue;
      }
      if binding.imported == "*" || exports.contains(&binding.imported) {
        continue;
      }
      let message = if binding.imported == "default" {
        format!(
          "module `{source}` does not export a default value (only the exports of the \
           entry module named by its package.json `exports` are public)"
        )
      } else {
        format!(
          "module `{source}` does not export `{}` (only the exports of the entry module \
           named by its package.json `exports` are public)",
          binding.imported
        )
      };
      diagnostics.push(Diagnostic::new(MISSING_EXPORT_CODE, message, *range));
    }
  }
  // Namespace members: `aa.secret` / `aa::secret` names entry export
  // `secret`. A local or module-level binding of the same name shadows
  // the import (as in `lookup`), so a body binding the alias anywhere
  // is skipped for that body rather than risk a false positive.
  if !namespaces.is_empty() {
    for item in &tree.items {
      let item_id = match item {
        Item::Function(item) => item.id,
        Item::TopLevel(item) => item.id,
        Item::ExportDefault(item) => item.id,
        _ => continue,
      };
      let with_body = togi_hir::function_body_with_source_map(db, file, item_id);
      let body = &with_body.body;
      let bound = body_bound_names(body);
      for (local, source, exports) in &namespaces {
        if bound.contains(local) || module_level_binds(db, file, tree, local) {
          continue;
        }
        for (index, expr) in body.exprs.iter().enumerate() {
          let Some(member) = namespace_member(body, expr, local) else {
            continue;
          };
          if exports.contains(member) {
            continue;
          }
          let Some(range) = with_body.source_map.expr_ranges.get(index) else {
            continue;
          };
          let message = format!(
            "module `{source}` does not export `{member}` (only the exports of the \
             entry module named by its package.json `exports` are public)"
          );
          diagnostics.push(Diagnostic::new(MISSING_EXPORT_CODE, message, *range));
        }
      }
    }
  }
  diagnostics
}

/// The first member a namespace-rooted access names: `local.member`
/// (the innermost `Member` on a plain `local` name, so a deeper chain
/// reports once) or `local::member…` (a `Path`).
fn namespace_member<'a>(body: &Body, expr: &'a Expr, local: &str) -> Option<&'a str> {
  match expr {
    Expr::Member { object, name } => {
      if matches!(body.exprs.get(object.index()), Some(Expr::Name(root)) if root == local) {
        Some(name)
      } else {
        None
      }
    },
    Expr::Path(segments) if segments.len() >= 2 && segments[0] == local => Some(&segments[1]),
    _ => None,
  }
}

/// Every name `body` binds anywhere (parameters, patterns, closure and
/// handler parameters): a deliberately coarse shadowing test for the
/// namespace scan above.
fn body_bound_names(body: &Body) -> BTreeSet<String> {
  let mut out = BTreeSet::new();
  let add_param = |param: &togi_hir::Param, out: &mut BTreeSet<String>| {
    out.insert(param.name.clone());
    if let Some(pattern) = param.pattern {
      out.extend(pattern_names(body, pattern));
    }
  };
  for param in &body.params {
    add_param(param, &mut out);
  }
  for index in 0 .. body.patterns.len() {
    if let Ok(index) = u32::try_from(index) {
      out.extend(pattern_names(body, PatternId(index)));
    }
  }
  for expr in &body.exprs {
    match expr {
      Expr::Closure { params, .. } =>
        for param in params {
          add_param(param, &mut out);
        },
      Expr::Handle { clauses, .. } =>
        for clause in clauses {
          if let HandlerClause::Operation { params, .. } = clause {
            for param in params {
              add_param(param, &mut out);
            }
          }
        },
      _ => {},
    }
  }
  out
}

/// Whether a module-level `fn`/`let` of this module binds `name`,
/// shadowing any import of the same name (mirrors `lookup`).
fn module_level_binds(
  db: &dyn Db,
  file: SourceFile,
  tree: &togi_hir::ModuleItemTree,
  name: &str,
) -> bool {
  for item in &tree.items {
    match item {
      Item::Function(fn_item) if !fn_item.is_method() && fn_item.name == name => {
        return true;
      },
      Item::TopLevel(top) => {
        let body = togi_hir::function_body(db, file, top.id);
        let binds = body.statements.iter().any(|statement| {
          matches!(statement, Statement::Let { pattern, .. }
            if pattern_names(&body, *pattern).iter().any(|bound| bound == name))
        });
        if binds {
          return true;
        }
      },
      _ => {},
    }
  }
  false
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
  sort_diagnostics(&mut diagnostics);
  dedup_diagnostics(&mut diagnostics);
  diagnostics
}

/// Sorts diagnostics deterministically by range, code, message, severity, and
/// attached metadata counts.
fn sort_diagnostics(diagnostics: &mut [Diagnostic]) {
  diagnostics.sort_by(|a, b| {
    let (a_start, a_end) = a.range().map_or((0, 0), |range| {
      (u32::from(range.start()), u32::from(range.end()))
    });
    let (b_start, b_end) = b.range().map_or((0, 0), |range| {
      (u32::from(range.start()), u32::from(range.end()))
    });
    a_start
      .cmp(&b_start)
      .then_with(|| a_end.cmp(&b_end))
      .then_with(|| a.code().cmp(b.code()))
      .then_with(|| a.message().cmp(b.message()))
      .then_with(|| a.is_warning().cmp(&b.is_warning()))
      .then_with(|| a.related().len().cmp(&b.related().len()))
      .then_with(|| a.fixes().len().cmp(&b.fixes().len()))
  });
}

/// Drops adjacent identical diagnostics (full [`Diagnostic`] equality), keeping
/// the first of each run so sorted order is preserved.
fn dedup_diagnostics(diagnostics: &mut Vec<Diagnostic>) {
  diagnostics.dedup();
}

#[cfg(test)]
mod tests {
  use togi_syntax::{TextRange, TextSize};

  use super::{Diagnostic, dedup_diagnostics, sort_diagnostics};

  fn diagnostic(code: &'static str, message: &'static str, start: u32, end: u32) -> Diagnostic {
    Diagnostic::new(
      code,
      message,
      TextRange::new(TextSize::from(start), TextSize::from(end)),
    )
  }

  #[test]
  fn sorts_ties_deterministically_and_dedups_identical() {
    let mut diagnostics = vec![
      diagnostic("togi/b", "second at range", 2, 5),
      diagnostic("togi/a", "same range later code", 2, 5),
      diagnostic("togi/a", "shorter range", 2, 3),
      diagnostic("togi/z", "later start", 7, 9),
      diagnostic("togi/a", "same range later code", 2, 5),
      diagnostic("togi/a", "earlier message", 2, 5),
    ];
    sort_diagnostics(&mut diagnostics);
    dedup_diagnostics(&mut diagnostics);
    let got: Vec<(&str, &str, u32, u32)> = diagnostics
      .iter()
      .map(|diagnostic| {
        let range = diagnostic.range().expect("test diagnostics carry ranges");
        (
          diagnostic.code(),
          diagnostic.message(),
          u32::from(range.start()),
          u32::from(range.end()),
        )
      })
      .collect();
    assert_eq!(got, vec![
      ("togi/a", "shorter range", 2, 3),
      ("togi/a", "earlier message", 2, 5),
      ("togi/a", "same range later code", 2, 5),
      ("togi/b", "second at range", 2, 5),
      ("togi/z", "later start", 7, 9),
    ]);
  }

  #[test]
  fn dedup_preserves_diagnostics_with_distinct_metadata() {
    let range = TextRange::new(TextSize::from(0), TextSize::from(4));
    let mut diagnostics = vec![
      Diagnostic::new("togi/a", "same message", range),
      Diagnostic::warning("togi/a", "same message", range),
    ];
    sort_diagnostics(&mut diagnostics);
    dedup_diagnostics(&mut diagnostics);
    assert_eq!(diagnostics.len(), 2);
  }
}
