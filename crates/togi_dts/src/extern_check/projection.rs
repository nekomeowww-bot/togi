//! Extern collection projection (ADR-0024): `.d.ts` does not say
//! whether a `T[]` is fresh or live, so the origin is read from the
//! togi syntax — property reads (and live imported bindings) project
//! to `JsArray`/`JsMap`, function returns to plain `Array`/`Map` —
//! and the providing package's `package.json` may flip returns with
//! `"togi": { "returnArrays": "JsArray" }` (the only honored value;
//! every other shape reads as the default).
//!
//! Detection rides the interaction walk in `walk.rs`: a mutating
//! collection call (`push`, `set`, …) whose receiver is
//! `Extern`-typed gets classified by receiver origin, probed in the
//! shadow program (see `shadow::CollectionOrigin`), and a plain
//! (fresh) collection mutated through an immutable `let` binding is
//! reported here as `togi/assign-to-immutable`, mirroring the gate
//! `togi_types` applies to declared `Array`s. Receivers whose type
//! is already concrete (`Array`/`JsArray`/…) keep that gate and are
//! never classified.

use std::fmt::Write as _;

use rustc_hash::FxHashSet;
use togi_db::Diagnostic;
use togi_hir::{Expr, ExprId, Item, Statement};

use super::{
  Builder,
  ModuleChecker,
  await_::name_extern_init,
  collect::{pattern_binding_mutable, pattern_origin_expr},
};
use crate::shadow::{CollectionOrigin, ProjectedType};

/// Mutating collection method names (ADR-0024's tables, unioned):
/// the probe decides whether the receiver is an array or a map.
const MUTATING_METHODS: &[&str] = &[
  "push",
  "pop",
  "shift",
  "unshift",
  "splice",
  "sort",
  "reverse",
  "fill",
  "copyWithin",
  "set",
  "delete",
  "clear",
  "add",
];

/// One mutating call on an extern collection receiver.
pub(super) struct ProjectionCandidate {
  /// Context index of the call (and its receiver as written).
  ctx: usize,
  /// The receiver expression as written (the binding a plain
  /// fallthrough diagnosis points at).
  receiver: ExprId,
  /// The receiver binding name, when the receiver is a plain name.
  binding: Option<String>,
  /// That binding's `let mut` flag, when a `let` initializer was found.
  mutable: Option<bool>,
  /// Context holding the expression to probe (the defining
  /// initializer's context for a bound name).
  probe_ctx: usize,
  /// The expression whose shadow type decides array-vs-map.
  probe_expr: ExprId,
  /// Origin of the probed value before any package override.
  origin: CollectionOrigin,
  /// Root imported/global name of the probed value, for the
  /// `togi.returnArrays` override lookup.
  root_name: Option<String>,
  /// The mutating method name.
  method: String,
}

/// The classification of one receiver expression.
struct Classified {
  probe_ctx: usize,
  probe_expr: ExprId,
  origin: CollectionOrigin,
  root_name: Option<String>,
}

