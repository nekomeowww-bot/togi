//! JavaScript code generation: HIR → oxc AST → printed JS with a source map.
//!
//! The `emit_js` query is the only emission path. It refuses to emit while
//! the module has any diagnostic (syntax errors included), so an
//! `Unsupported` HIR node can never reach output: unsupported constructs are
//! errors, not wrong code. Output contains no helper functions (ADR-0014)
//! except the shared `ctl` trampoline helper(s), emitted once per module
//! that uses `ctl` handles, and no host paths (ADR-0033): the source map names the package-relative
//! `.tg` path from the `SourceFile` input. All CST spans come from the HIR
//! source maps, never from the position-free HIR itself.
//!
//! Three codegen concerns shape this file:
//!
//! * **Flattening.** `if`/blocks/`unsafe` in value position cannot be a
//!   JavaScript expression, so they are flattened into statements assigning
//!   a fresh temporary (`let _t0; if (c) { _t0 = a } …`), threaded through
//!   a statement sink. A two-branch `if` whose parts are pure expressions
//!   becomes `?:` instead. `.try`/`?` there write their result straight
//!   to the caller's temporary instead of chaining through their own,
//!   and a branch that is a single `if` prints as `else if`. Temporaries
//!   are `_t0`, `_t1`, …, skipping every name the user wrote anywhere
//!   in the module.
//! * **Renaming.** JavaScript forbids redeclaring a `let` in one scope, but
//!   togi `let` shadows (`let x = 1` then `let x = x + 1`). Codegen tracks
//!   scopes mirroring the JS blocks it emits and renames later same-scope
//!   bindings deterministically (`x`, then `x$1`, …), rewriting every
//!   reference through the scope stack.
//! * **Number spelling.** Numbers are oxc `NumericLiteral`s, and oxc's
//!   JavaScript printer prints the `f64`, not the source spelling
//!   (`1_000` → `1e3`, `0xFF` → `255`). The value is the same; keeping the
//!   spelling is not worth a non-literal AST node.
//! * **Async.** `.await` lowers to an oxc `AwaitExpression` evaluated in
//!   whatever statement sink is current, so an await inside `.try` stays
//!   inside the `try` block and catches the rejection (ADR-0013). A
//!   `fn` or closure whose own body (not nested closures) contains an
//!   await is emitted `async`; top-level awaits stay top-level.
//! * **Self-tail-calls.** A non-`async` top-level or local `fn` (methods
//!   included) with a tail-position self-call, simple identifier
//!   parameters the body never captures in a closure, and no `handle`
//!   or `.try` around the call is emitted as a `_tco: while (true)`
//!   loop: each tail self-call evaluates its arguments into
//!   temporaries, assigns them to the parameters, and `continue`s the
//!   labelled loop (user `break`/`continue` still target their own
//!   loops), so deep tail recursion cannot overflow the stack. Any
//!   other function emits exactly as before.
//! * **Effects.** `fn` operations emit by evidence passing (ADR-0007):
//!   a function whose row contains a handled (non-native) effect or an
//!   effect variable takes a trailing `$h` handlers parameter — an
//!   object keyed by effect name, each value an object of operation
//!   functions — performing `log(x)` emits `$h.Log.log(x)`, a call to
//!   an effectful callee passes the current `$h`, and `handle` builds
//!   `{ ...$h, Log: { log: (message) => … } }` in a block (clause
//!   bodies run with the outer evidence). Closures defined where
//!   evidence is in scope capture that variable lexically instead of
//!   taking a parameter, so a closure handed to JavaScript keeps its
//!   handlers (ADR-0016); closures defined with no evidence in scope
//!   take the parameter. No runtime helpers (ADR-0014). The intended
//!   `.d.ts` shape (emission is out of scope here): the trailing
//!   parameter declared as
//!   `handlers: { Log: { log(message: string): void } }`.

use std::{
  cell::RefCell,
  collections::{BTreeMap, BTreeSet},
  fmt::Write as _,
};

