use std::collections::{BTreeMap, BTreeSet};

use togi_db::{Db, Package, SourceFile};
use togi_hir::{ItemId, ModuleItemTree};
use togi_types::{BodyTypes, DeclKey};

mod ctx;
mod decls;
mod effects;
mod render;
mod tags;
mod types;
mod util;

/// Emits one module's `.d.ts` text, or `None` while the module has any
/// error diagnostic (the same gate as JavaScript emission).
#[must_use]
pub fn emit_dts(db: &dyn Db, package: Package, file: SourceFile) -> Option<String> {
  if togi_types::module_diagnostics(db, package, file)
    .iter()
    .any(|diagnostic| !diagnostic.is_warning())
  {
    return None;
  }
  let tree = togi_hir::module_item_tree(db, file);
  let mut ctx = Ctx::new(db, package, file, &tree);
  Some(ctx.render())
}

/// Per-emission shared state: the module being rendered and the
/// cross-module name mapping (declaration -> TypeScript name).
struct Ctx<'a> {
  db: &'a dyn Db,
  package: Package,
  file: SourceFile,
  module: String,
  tree: &'a ModuleItemTree,
  /// Foreign declaration -> the name this file imports it under.
  imports: BTreeMap<DeclKey, String>,
  /// `export { local as exported }` specifiers of this module.
  listed: BTreeMap<String, String>,
  /// Exported names a declaration item already covers.
  emitted: BTreeSet<String>,
  /// Inferred bodies, computed on demand.
  bodies: BTreeMap<ItemId, BodyTypes>,
}
