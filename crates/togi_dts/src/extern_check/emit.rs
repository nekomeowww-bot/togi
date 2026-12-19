use std::fmt::Write as _;

use rustc_hash::FxHashSet;
use togi_hir::{Expr, ExprId};
use togi_syntax::TextRange;
use togi_types::{Type, TypeData};

use super::{
  Builder,
  Checkpoint,
  Decl,
  Interaction,
  InteractionKind,
  ModuleChecker,
  packages::is_concrete,
  paths::is_ident,
};

impl ModuleChecker<'_> {
  /// Emits one interaction as an async immediately-invoked block
  /// (async so `.await` translates), returning the block text and
  /// spans relative to the expression inside it.
  pub(super) fn emit_interaction(
    &self,
    interaction: &Interaction,
    index: usize,
  ) -> (String, Vec<(usize, usize, TextRange)>) {
    let ctx = &self.contexts[interaction.ctx];
    let mut builder = Builder {
      checker: self,
      ctx,
      ctx_index: interaction.ctx,
      text: String::new(),
      spans: Vec::new(),
      decls: Vec::new(),
      decl_names: FxHashSet::default(),
      depth: 0,
      scopes: Vec::new(),
    };
    let ok = match &interaction.kind {
      InteractionKind::Expr(id) => builder.emit_expr(*id),
      InteractionKind::Assign { target, value } => {
        let target_ok = builder.emit_expr(*target);
        if target_ok {
          builder.text.push_str(" = ");
          builder.emit_arg(*value);
        }
        target_ok
      },
      InteractionKind::Boundary { value, ty } => {
        builder.emit_boundary(*value, ty, index);
        true
      },
      InteractionKind::Jsx(id) => {
        let ok = builder.emit_expr(*id);
        if ok {
          builder.emit_jsx_attr_probes(*id);
        }
        ok
      },
    };
    if !ok {
      return (String::new(), Vec::new());
    }
    let mut block = String::from("(async () => {\n");
    let mut spans: Vec<(usize, usize, TextRange)> = Vec::new();
    for decl in &builder.decls {
      let line_start = block.len();
      for &(start, end, range) in &decl.spans {
        spans.push((line_start + start, line_start + end, range));
      }
      block.push_str(&decl.line);
      block.push('\n');
    }
    let body_offset = block.len();
    block.push_str(&builder.text);
    block.push_str(";\n})();\n");
    for (start, end, range) in builder.spans {
      spans.push((body_offset + start, body_offset + end, range));
    }
    (block, spans)
  }
}