impl ModuleChecker<'_> {
  /// Records a projection candidate when `id` is a mutating
  /// collection call on an `Extern`-typed receiver (ADR-0024).
  /// Called from the interaction walk for every visited expression;
  /// each call site is recorded once.
  pub(super) fn note_projection_candidate(&mut self, ctx_index: usize, id: ExprId) {
    if !self.projection_seen.insert((ctx_index, id.index())) {
      return;
    }
    let ctx = &self.contexts[ctx_index];
    let Some(Expr::Call { callee, .. }) = ctx.body.exprs.get(id.index()) else {
      return;
    };
    let Some(Expr::Member { object, name }) = ctx.body.exprs.get(callee.index()) else {
      return;
    };
    if !MUTATING_METHODS.contains(&name.as_str()) {
      return;
    }
    let (object, name) = (*object, name.clone());
    // Concrete receiver types (`Array`/`JsArray`/…) already carry
    // the `togi_types` mutability gate; only opaque extern
    // receivers are projected here.
    let receiver_ty = self.contexts[ctx_index].expr_type(object);
    if receiver_ty.as_ref().is_some_and(|ty| !ty.is_extern()) {
      return;
    }
    let Some(classified) = self.classify_receiver(ctx_index, object, 0) else {
      return;
    };
    let (binding, mutable) = match self.contexts[ctx_index].body.exprs.get(object.index()) {
      Some(Expr::Name(receiver)) => {
        let mutable =
          self
            .find_binding(ctx_index, receiver, object)
            .and_then(|(init_ctx, pattern, _init)| {
              pattern_binding_mutable(&self.contexts[init_ctx].body, pattern, receiver, 0)
            });
        (Some(receiver.clone()), mutable)
      },
      _ => (None, None),
    };
    self.projection_candidates.push(ProjectionCandidate {
      ctx: ctx_index,
      receiver: object,
      binding,
      mutable,
      probe_ctx: classified.probe_ctx,
      probe_expr: classified.probe_expr,
      origin: classified.origin,
      root_name: classified.root_name,
      method: name,
    });
  }

  /// Classifies a receiver expression by where its value came from:
  /// property/index reads and imported bindings are live, call
  /// results are fresh returns. Names bound by `let` follow their
  /// initializer (tuple-pattern bindings trace to their element);
  /// conditional initializers combine their branch origins (any
  /// fresh branch is fresh, live only when every branch is live;
  /// an unclassifiable branch never downgrades a fresh verdict).
  fn classify_receiver(&self, ctx_index: usize, id: ExprId, depth: usize) -> Option<Classified> {
    if depth > 8 {
      return None;
    }
    let ctx = &self.contexts[ctx_index];
    match ctx.body.exprs.get(id.index())? {
      Expr::Await(inner) => {
        let inner = *inner;
        self.classify_receiver(ctx_index, inner, depth + 1)
      },
      Expr::Member { object, .. } | Expr::Index { object, .. } => {
        let object = *object;
        self.externish_expr(ctx_index, object).then(|| Classified {
          probe_ctx: ctx_index,
          probe_expr: id,
          origin: CollectionOrigin::Live,
          root_name: self.root_name(ctx_index, object),
        })
      },
      Expr::Call { callee, .. } => {
        let callee = *callee;
        self.externish_expr(ctx_index, callee).then(|| Classified {
          probe_ctx: ctx_index,
          probe_expr: id,
          origin: CollectionOrigin::Fresh,
          root_name: self.root_name(ctx_index, callee),
        })
      },
      Expr::Block { statements, tail } => {
        let value = block_value(statements, *tail)?;
        self.classify_receiver(ctx_index, value, depth + 1)
      },
      Expr::If {
        then_branch,
        else_branch,
        ..
      } => self.classify_if(ctx_index, *then_branch, *else_branch, depth),
      Expr::Name(name) => {
        let name = name.clone();
        // A local `let` shadows any same-named import.
        if let Some((init_ctx, pattern, init)) = self.find_binding(ctx_index, &name, id) {
          let origin = pattern_origin_expr(&self.contexts[init_ctx].body, pattern, init, &name, 0)?;
          return self.classify_receiver(init_ctx, origin, depth + 1);
        }
        if self.imported_locals.contains(&name) {
          Some(Classified {
            probe_ctx: ctx_index,
            probe_expr: id,
            origin: CollectionOrigin::Live,
            root_name: Some(name),
          })
        } else {
          None
        }
      },
      _ => None,
    }
  }

  /// Classifies a conditional by combining its branch origins: any
  /// fresh branch makes the value fresh (the gate applies — the
  /// result may be a plain `Array`/`Map`), and the value is live
  /// only when every branch is live. An unclassifiable branch does
  /// not downgrade a fresh verdict from another branch, so the
  /// probe is a fresh branch's origin expression whenever one is
  /// known (order-independent); with no fresh branch and not every
  /// branch live (e.g. a `match` or tuple-over-call origin), the
  /// conditional stays unclassified — a documented residual, never
  /// fail-open on a known-fresh path. A missing `else` also stays
  /// unclassified.
  fn classify_if(
    &self,
    ctx_index: usize,
    then_branch: ExprId,
    else_branch: Option<ExprId>,
    depth: usize,
  ) -> Option<Classified> {
    let else_branch = else_branch?;
    let mut classifieds: Vec<Option<Classified>> = Vec::new();
    for branch in [then_branch, else_branch] {
      let value = match self.contexts[ctx_index].body.exprs.get(branch.index()) {
        Some(Expr::Block { statements, tail }) => block_value(statements, *tail),
        _ => Some(branch),
      };
      classifieds.push(value.and_then(|value| self.classify_receiver(ctx_index, value, depth + 1)));
    }
    // Probe a fresh branch, preferring one whose imported
    // declaration returns a collection type: probing a fresh
    // non-collection branch (a string return) would hide a gated
    // fresh array/map branch in the other arm, making the verdict
    // depend on branch order.
    let fresh = classifieds
      .iter()
      .flatten()
      .filter(|classified| classified.origin == CollectionOrigin::Fresh)
      .find(|classified| self.declared_return_is_collection(classified))
      .or_else(|| {
        classifieds
          .iter()
          .flatten()
          .find(|classified| classified.origin == CollectionOrigin::Fresh)
      });
    if let Some(fresh) = fresh {
      return Some(Classified {
        probe_ctx: fresh.probe_ctx,
        probe_expr: fresh.probe_expr,
        origin: CollectionOrigin::Fresh,
        root_name: fresh.root_name.clone(),
      });
    }
    if classifieds.iter().all(|classified| {
      classified
        .as_ref()
        .is_some_and(|classified| classified.origin == CollectionOrigin::Live)
    }) {
      let live = classifieds.into_iter().flatten().next()?;
      return Some(Classified {
        probe_ctx: live.probe_ctx,
        probe_expr: live.probe_expr,
        origin: CollectionOrigin::Live,
        root_name: live.root_name,
      });
    }
    None
  }

  /// Whether `classified`'s probe is a plain imported call whose
  /// `.d.ts` declaration returns an array/map type. Only the
  /// probe-selection signal for conditional branches; every other
  /// shape answers `false` and the caller falls back to the first
  /// fresh branch.
  fn declared_return_is_collection(&self, classified: &Classified) -> bool {
    let ctx = &self.contexts[classified.probe_ctx];
    let Some(Expr::Call { callee, .. }) = ctx.body.exprs.get(classified.probe_expr.index()) else {
      return false;
    };
    let Some(Expr::Name(name)) = ctx.body.exprs.get(callee.index()) else {
      return false;
    };
    let Some(spec) = self.import_specifier_for(name) else {
      return false;
    };
    let Ok(resolution) = self.resolver.resolve_dts(&self.containing_file, &spec) else {
      return false;
    };
    let Ok(text) = std::fs::read_to_string(resolution.path()) else {
      return false;
    };
    declared_return_text(&text, name).is_some_and(|ret| {
      let ret = ret.trim();
      ret.ends_with("[]")
        || ret.contains("Array<")
        || ret.contains("Map<")
        || ret.contains("ReadonlyArray<")
        || ret.contains("ReadonlyMap<")
    })
  }

  /// Whether `id`'s value comes from JavaScript with no concrete
  /// togi type: `Extern`-typed, or a name bound to such a value.
  fn externish_expr(&self, ctx_index: usize, id: ExprId) -> bool {
    self.contexts[ctx_index]
      .expr_type(id)
      .is_some_and(|ty| ty.is_extern())
      || name_extern_init(self, ctx_index, id, id)
  }

  /// The root name of a member/call chain (`scene.children` →
  /// `scene`, `res.json()` → `res`), for override lookup.
  fn root_name(&self, ctx_index: usize, id: ExprId) -> Option<String> {
    let ctx = &self.contexts[ctx_index];
    match ctx.body.exprs.get(id.index())? {
      Expr::Name(name) => Some(name.clone()),
      Expr::Member { object, .. } | Expr::Index { object, .. } => {
        let object = *object;
        self.root_name(ctx_index, object)
      },
      Expr::Await(inner) => {
        let inner = *inner;
        self.root_name(ctx_index, inner)
      },
      Expr::Call { callee, .. } => {
        let callee = *callee;
        self.root_name(ctx_index, callee)
      },
      _ => None,
    }
  }

  /// The effective origin of a candidate: a fresh return flips to
  /// live when its providing package sets `togi.returnArrays` to
  /// exactly `"JsArray"` (ADR-0024). Maps follow the same flip
  /// (`JsMap`), as the key governs extern collection returns.
  pub(super) fn effective_origin(&self, candidate: &ProjectionCandidate) -> CollectionOrigin {
    if candidate.origin == CollectionOrigin::Fresh
      && candidate
        .root_name
        .as_deref()
        .is_some_and(|root| self.return_arrays_live(root))
    {
      return CollectionOrigin::Live;
    }
    candidate.origin
  }

  /// Whether the package providing the import bound to `root_name`
  /// sets `togi.returnArrays: "JsArray"`: the nearest
  /// `package.json` at or above the resolved declaration file of
  /// its specifier decides.
  fn return_arrays_live(&self, root_name: &str) -> bool {
    let Some(spec) = self.import_specifier_for(root_name) else {
      return false;
    };
    let Ok(resolution) = self.resolver.resolve_dts(&self.containing_file, &spec) else {
      return false;
    };
    let mut dir = resolution.path().parent().map(std::path::Path::to_path_buf);
    while let Some(current) = dir {
      let manifest = current.join("package.json");
      if let Ok(text) = std::fs::read_to_string(&manifest) {
        return return_arrays_from_package_json(&text);
      }
      dir = current.parent().map(std::path::Path::to_path_buf);
    }
    false
  }

  /// The non-togi specifier binding `root_name`, if it is an import.
  fn import_specifier_for(&self, root_name: &str) -> Option<String> {
    for item in &self.tree.items {
      if let Item::Import(import) = item
        && import
          .bindings
          .iter()
          .any(|binding| binding.local == root_name)
        && let Some(source) = &import.source
        && !togi_hir::is_togi_specifier(source)
      {
        return Some(source.clone());
      }
    }
    None
  }

  /// Emits one top-level probe line (`const __togi_probe_N = …;`)
  /// for a candidate, with the declarations its expression needs
  /// hoisted above it. Probe spans are deliberately not recorded:
  /// the probe only observes types, and any diagnostic it raises
  /// duplicates the interaction emission for the same expression.
  pub(super) fn emit_probe(&self, candidate: &ProjectionCandidate, probe_name: &str) -> String {
    let mut builder = Builder {
      checker: self,
      ctx: &self.contexts[candidate.probe_ctx],
      ctx_index: candidate.probe_ctx,
      text: String::new(),
      spans: Vec::new(),
      decls: Vec::new(),
      decl_names: FxHashSet::default(),
      depth: 0,
      scopes: Vec::new(),
      return_ty: None,
      bound_counter: 0,
    };
    if !builder.emit_expr(candidate.probe_expr) {
      return String::new();
    }
    let mut text = String::new();
    for decl in &builder.decls {
      text.push_str(&decl.line);
      text.push('\n');
    }
    let _ = writeln!(text, "const {probe_name} = {};", builder.text);
    text
  }

  /// The assign-to-immutable diagnostics for candidates whose
  /// probed type is a plain (fresh) collection mutated through an
  /// immutable `let` binding (ADR-0024). Live projections, `let mut`
  /// bindings, and unbound receivers (an ephemeral return value)
  /// pass.
  pub(super) fn projection_diagnostics(
    &self,
    probe_types: &[(String, ProjectedType)],
  ) -> Vec<Diagnostic> {
    let mut diagnostics = Vec::new();
    for (index, candidate) in self.projection_candidates.iter().enumerate() {
      let probe_name = format!("__togi_probe_{index}");
      let Some((_, projected)) = probe_types.iter().find(|(name, _)| name == &probe_name) else {
        continue;
      };
      let (kind, live) = match projected {
        ProjectedType::Array(_) => ("Array", "JsArray"),
        ProjectedType::Map(..) => ("Map", "JsMap"),
        _ => continue,
      };
      let (Some(binding), Some(false)) = (&candidate.binding, candidate.mutable) else {
        continue;
      };
      let range = self.contexts[candidate.ctx].range(candidate.receiver);
      diagnostics.push(Diagnostic::new(
        togi_db::ASSIGN_TO_IMMUTABLE_CODE,
        format!(
          "cannot call mutating method `{}` on immutable binding `{binding}`; \
           declare it with `let mut` (the extern value is a fresh function return, \
           which projects to a plain `{kind}` — ADR-0024; set \
           `\"togi\": {{ \"returnArrays\": \"JsArray\" }}` in the providing \
           package's package.json to project returns as live `{live}`)",
          candidate.method
        ),
        range,
      ));
    }
    diagnostics
  }
}

