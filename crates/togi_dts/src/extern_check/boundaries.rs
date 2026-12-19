use togi_hir::{CallArg, Expr, ExprId};
use togi_types::Type;

use super::{
  Interaction,
  InteractionKind,
  ModuleChecker,
  await_::name_extern_init,
  packages::is_concrete,
};

impl ModuleChecker<'_> {
  /// Records a boundary interaction when `value` is extern-typed
  /// and `ty` is a concrete togi type (never for `Unknown`/`Extern`
  /// targets, which accept anything).
  pub(super) fn maybe_boundary(
    &self,
    index: usize,
    value: ExprId,
    ty: Type,
    found: &mut Vec<Interaction>,
  ) {
    if is_concrete(&ty) && self.externish(index, value) {
      found.push(Interaction {
        ctx: index,
        kind: InteractionKind::Boundary { value, ty },
      });
    }
  }

  /// The boundary check for a `let pattern: T = init` (or the
  /// binding's inferred type when unannotated, which is concrete
  /// only when inference actually determined one).
  pub(super) fn let_boundary(
    &self,
    index: usize,
    pattern: togi_hir::PatternId,
    init: ExprId,
    found: &mut Vec<Interaction>,
  ) {
    let ctx = &self.contexts[index];
    // Only a simple `let name[: T] = …` binding: for a destructuring
    // pattern the binding type is a field type, not the subject's.
    match ctx.body.patterns.get(pattern.index()) {
      Some(togi_hir::Pattern::Bind { .. } | togi_hir::Pattern::Identifier { .. }) => {},
      _ => return,
    }
    if let Some(binding) = ctx
      .types
      .bindings
      .iter()
      .find(|binding| binding.pattern == pattern)
    {
      let ty = binding.ty.clone();
      self.maybe_boundary(index, init, ty, found);
    }
  }

  /// The boundary check for a function `return`/tail expression
  /// against the body's declared return type.
  pub(super) fn return_boundary(&self, index: usize, expr: ExprId, found: &mut Vec<Interaction>) {
    if let Some(ret) = self.contexts[index].types.return_type.clone() {
      self.maybe_boundary(index, expr, ret, found);
    }
  }

  /// Boundary checks for positional arguments of a call to a togi
  /// function (same-module or `.tg`-imported) whose parameter has a
  /// concrete annotated type.
  pub(super) fn param_boundaries(
    &self,
    index: usize,
    callee: ExprId,
    args: &[CallArg],
    found: &mut Vec<Interaction>,
  ) {
    let ctx = &self.contexts[index];
    if ctx.resolved.contains_key(&callee) {
      return;
    }
    let name = match ctx.body.exprs.get(callee.index()) {
      Some(Expr::Name(name)) => name.as_str(),
      Some(Expr::Path(segments)) if segments.len() == 1 => segments[0].as_str(),
      _ => return,
    };
    if ctx.declared_names.contains(name) || self.imported_locals.contains(name) {
      return;
    }
    let Some(params) = self.fn_params.get(name) else {
      return;
    };
    for (position, arg) in args.iter().enumerate() {
      let CallArg::Positional(value) = arg else {
        continue;
      };
      if let Some(Some(ty)) = params.get(position) {
        self.maybe_boundary(index, *value, ty.clone(), found);
      }
    }
  }

  /// Whether expr `id` is a member/index rooted at an `Extern` value.
  pub(super) fn is_extern_member_or_index(&self, index: usize, id: ExprId) -> bool {
    let ctx = &self.contexts[index];
    match ctx.body.exprs.get(id.index()) {
      Some(Expr::Member { object, .. } | Expr::Index { object, .. }) =>
        ctx.expr_type(*object).is_some_and(|ty| ty.is_extern()),
      _ => false,
    }
  }

  /// Whether `id` is a closure under transparent wrappers
  /// (`.await`/`.try`/`?`/`...`/`unsafe`), i.e. a callback argument.
  pub(super) fn is_wrapped_closure(&self, index: usize, mut id: ExprId) -> bool {
    let ctx = &self.contexts[index];
    for _ in 0 .. 8 {
      match ctx.body.exprs.get(id.index()) {
        Some(Expr::Closure { .. }) => return true,
        Some(
          Expr::Await(inner)
          | Expr::Try(inner)
          | Expr::Propagate(inner)
          | Expr::Spread(inner)
          | Expr::Unsafe(inner),
        ) => id = *inner,
        _ => return false,
      }
    }
    false
  }

  /// Whether `id` is an extern interaction root: a call/`new` on an
  /// `Extern` callee, or a member/index on an `Extern` object (the
  /// outermost such expression; pipes into an extern call count).
  pub(super) fn is_interaction_root(&self, index: usize, id: ExprId) -> bool {
    let ctx = &self.contexts[index];
    if ctx.resolved.contains_key(&id)
      || ctx.types.method_calls.iter().any(|(call, _)| *call == id)
      || ctx
        .types
        .intrinsic_calls
        .iter()
        .any(|(call, _)| *call == id)
    {
      return false;
    }
    let Some(expr) = ctx.body.exprs.get(id.index()) else {
      return false;
    };
    match expr {
      Expr::Call { callee, .. } | Expr::New { callee, .. } =>
        ctx.expr_type(*callee).is_some_and(|ty| ty.is_extern())
          || name_extern_init(self, index, *callee, id),
      Expr::Member { object, .. } | Expr::Index { object, .. } =>
        ctx.expr_type(*object).is_some_and(|ty| ty.is_extern())
          || name_extern_init(self, index, *object, id),
      Expr::Pipe { right, .. } => match ctx.body.exprs.get(right.index()) {
        Some(Expr::Call { callee, .. }) => ctx.expr_type(*callee).is_some_and(|ty| ty.is_extern()),
        _ => false,
      },
      _ => false,
    }
  }
}