impl Builder<'_> {
  pub(super) const fn checkpoint(&self) -> Checkpoint {
    (self.text.len(), self.spans.len(), self.decls.len())
  }

  pub(super) fn rollback(&mut self, cp: Checkpoint) {
    self.text.truncate(cp.0);
    self.spans.truncate(cp.1);
    for decl in self.decls.drain(cp.2 ..) {
      self.decl_names.remove(&decl.name);
    }
  }

  pub(super) fn record(&mut self, start: usize, range: TextRange) {
    let end = self.text.len();
    self.spans.push((start, end, range));
  }

  /// Whether `name` is bound by an enclosing shadow arrow/block.
  pub(super) fn in_scope(&self, name: &str) -> bool {
    self.scopes.iter().any(|scope| scope.contains(name))
  }

  pub(super) fn declare(&mut self, name: &str, ty: &Type, use_id: ExprId) {
    if self.decl_names.contains(name) || !is_ident(name) || self.in_scope(name) {
      return;
    }
    self.decl_names.insert(name.to_owned());
    // Variable-mediated extern flows (ADR-0019 slice C): a local
    // bound to an `Extern` initializer (`let m = Math.max`,
    // `let s = z.string()`, `let u = new URL(…)`) is declared from
    // its defining shadow expression, so it keeps the real
    // TypeScript type instead of degrading to `any`.
    if !is_concrete(ty)
      && let Some((init_ctx, init)) = self.checker.find_init(self.ctx_index, name, use_id)
      && self.checker.contexts[init_ctx]
        .expr_type(init)
        .is_some_and(|init_ty| init_ty.is_extern())
    {
      if init_ctx == self.ctx_index {
        let cp = self.checkpoint();
        if self.emit_expr(init) {
          let prefix_len = format!("const {name} = ").len();
          let init_text = self.text[cp.0 ..].to_owned();
          let init_spans: Vec<(usize, usize, TextRange)> = self.spans[cp.1 ..]
            .iter()
            .map(|&(start, end, range)| (start - cp.0 + prefix_len, end - cp.0 + prefix_len, range))
            .collect();
          let dep_decls: Vec<Decl> = self.decls.drain(cp.2 ..).collect();
          self.text.truncate(cp.0);
          self.spans.truncate(cp.1);
          self.decls.extend(dep_decls);
          self.decls.push(Decl {
            name: name.to_owned(),
            line: format!("const {name} = {init_text};"),
            spans: init_spans,
          });
          return;
        }
        self.rollback(cp);
        // `rollback` dropped the dependency names; this name stays
        // inserted as the cycle guard for the fallback below.
      } else if self.declare_from_other_ctx(name, init_ctx, init) {
        return;
      }
    }
    let ty_text = if is_concrete(ty) {
      self.checker.ts_type(ty, &[], false)
    } else {
      "any".to_owned()
    };
    self.decls.push(Decl {
      name: name.to_owned(),
      line: format!("const {name}: {ty_text} = undefined as any;"),
      spans: Vec::new(),
    });
  }

  /// Declares `name` from an initializer living in another body
  /// context (a top-level `let` used inside a later item), emitting
  /// the initializer with a sub-builder over that context and
  /// merging any hoisted dependency declarations.
  pub(super) fn declare_from_other_ctx(
    &mut self,
    name: &str,
    init_ctx: usize,
    init: ExprId,
  ) -> bool {
    let mut sub = Builder {
      checker: self.checker,
      ctx: &self.checker.contexts[init_ctx],
      ctx_index: init_ctx,
      text: String::new(),
      spans: Vec::new(),
      decls: Vec::new(),
      decl_names: self.decl_names.clone(),
      depth: self.depth,
      scopes: self.scopes.clone(),
    };
    if !sub.emit_expr(init) {
      return false;
    }
    let prefix_len = format!("const {name} = ").len();
    let init_spans: Vec<(usize, usize, TextRange)> = sub
      .spans
      .iter()
      .map(|&(start, end, range)| (start + prefix_len, end + prefix_len, range))
      .collect();
    for decl in sub.decls {
      if !self.decl_names.contains(&decl.name) {
        self.decl_names.insert(decl.name.clone());
        self.decls.push(decl);
      }
    }
    self.decls.push(Decl {
      name: name.to_owned(),
      line: format!("const {name} = {};", sub.text),
      spans: init_spans,
    });
    true
  }

  /// Emits `const __togi_bound_N: <T> = <value>;` for a boundary
  /// interaction (ADR-0019 slice C). An `.await`ed value is emitted
  /// without the `await`, against the unwrapped target type.
  pub(super) fn emit_boundary(&mut self, value: ExprId, ty: &Type, index: usize) {
    let (emit_id, target_ty) = match self.ctx.body.exprs.get(value.index()) {
      Some(Expr::Await(inner)) => {
        let inner = *inner;
        let unwrapped = match ty.data() {
          TypeData::Promise(promise_ty) => (**promise_ty).clone(),
          _ => ty.clone(),
        };
        (inner, unwrapped)
      },
      _ => (value, ty.clone()),
    };
    let target_text = self.checker.ts_type(&target_ty, &[], false);
    let start = self.text.len();
    let _ = write!(self.text, "const __togi_bound_{index}: {target_text} = ");
    let cp = self.checkpoint();
    if !self.emit_expr(emit_id) {
      self.rollback(cp);
      self.emit_arg(emit_id);
    }
    self.record(start, self.ctx.range(value));
  }

  /// Appends an argument: its translation when possible, else a
  /// typed placeholder cast (or `any` for opaque types/closures).
  pub(super) fn emit_arg(&mut self, id: ExprId) {
    let cp = self.checkpoint();
    if !self.emit_expr(id) {
      self.rollback(cp);
      self.placeholder(id);
    }
  }

  pub(super) fn placeholder(&mut self, id: ExprId) {
    let start = self.text.len();
    let is_closure = matches!(
      self.ctx.body.exprs.get(id.index()),
      Some(Expr::Closure { .. })
    );
    let text = match self.ctx.expr_type(id) {
      Some(ty) if !is_closure && is_concrete(&ty) => {
        format!(
          "(undefined as unknown as {})",
          self.checker.ts_type(&ty, &[], false)
        )
      },
      _ => "(undefined as any)".to_owned(),
    };
    self.text.push_str(&text);
    self.record(start, self.ctx.range(id));
  }

  pub(super) fn emit_expr(&mut self, id: ExprId) -> bool {
    if self.depth > 256 {
      return false;
    }
    self.depth += 1;
    let result = self.emit_expr_inner(id);
    self.depth -= 1;
    result
  }
}