use oxc_allocator::{Allocator, GetAllocator};
use oxc_ast::{ast::Statement, builder::AstBuilder};
use togi_db::{Db, Diagnostic, Package, SourceFile};
use togi_hir::{self, Item};

mod analysis;
mod capture;
mod closures;
mod contracts;
mod derive;
mod effects;
mod emitter;
mod exports;
mod expr;
mod items;
mod loops;
mod patterns;
mod resolved;
mod scope;
mod stmt;
mod tco;
mod tsconfig;

use derive::{decode::decode_expr, derived::derived_functions};
use emitter::{
  Emitter,
  ctl_name_prefix,
  none_name_prefix,
  poly_temp_name,
  row_has_ctl_or_var,
  row_has_var,
  row_needs_evidence,
};
use expr::jsx::jsx_helper_name;
use items::print_program;
use scope::{collect_used_names, collect_user_names, final_module_scope, seed_module_scope};
use tsconfig::jsx_config_for_file;

/// The result of emitting one module.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct EmitOutput {
  /// The JavaScript source, or `None` when the module has diagnostics.
  pub code: Option<String>,
  /// The source map JSON, present exactly when `code` is.
  pub source_map: Option<String>,
  /// Whether the code preserves native JSX (`"jsx": "preserve"` and
  /// the module contains JSX), so outputs are written as `.jsx`.
  pub jsx_preserved: bool,
}

impl EmitOutput {
  /// The output file extension: `jsx` for preserved JSX, else `js`.
  #[must_use]
  pub const fn extension(&self) -> &'static str {
    if self.jsx_preserved { "jsx" } else { "js" }
  }
}

/// The `togi/unsupported` diagnostics for effect code codegen still
/// cannot emit: performing, valuing or handling a `ctl` operation
/// (ADR-0016). `fn` operations and `handle` emit by evidence passing
/// (ADR-0007, see the module docs), so they produce no diagnostics
/// here; emission refuses while any of these exist.
#[salsa::tracked(returns(clone), no_eq)]
pub fn effect_codegen_diagnostics(
  db: &dyn Db,
  package: Package,
  file: SourceFile,
) -> Vec<Diagnostic> {
  let tree = togi_hir::module_item_tree(db, file);
  let mut diagnostics = Vec::new();
  for item in &tree.items {
    if !matches!(
      item,
      Item::Function(_) | Item::TopLevel(_) | Item::ExportDefault(_)
    ) {
      continue;
    }
    let types = togi_types::infer_body(db, package, file, item.id());
    if types.effect_uses.is_empty() {
      continue;
    }
    let with = togi_hir::function_body_with_source_map(db, file, item.id());
    for (expr, message) in &types.effect_uses {
      let range = with
        .source_map
        .expr_ranges
        .get(expr.index())
        .copied()
        .unwrap_or_else(|| togi_syntax::TextRange::empty(togi_syntax::TextSize::from(0)));
      diagnostics.push(Diagnostic::unsupported(message.clone(), range));
    }
  }
  diagnostics
}

/// Emits a module's JavaScript (and source map) from its HIR.
///
/// Returns no code while `togi_types::module_diagnostics` contains an
/// error for the file (syntax, lifting, resolution and type
/// diagnostics; warnings such as unreachable arms do not stop it).
#[salsa::tracked(returns(clone))]
pub fn emit_js(db: &dyn Db, package: Package, file: SourceFile) -> EmitOutput {
  emit_js_inner(db, package, file, false)
}

/// Emits a module's JavaScript in test mode (ADR-0032): `#[test]`
/// functions are emitted as exported `$test_<name>` functions instead
/// of being omitted, so `togi test` can run them.
#[salsa::tracked(returns(clone))]
pub fn emit_js_test(db: &dyn Db, package: Package, file: SourceFile) -> EmitOutput {
  emit_js_inner(db, package, file, true)
}

