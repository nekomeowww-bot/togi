use super::{
  BodyTypes,
  Checker,
  Db,
  EffectRow,
  ItemId,
  Package,
  SourceFile,
  Type,
  call_graph_sccs,
  compute_scc_rows,
  item_signature,
};

/// Infers one item's body. See the module docs for this round's scope.
///
/// Cycle recovery is a safety net, not the mechanism: the call-graph
/// SCC ([`call_graph_sccs`]) already refuses to propagate inferred
/// returns through recursive cycles, but a reference shape the scoped
/// walker and the checker disagree on (arbitrary mutated input) must
/// degrade to an empty body instead of panicking — the robustness
/// property test feeds exactly such inputs through emission.
#[salsa::tracked(
  returns(clone),
  cycle_fn = infer_body_cycle_fn,
  cycle_initial = infer_body_cycle_initial
)]
pub fn infer_body(db: &dyn Db, package: Package, file: SourceFile, item: ItemId) -> BodyTypes {
  let body = togi_hir::function_body(db, file, item);
  let mut checker = Checker::new(db, package, file, item, &body);
  checker.run()
}

/// The provisional body types while a query cycle through this item is
/// being resolved: empty (no types, no issues) until the cycle head
/// computes a real value.
fn infer_body_cycle_initial(
  _db: &dyn Db,
  _id: salsa::Id,
  _last: Option<&BodyTypes>,
  _package: Package,
  _file: SourceFile,
  _item: ItemId,
) -> BodyTypes {
  BodyTypes::default()
}

/// Accepts the value computed under the provisional cycle input; the
/// iteration converges as soon as it stops changing.
fn infer_body_cycle_fn(
  _db: &dyn Db,
  _cycle: &salsa::Cycle,
  _last: &BodyTypes,
  value: BodyTypes,
  _package: Package,
  _file: SourceFile,
  _item: ItemId,
) -> BodyTypes {
  value
}

/// The return type another body should see for `item`: its annotation
/// when written, else (when the item is not in a cyclic component of
/// the module's call graph) its inferred return type. `None` when the
/// type is undiscoverable here — a member of a recursive cycle without
/// an annotation (the body itself reports `togi/recursive-inference`),
/// or a non-function item. Callers instantiate generic parameters and
/// fall back to a fresh variable for `None`, so a cyclic call graph
/// never forms a salsa query cycle through this query.
#[salsa::tracked(
  returns(clone),
  cycle_fn = fn_return_type_cycle_fn,
  cycle_initial = fn_return_type_cycle_initial
)]
pub fn fn_return_type(
  db: &dyn Db,
  package: Package,
  file: SourceFile,
  item: ItemId,
) -> Option<Type> {
  let signature = item_signature(db, package, file, item);
  if signature.name.is_empty() {
    return None;
  }
  if let Some(return_type) = &signature.return_type {
    return Some(return_type.clone());
  }
  let index = u32::try_from(item.index()).unwrap_or(u32::MAX);
  let cyclic = call_graph_sccs(db, package, file)
    .iter()
    .any(|(item_index, _, cyclic)| *item_index == index && *cyclic);
  if cyclic {
    return None;
  }
  infer_body(db, package, file, item).return_type
}

/// While a query cycle through this function is being resolved, no
/// return type is discoverable yet (same safety net as
/// [`infer_body_cycle_initial`]).
#[allow(
  clippy::option_option,
  reason = "salsa's cycle_initial signature is fixed"
)]
fn fn_return_type_cycle_initial(
  _db: &dyn Db,
  _id: salsa::Id,
  _last: Option<&Option<Type>>,
  _package: Package,
  _file: SourceFile,
  _item: ItemId,
) -> Option<Type> {
  None
}

/// Accepts the computed return type once the cycle converges.
#[allow(clippy::ref_option, reason = "salsa's cycle_fn signature is fixed")]
fn fn_return_type_cycle_fn(
  _db: &dyn Db,
  _cycle: &salsa::Cycle,
  _last: &Option<Type>,
  value: Option<Type>,
  _package: Package,
  _file: SourceFile,
  _item: ItemId,
) -> Option<Type> {
  value
}

/// The effect row another body should see for `item`: its declared
/// row when written, else its inferred performed row (pruned to
/// concrete effects and declared effect parameters). A recursive
/// group shares one row: a cyclic component's row is the union of its
/// members' performed rows, computed SCC-wise by
/// [`compute_scc_rows`] without a query cycle through `infer_body`.
#[salsa::tracked(
  returns(clone),
  cycle_fn = fn_effect_row_cycle_fn,
  cycle_initial = fn_effect_row_cycle_initial
)]
pub fn fn_effect_row(db: &dyn Db, package: Package, file: SourceFile, item: ItemId) -> EffectRow {
  let signature = item_signature(db, package, file, item);
  if signature.name.is_empty() {
    return EffectRow::empty();
  }
  if let Some(row) = &signature.effects {
    return row.clone();
  }
  let index = u32::try_from(item.index()).unwrap_or(u32::MAX);
  let sccs = call_graph_sccs(db, package, file);
  if let Some((component, true)) = sccs
    .iter()
    .find(|(item_index, _, _)| *item_index == index)
    .map(|(_, component, cyclic)| (*component, *cyclic))
  {
    let members: Vec<ItemId> = sccs
      .iter()
      .filter(|(_, member_component, _)| *member_component == component)
      .map(|(item_index, _, _)| ItemId(*item_index))
      .collect();
    return compute_scc_rows(db, package, file, &members)
      .get(&item)
      .cloned()
      .unwrap_or_default();
  }
  infer_body(db, package, file, item)
    .effect_row
    .unwrap_or_default()
}

/// While a query cycle through this function is being resolved, its
/// row is provisionally pure (see [`fn_effect_row_cycle_fn`]).
fn fn_effect_row_cycle_initial(
  _db: &dyn Db,
  _id: salsa::Id,
  _last: Option<&EffectRow>,
  _package: Package,
  _file: SourceFile,
  _item: ItemId,
) -> EffectRow {
  EffectRow::empty()
}

/// Accepts the computed row once the cycle converges.
#[allow(clippy::ref_option, reason = "salsa's cycle_fn signature is fixed")]
fn fn_effect_row_cycle_fn(
  _db: &dyn Db,
  _cycle: &salsa::Cycle,
  _last: &EffectRow,
  value: EffectRow,
  _package: Package,
  _file: SourceFile,
  _item: ItemId,
) -> EffectRow {
  value
}