/// The value expression of a block: its tail, else its last
/// expression statement.
fn block_value(statements: &[Statement], tail: Option<ExprId>) -> Option<ExprId> {
  if let Some(tail) = tail {
    return Some(tail);
  }
  statements
    .iter()
    .rev()
    .find_map(|statement| match statement {
      Statement::Expr(expr) => Some(*expr),
      _ => None,
    })
}

/// The frozen `togi.returnArrays` reader: only the exact string
/// value `"JsArray"` flips returns to live; every other shape
/// (missing key, `"Array"`, non-string, invalid JSON) keeps the
/// ADR-0024 default. Documented limitation: the value governs
/// array and map returns alike.
pub(super) fn return_arrays_from_package_json(text: &str) -> bool {
  let Ok(parsed) = serde_json::from_str::<serde_json::Value>(text) else {
    return false;
  };
  parsed
    .get("togi")
    .and_then(|togi| togi.get("returnArrays"))
    .and_then(serde_json::Value::as_str)
    == Some("JsArray")
}

/// The declared return-type text of `name` in a `.d.ts` source: a
/// `function` declaration's return annotation, or a `const` arrow
/// type's result. A best-effort text scan used only to choose
/// which fresh conditional branch to probe; `None` keeps the
/// first-fresh fallback.
fn declared_return_text(text: &str, name: &str) -> Option<String> {
  fn boundary(bytes: &[u8], index: usize) -> bool {
    bytes
      .get(index)
      .is_none_or(|byte| !byte.is_ascii_alphanumeric() && *byte != b'_' && *byte != b'$')
  }
  fn type_until_semicolon(types: &str) -> String {
    let bytes = types.as_bytes();
    let mut depth = 0_i32;
    let mut index = 0;
    while index < bytes.len() {
      match bytes[index] {
        b'=' if bytes.get(index + 1) == Some(&b'>') => index += 1,
        b'<' | b'(' | b'{' | b'[' => depth += 1,
        b'>' | b')' | b'}' | b']' => depth -= 1,
        b';' if depth <= 0 => return types[.. index].to_owned(),
        _ => {},
      }
      index += 1;
    }
    types.to_owned()
  }
  for (start, _) in text.match_indices("function") {
    if !boundary(text.as_bytes(), start + "function".len()) {
      continue;
    }
    let rest = text[start + "function".len() ..].trim_start();
    if !rest.starts_with(name) || !boundary(rest.as_bytes(), name.len()) {
      continue;
    }
    let rest = &rest[name.len() ..];
    let Some(open) = rest.find('(') else { continue };
    let bytes = rest.as_bytes();
    let mut depth = 0_i32;
    let mut close = None;
    for (index, byte) in bytes.iter().enumerate().skip(open) {
      match byte {
        b'(' => depth += 1,
        b')' => {
          depth -= 1;
          if depth == 0 {
            close = Some(index);
            break;
          }
        },
        _ => {},
      }
    }
    let Some(close) = close else { continue };
    let after = rest[close + 1 ..].trim_start();
    if let Some(types) = after.strip_prefix(':') {
      return Some(type_until_semicolon(types));
    }
  }
  for (start, _) in text.match_indices("const") {
    if !boundary(text.as_bytes(), start + "const".len()) {
      continue;
    }
    let rest = text[start + "const".len() ..].trim_start();
    if !rest.starts_with(name) || !boundary(rest.as_bytes(), name.len()) {
      continue;
    }
    let rest = &rest[name.len() ..];
    let Some(colon) = rest.find(':') else {
      continue;
    };
    let Some(arrow) = rest[colon ..].find("=>") else {
      continue;
    };
    return Some(type_until_semicolon(&rest[colon + arrow + 2 ..]));
  }
  None
}