#[allow(
  clippy::too_many_lines,
  reason = "the gate checks plus the per-item emission dispatch in one query"
)]
fn emit_js_inner(db: &dyn Db, package: Package, file: SourceFile, test_mode: bool) -> EmitOutput {
  if togi_types::module_diagnostics(db, package, file)
    .iter()
    .any(|diagnostic| !diagnostic.is_warning())
  {
    return EmitOutput::default();
  }
  if !effect_codegen_diagnostics(db, package, file).is_empty() {
    return EmitOutput::default();
  }
  let allocator = Allocator::default();
  let builder = AstBuilder::new(&allocator);
  let source_owned = file.text(db).to_owned();
  let source_text = builder.allocator().alloc_str(&source_owned);

  let tree = togi_hir::module_item_tree_with_source_map(db, file);
  let all_user_names = collect_user_names(db, file, &tree.tree);
  let final_module_scope = final_module_scope(db, package, file, &tree.tree, &all_user_names);
  let none_prefix = none_name_prefix(&all_user_names);
  let ctl_prefix = ctl_name_prefix(&all_user_names);
  let poly_temp = poly_temp_name(&all_user_names);
  let mut emitter = Emitter {
    builder,
    temp_counter: 0,
    scopes: vec![seed_module_scope(&tree.tree, &all_user_names)],
    jsx_helper: jsx_helper_name("_jsx", &all_user_names),
    jsxs_helper: jsx_helper_name("_jsxs", &all_user_names),
    fragment_helper: jsx_helper_name("_Fragment", &all_user_names),
    all_user_names,
    final_module_scope,
    package,
    from_path: file.path(db).to_owned(),
    used_names: collect_used_names(db, package, file, &tree.tree),
    expr_resolved: BTreeMap::new(),
    pattern_resolved: BTreeMap::new(),
    exhaustive_matches: BTreeSet::new(),
    propagates: BTreeMap::new(),
    intrinsic_calls: BTreeMap::new(),
    some_payloads: BTreeMap::new(),
    decode_calls: BTreeMap::new(),
    decode_helpers: Vec::new(),
    expr_types: BTreeMap::new(),
    pattern_types: BTreeMap::new(),
    method_calls: BTreeMap::new(),
    method_values: BTreeMap::new(),
    method_imports: BTreeMap::new(),
    decode_temps: BTreeMap::new(),
    guard_paths: BTreeMap::new(),
    guard_depth: 0,
    evidence: None,
    async_resume: None,
    in_gen: false,
    ctl_effect_decls: BTreeSet::new(),
    tco: None,
    callee: None,
    handle_effects: BTreeMap::new(),
    ctl_handle_effects: BTreeMap::new(),
    operation_arities: BTreeMap::new(),
    jsx_used: false,
    jsxs_used: false,
    fragment_used: false,
    normalize_option_return: false,
    ensures: Vec::new(),
    refinement_returns: Vec::new(),
    jsx_import_source: jsx_config_for_file(package.root(db), file.path(db)).import_source,
    jsx_preserve: jsx_config_for_file(package.root(db), file.path(db)).preserve,
    jsx_preserved_used: false,
    contract_fn_name: String::new(),
    test_mode,
    eq_shapes: BTreeMap::new(),
    none_prefix,
    none_levels: RefCell::new(BTreeSet::new()),
    ctl_prefix,
    ctl_used_sync: false,
    ctl_used_async: false,
    ctl_used_gen: false,
    ctl_used_async_gen: false,
    poly_callee_exprs: BTreeSet::new(),
    poly_temp,
    poly_temp_used: false,
  };

  // Effect-polymorphic top-level functions (`with e`): emitted as
  // generators, so references to them in any body are marked as
  // polymorphic callees (their instantiated call-site types hide
  // the variable).
  let mut poly_names: BTreeSet<String> = BTreeSet::new();
  let mut poly_js_names: BTreeSet<String> = BTreeSet::new();
  for item in &tree.tree.items {
    if let Item::Function(fn_item) = item {
      let row = togi_types::fn_effect_row(db, package, file, fn_item.id);
      if row_has_var(&row) {
        poly_names.insert(fn_item.name.clone());
        poly_js_names.insert(fn_item.js_name());
      }
    }
  }
  let mark_poly_callees = |emitter: &mut Emitter<'_>, body: &togi_hir::Body| {
    emitter.poly_callee_exprs = BTreeSet::new();
    for (index, expr) in body.exprs.iter().enumerate() {
      let named = match expr {
        togi_hir::Expr::Name(name) => poly_names.contains(name),
        togi_hir::Expr::Path(segments) => segments.len() == 1 && poly_names.contains(&segments[0]),
        _ => false,
      };
      if named {
        emitter
          .poly_callee_exprs
          .insert(u32::try_from(index).unwrap_or(u32::MAX));
      }
    }
    for (index, resolved) in &emitter.expr_resolved {
      if let togi_hir::ResolvedExpr::Method(target) = resolved
        && poly_js_names.contains(&target.js_name)
      {
        emitter.poly_callee_exprs.insert(*index);
      }
    }
  };

  let mut statements: Vec<Statement<'_>> = Vec::new();
  for item in &tree.tree.items {
    match item {
      Item::Function(fn_item) => {
        if fn_item.is_test && !test_mode {
          continue;
        }
        let saved = std::mem::replace(&mut emitter.scopes[0], emitter.final_module_scope.clone());
        emitter.set_resolved(db, file, fn_item.id);
        let with = togi_hir::function_body_with_source_map(db, file, fn_item.id);
        mark_poly_callees(&mut emitter, &with.body);
        let fn_row = togi_types::fn_effect_row(db, package, file, fn_item.id);
        let needs_evidence = row_needs_evidence(&fn_row);
        let is_gen = row_has_ctl_or_var(db, package, &fn_row);
        let saved_normalize = emitter.normalize_option_return;
        let listed = tree.tree.items.iter().any(|item| {
          matches!(item, Item::ExportNamed(named)
          if named.source.is_none()
            && named.specifiers.iter().any(|s| {
              s.name == fn_item.name || s.name == fn_item.js_name()
            }))
        });
        emitter.normalize_option_return = (fn_item.is_exported_value(&tree.tree) || listed)
          && togi_types::fn_return_type(db, package, file, fn_item.id)
            .is_some_and(|ty| ty.option_inner().is_some());
        let statement = emitter.lower_function(
          fn_item,
          &tree.tree,
          &with.body,
          &with.source_map,
          &tree.source_map,
          needs_evidence,
          is_gen,
        );
        emitter.normalize_option_return = saved_normalize;
        emitter.scopes[0] = saved;
        statements.push(statement);
      },
      Item::TopLevel(top_level) => {
        emitter.set_resolved(db, file, top_level.id);
        let with = togi_hir::function_body_with_source_map(db, file, top_level.id);
        mark_poly_callees(&mut emitter, &with.body);
        for stmt in &with.body.statements {
          emitter.lower_statement_into(&with.body, &with.source_map, stmt, &mut statements);
        }
      },
      Item::Import(import_item) => {
        if let Some(statement) = emitter.lower_import(db, import_item, &tree.source_map) {
          statements.push(statement);
        }
      },
      Item::ExportNamed(named) => {
        if let Some(statement) = emitter.lower_export_named(db, named, &tree.tree, &tree.source_map)
        {
          statements.push(statement);
        }
      },
      Item::ExportAll(all) => {
        if let Some(statement) = emitter.lower_export_all(all, &tree.source_map) {
          statements.push(statement);
        }
      },
      Item::ExportDefault(default_item) => {
        emitter.set_resolved(db, file, default_item.id);
        let with = togi_hir::function_body_with_source_map(db, file, default_item.id);
        mark_poly_callees(&mut emitter, &with.body);
        statements.extend(emitter.lower_export_default(
          default_item,
          &with.body,
          &with.source_map,
          &tree.source_map,
        ));
      },
      Item::Struct(_)
      | Item::Enum(_)
      | Item::TypeAlias(_)
      | Item::Effect(_)
      | Item::EffectAlias(_)
      | Item::Unsupported(_) => {},
    }
  }

  // The derived/decode string bodies are generated before printing
  // so their cross-module imports join the module imports as real
  // AST (deduplicated against the method imports and each other)
  // and their static none depths join the cached-marker consts
  // emitted right after the imports — never by rewriting printed
  // text, which would corrupt user string literals and the
  // source map's line numbers.
  let mut none_levels = emitter.used_none_levels();
  let (derived, derived_imports) = derived_functions(
    db,
    package,
    file,
    &tree.tree,
    &emitter.none_prefix,
    &mut none_levels,
  );
  let mut helper_imports: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
  let mut helpers = String::new();
  if !emitter.decode_helpers.is_empty() {
    let current = file.path(db).to_owned();
    for (name, ty) in &emitter.decode_helpers {
      let label = ty.to_string();
      let code_expr = decode_expr(
        db,
        package,
        ty,
        "raw",
        &label,
        &current,
        &mut helper_imports,
        &emitter.none_prefix,
        &mut none_levels,
      );
      let _ = writeln!(
        helpers,
        "function {name}(raw) {{\n  return {code_expr};\n}}"
      );
    }
  }
  let mut all_imports: BTreeMap<String, BTreeSet<String>> = emitter.method_imports.clone();
  for (module, names) in &derived_imports {
    all_imports
      .entry(module.clone())
      .or_default()
      .extend(names.iter().cloned());
  }
  for (module, names) in &helper_imports {
    all_imports
      .entry(module.clone())
      .or_default()
      .extend(names.iter().cloned());
  }
  let mut program: Vec<Statement<'_>> = Vec::new();
  if let Some(statement) = emitter.jsx_import_statement() {
    program.push(statement);
  }
  for (module, names) in &all_imports {
    program.push(emitter.method_import_statement(module, names));
  }
  let top_span = oxc_span::Span::new(0, 0);
  for level in &none_levels {
    program.push(emitter.none_const_statement(top_span, *level));
  }
  if emitter.poly_temp_used {
    let temp = emitter.poly_temp.clone();
    program.push(emitter.declare_temp(top_span, &temp));
  }
  program.extend(emitter.ctl_helper_statements(top_span));
  program.extend(statements);
  let jsx_preserved = emitter.jsx_preserve && file.kind(db) == togi_syntax::FileKind::Tgx;
  let mut output = print_program(
    &emitter.builder,
    program,
    source_text,
    source_owned.len(),
    file.path(db),
    jsx_preserved,
  );
  if let Some(code) = output.code.as_mut() {
    let appended = format!("{derived}{helpers}");
    if !appended.is_empty() {
      let marker = "//# sourceMappingURL=";
      match code.rfind(marker) {
        Some(at) => code.insert_str(at, &appended),
        None => code.push_str(&appended),
      }
    }
  }
  output
}

/// Crate name.
pub const NAME: &str = "togi_codegen";

/// Returns the crate name.
#[must_use]
pub const fn name() -> &'static str {
  NAME
}

#[cfg(test)]
mod tests {
  use super::name;
  use crate::emitter::is_valid_ident;

  #[test]
  fn name_is_stable() {
    assert_eq!(name(), "togi_codegen");
  }

  #[test]
  fn identifiers_are_checked() {
    assert!(is_valid_ident("canvas"));
    assert!(is_valid_ident("_t0"));
    assert!(is_valid_ident("x$1"));
    assert!(!is_valid_ident("Content-Type"));
    assert!(!is_valid_ident(""));
    assert!(!is_valid_ident("1x"));
  }
}