#[cfg(test)]
mod tests {
  use super::{declared_return_text, return_arrays_from_package_json};

  #[test]
  fn return_arrays_reader_honors_only_exact_jsarray() {
    assert!(return_arrays_from_package_json(
      "{\"togi\":{\"returnArrays\":\"JsArray\"}}"
    ));
    assert!(!return_arrays_from_package_json(
      "{\"togi\":{\"returnArrays\":\"Array\"}}"
    ));
    assert!(!return_arrays_from_package_json(
      "{\"togi\":{\"returnArrays\":true}}"
    ));
    assert!(!return_arrays_from_package_json("{\"togi\":{}}"));
    assert!(!return_arrays_from_package_json("{}"));
    assert!(!return_arrays_from_package_json("not json"));
  }

  #[test]
  fn declared_return_text_reads_function_and_arrow_returns() {
    let text = "export declare function fresh(): number[];\n\
                export declare function freshStr(): string;\n\
                export declare const make: () => Map<string, number[]>;\n\
                export declare function fresh2(extra: { x: number }): Array<string>;\n";
    assert_eq!(
      declared_return_text(text, "fresh").as_deref(),
      Some(" number[]")
    );
    assert_eq!(
      declared_return_text(text, "freshStr").as_deref(),
      Some(" string")
    );
    assert_eq!(
      declared_return_text(text, "fresh2").as_deref(),
      Some(" Array<string>")
    );
    assert_eq!(
      declared_return_text(text, "make").as_deref(),
      Some(" Map<string, number[]>")
    );
    assert_eq!(declared_return_text(text, "missing"), None);
  }
}
