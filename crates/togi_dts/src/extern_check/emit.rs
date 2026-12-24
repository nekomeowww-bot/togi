use std::fmt::Write as _;

use rustc_hash::FxHashSet;
use togi_hir::{BinaryOp, Expr, ExprId, ForIterable, IfCondition, PatternId, Statement};
use togi_syntax::TextRange;
use togi_types::Type;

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
      // Explicit `return`s in a compound Seq/If check against the
      // enclosing function's declared return type (only reachable
      // through statement emission; closures clear it).
      return_ty: ctx.types.return_type.clone().filter(is_concrete),
      bound_counter: 0,
      promise_tys: rustc_hash::FxHashMap::default(),
    };
    let ok = match &interaction.kind {
      InteractionKind::Expr(id) => builder.emit_expr(*id),
      InteractionKind::Assign { target, value } => {
        let target_start = builder.text.len();
        let target_ok = builder.emit_expr(*target);
        if target_ok {
          let target_end = builder.text.len();
          builder.text.push_str(" = ");
          builder.emit_arg(*value);
          // tsrs points TS2322 at the target; record that shadow
          // range against the value so it maps to the value span.
          let range = builder.ctx.range(*value);
          builder.spans.push((target_start, target_end, range));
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
      InteractionKind::If { id, return_ty } => {
        let cp = builder.checkpoint();
        if builder.emit_if_statement_ret(*id, return_ty.clone().filter(is_concrete)) {
          true
        } else {
          // The condition could not be spelled after all: fall back
          // to the old detached branch emission inside this block.
          builder.rollback(cp);
          builder.emit_if_branches_detached(*id)
        }
      },
      InteractionKind::Seq {
        statements,
        tail,
        return_ty,
      } => {
        let cp = builder.checkpoint();
        if !builder.emit_statements_ret(statements, *tail, return_ty.clone().filter(is_concrete)) {
          builder.rollback(cp);
          for statement in statements {
            builder.emit_statement_fallback(statement);
          }
          if let Some(tail) = tail {
            builder.emit_arg(*tail);
          }
        }
        true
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
          let prefix_len = format!("let {name} = ").len();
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
            line: format!("let {name} = {init_text};"),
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
      line: format!("let {name}: {ty_text} = undefined as any;"),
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
      return_ty: None,
      bound_counter: self.bound_counter,
      promise_tys: rustc_hash::FxHashMap::default(),
    };
    if !sub.emit_expr(init) {
      return false;
    }
    let prefix_len = format!("let {name} = ").len();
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
      line: format!("let {name} = {};", sub.text),
      spans: init_spans,
    });
    true
  }

  /// Emits `const __togi_bound_N: <T> = <value>;` for a boundary
  /// interaction (ADR-0019 slice C). An `.await`ed value keeps its
  /// `await` (the boundary type is already the awaited type:
  /// dropping the `await` would check the `Promise<..>` against
  /// it); the shadow block is async, so the `await` spells there.
  /// Seeds the `Promise<T>` spelling for a `new Promise(…)` (under
  /// `.await`/`.try`/`unsafe`/`return` wrappers) whose result must
  /// satisfy the concrete boundary type `ty`: the generic is `ty`
  /// itself, or its inner type when `ty` is a `Promise<…>`.
  pub(super) fn specialize_promise(&mut self, value: ExprId, ty: &Type) {
    let mut id = value;
    let new_id = loop {
      match self.ctx.body.exprs.get(id.index()).cloned() {
        Some(
          Expr::Await(inner) | Expr::Try(inner) | Expr::Unsafe(inner) | Expr::Return(Some(inner)),
        ) => id = inner,
        Some(Expr::New { .. }) => break Some(id),
        _ => break None,
      }
    };
    let Some(new_id) = new_id else { return };
    let inner_ty = match ty.data() {
      togi_types::TypeData::Promise(inner) => (**inner).clone(),
      _ => ty.clone(),
    };
    if is_concrete(&inner_ty) {
      let text = self.checker.ts_type(&inner_ty, &[], false);
      self.promise_tys.insert(new_id, text);
    }
  }

  pub(super) fn emit_boundary(&mut self, value: ExprId, ty: &Type, index: usize) {
    self.specialize_promise(value, ty);
    let (emit_id, target_ty) = (value, ty.clone());
    let target_text = self.checker.ts_type(&target_ty, &[], false);
    // Audit #54: `const bound: T = <expr>` alone lets tsrs infer
    // a return-only type parameter (`genNoInfer<T>(): T`) from
    // `T`, checking vacuously. Emit an independent probe const
    // (`__togi_bprobe_N`, read back after the shadow run) beside
    // the contextual bound const: when the probe type is
    // top-level `unknown`, no inference site pinned the generic,
    // so the boundary is diagnosed in `run()` instead. Structured
    // probe types (e.g. `Promise<unknown>` from `new Promise`)
    // keep the contextual check, which still propagates `T` into
    // callback inference sites.
    let _ = write!(self.text, "const __togi_bprobe_{index} = ");
    let cp = self.checkpoint();
    if !self.emit_expr(emit_id) {
      self.rollback(cp);
      self.emit_arg(emit_id);
    }
    self.text.push_str("; ");
    let bound_start = self.text.len();
    let _ = write!(self.text, "const __togi_bound_{index}: {target_text} = ");
    let cp = self.checkpoint();
    if !self.emit_expr(emit_id) {
      self.rollback(cp);
      self.emit_arg(emit_id);
    }
    self.record(bound_start, self.ctx.range(value));
  }

  /// The concrete enclosing-function return type `value` must be
  /// boundary-checked against, when `value` is extern-typed (the
  /// same gate as detached boundary interactions).
  fn boundary_return_ty(&self, value: ExprId) -> Option<Type> {
    let ty = self.return_ty.clone()?;
    if is_concrete(&ty) && self.checker.externish(self.ctx_index, value) {
      Some(ty)
    } else {
      None
    }
  }

  /// Emits `const __togi_ret_N: <T> = <value>;\n`, covering the
  /// declaration with a span mapped to `value` so tsrs's `TS2322`
  /// (pointed at the declaration name) lands on the value.
  fn emit_typed_const(&mut self, value: ExprId, ty: &Type) {
    let index = self.bound_counter;
    self.bound_counter += 1;
    let ty_text = self.checker.ts_type(ty, &[], false);
    let start = self.text.len();
    let _ = write!(self.text, "const __togi_ret_{index}: {ty_text} = ");
    self.specialize_promise(value, ty);
    self.emit_arg(value);
    self.record(start, self.ctx.range(value));
    self.text.push_str(";\n");
  }

  /// Emits a `return` statement, through a typed boundary const
  /// when the enclosing function's declared return type applies.
  fn emit_return_statement(&mut self, value: ExprId) {
    if let Some(ty) = self.boundary_return_ty(value) {
      self.emit_typed_const(value, &ty);
      let index = self.bound_counter - 1;
      let _ = writeln!(self.text, "return __togi_ret_{index};");
    } else {
      self.text.push_str("return ");
      self.emit_arg(value);
      self.text.push_str(";\n");
    }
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
    // An `as` cast lowers to its argument (ADR-0004), so the cast
    // is forwarded here instead of in the expression match: the
    // shadow program sees `(argument as unknown as T)` with the
    // cast's asserted type (G3(a)). The `unknown` hop keeps a
    // user-asserted cast from tripping TS2352's overlap test,
    // while a wrong asserted type still fails assignability.
    let result = if let Some((ty_text, range)) = self.cast_type_text(id) {
      let cp = self.checkpoint();
      let start = self.text.len();
      self.text.push('(');
      if self.emit_expr_inner(id) {
        let _ = write!(self.text, " as unknown as {ty_text})");
        self.record(start, range);
        true
      } else {
        self.rollback(cp);
        false
      }
    } else {
      self.emit_expr_inner(id)
    };
    self.depth -= 1;
    result
  }

  /// Emits `if (<cond>) { … } else { … }` as one statement so tsrs
  /// narrows discriminated unions / nullable values inside the
  /// branches exactly as in the source. The condition must emit
  /// strictly; branch contents fall back per-statement via
  /// [`Self::emit_arg`] where possible.
  /// With the return-position type applied to branch tails (see
  /// [`InteractionKind::If`](super::InteractionKind)).
  pub(super) fn emit_if_statement_ret(&mut self, id: ExprId, ret: Option<Type>) -> bool {
    let Some(Expr::If {
      condition,
      then_branch,
      else_branch,
    }) = self.ctx.body.exprs.get(id.index()).cloned()
    else {
      return false;
    };
    let condition_expr = match condition {
      IfCondition::Expr(expr) => expr,
      IfCondition::Let { .. } => return false,
    };
    let cp = self.checkpoint();
    self.text.push_str("if (");
    if !self.emit_expr(condition_expr) {
      self.rollback(cp);
      return false;
    }
    self.text.push_str(") ");
    if !self.emit_branch_ret(then_branch, ret.clone()) {
      self.rollback(cp);
      return false;
    }
    if let Some(else_branch) = else_branch {
      self.text.push_str(" else ");
      if !self.emit_branch_ret(else_branch, ret) {
        self.rollback(cp);
        return false;
      }
    }
    true
  }

  /// Detached fallback for an `if` whose condition cannot be
  /// spelled: emits both branches' contents without the guard.
  pub(super) fn emit_if_branches_detached(&mut self, id: ExprId) -> bool {
    let Some(Expr::If {
      then_branch,
      else_branch,
      ..
    }) = self.ctx.body.exprs.get(id.index()).cloned()
    else {
      return false;
    };
    let then_ok = self.emit_branch(then_branch);
    let else_ok = else_branch.is_none_or(|branch| self.emit_branch(branch));
    then_ok && else_ok
  }

  /// Emits one branch body: a block becomes `{ statements }`, a
  /// nested `if` stays bare, anything else becomes a one-statement
  /// block (its tail value discarded, as shadow bodies are).
  pub(super) fn emit_branch(&mut self, id: ExprId) -> bool {
    self.emit_branch_ret(id, None)
  }

  /// `emit_branch` with the return-position type applied to the
  /// branch tail.
  pub(super) fn emit_branch_ret(&mut self, id: ExprId, ret: Option<Type>) -> bool {
    match self.ctx.body.exprs.get(id.index()).cloned() {
      Some(Expr::Block { statements, tail }) => {
        self.text.push_str("{ ");
        let ok = self.emit_statements_ret(&statements, tail, ret);
        self.text.push_str(" }");
        ok
      },
      Some(Expr::If { .. }) => self.emit_if_statement_ret(id, ret),
      Some(_) => {
        self.text.push_str("{ ");
        let ok = match ret.filter(is_concrete) {
          Some(ty)
            if self.checker.externish(self.ctx_index, id)
              && !matches!(self.ctx.body.exprs.get(id.index()), Some(Expr::Return(_))) =>
          {
            self.emit_typed_const(id, &ty);
            true
          },
          _ => self.emit_expr_statement(id),
        };
        self.text.push_str(" }");
        ok
      },
      None => false,
    }
  }

  /// Emits a statement sequence (plus the block tail as a final
  /// expression statement) inside a fresh scope for `let`s.
  /// `emit_statements` with a return-position tail: the tail is
  /// emitted through a typed boundary const when it is extern-typed
  /// and `ret` is concrete (control-flow tails keep their shape and
  /// inherit `ret` instead). Block-local names leave `decl_names`
  /// on exit, so sibling branches may redeclare the same `let`.
  pub(super) fn emit_statements_ret(
    &mut self,
    statements: &[Statement],
    tail: Option<ExprId>,
    ret: Option<Type>,
  ) -> bool {
    self.scopes.push(FxHashSet::default());
    let mut ok = true;
    for statement in statements {
      if !self.emit_statement(statement) {
        ok = false;
        break;
      }
    }
    if ok && let Some(tail) = tail {
      let control_flow = matches!(
        self.ctx.body.exprs.get(tail.index()),
        Some(Expr::If { .. } | Expr::Block { .. } | Expr::Return(_))
      );
      match ret.clone().filter(is_concrete) {
        Some(ty) if !control_flow && self.checker.externish(self.ctx_index, tail) => {
          self.emit_typed_const(tail, &ty);
        },
        _ => ok = self.emit_expr_statement_ret(tail, ret),
      }
    }
    let scope = self.scopes.pop().unwrap_or_default();
    for name in &scope {
      self.decl_names.remove(name);
    }
    ok
  }

  pub(super) fn emit_statement(&mut self, statement: &Statement) -> bool {
    match statement {
      Statement::Let {
        pattern,
        init,
        else_block,
        ..
      } => self.emit_let_statement(*pattern, *init, else_block.is_some()),
      Statement::Assign {
        target,
        operator,
        value,
      } => {
        let cp = self.checkpoint();
        let target_start = self.text.len();
        if !self.emit_expr(*target) {
          self.rollback(cp);
          return false;
        }
        let target_end = self.text.len();
        let op = match operator {
          None
          | Some(
            BinaryOp::LessThan
            | BinaryOp::GreaterThan
            | BinaryOp::LessOrEqual
            | BinaryOp::GreaterOrEqual
            | BinaryOp::Equal
            | BinaryOp::NotEqual
            | BinaryOp::And
            | BinaryOp::Or,
          ) => "=",
          Some(BinaryOp::Add) => "+=",
          Some(BinaryOp::Subtract) => "-=",
          Some(BinaryOp::Multiply) => "*=",
          Some(BinaryOp::Divide) => "/=",
          Some(BinaryOp::Remainder) => "%=",
          Some(BinaryOp::Power) => "**=",
        };
        self.text.push(' ');
        self.text.push_str(op);
        self.text.push(' ');
        self.emit_arg(*value);
        // As in the detached assign interaction: map the target's
        // shadow range (where tsrs points TS2322) to the value.
        let range = self.ctx.range(*value);
        self.spans.push((target_start, target_end, range));
        self.text.push_str(";\n");
        true
      },
      Statement::Expr(expr) => self.emit_expr_statement(*expr),
      Statement::Return(Some(expr)) => {
        self.emit_return_statement(*expr);
        true
      },
      Statement::Return(None) => {
        self.text.push_str("return;\n");
        true
      },
      Statement::Break => {
        self.text.push_str("break;\n");
        true
      },
      Statement::Continue => {
        self.text.push_str("continue;\n");
        true
      },
      Statement::LocalFn { name, definition } if is_ident(name) => {
        if let Some(scope) = self.scopes.last_mut() {
          scope.insert(name.clone());
        }
        self.text.push_str("const ");
        self.text.push_str(name);
        self.text.push_str(" = ");
        self.emit_arg(*definition);
        self.text.push_str(";\n");
        true
      },
      Statement::For {
        pattern,
        iterable,
        body,
      } => self.emit_for_statement(*pattern, iterable, *body),
      Statement::While { condition, body } => {
        self.text.push_str("while (");
        match condition {
          IfCondition::Expr(expr) =>
            if !self.emit_expr(*expr) {
              return false;
            },
          IfCondition::Let { .. } => self.text.push_str("true"),
        }
        self.text.push_str(") ");
        self.emit_branch(*body)
      },
      Statement::LocalFn { .. } | Statement::Unsupported { .. } => {
        self.text.push_str(";\n");
        true
      },
    }
  }

  fn emit_let_statement(&mut self, pattern: PatternId, init: ExprId, has_else: bool) -> bool {
    if has_else {
      return false;
    }
    let name = match self.ctx.body.patterns.get(pattern.index()) {
      Some(togi_hir::Pattern::Bind { name, .. } | togi_hir::Pattern::Identifier { name, .. })
        if is_ident(name) && !name.starts_with('$') =>
        name.clone(),
      _ => {
        // Destructuring: check the initializer only; field uses
        // declare themselves from their binding types.
        self.emit_arg(init);
        self.text.push_str(";\n");
        return true;
      },
    };
    if self.decl_names.contains(&name) {
      self.emit_arg(init);
      self.text.push_str(";\n");
      return true;
    }
    self.decl_names.insert(name.clone());
    if let Some(scope) = self.scopes.last_mut() {
      scope.insert(name.clone());
    }
    // Typed boundary for `let name: T = <extern init>`: annotate
    // with the binding's concrete type so tsrs checks the binding
    // (`let`, not `const`, so `let mut` assignments stay legal).
    let binding_ty = self
      .ctx
      .types
      .bindings
      .iter()
      .find(|binding| binding.pattern == pattern)
      .filter(|binding| is_concrete(&binding.ty) && self.checker.externish(self.ctx_index, init))
      .map(|binding| binding.ty.clone());
    let annotation = binding_ty
      .as_ref()
      .map(|ty| self.checker.ts_type(ty, &[], false));
    if let Some(ty) = &binding_ty {
      self.specialize_promise(init, ty);
    }
    let start = self.text.len();
    self.text.push_str("let ");
    self.text.push_str(&name);
    if let Some(annotation) = &annotation {
      self.text.push_str(": ");
      self.text.push_str(annotation);
    }
    self.text.push_str(" = ");
    self.emit_arg(init);
    if annotation.is_some() {
      self.record(start, self.ctx.range(init));
    }
    self.text.push_str(";\n");
    true
  }

  fn emit_for_statement(
    &mut self,
    pattern: PatternId,
    iterable: &ForIterable,
    body: ExprId,
  ) -> bool {
    let name = match self.ctx.body.patterns.get(pattern.index()) {
      Some(togi_hir::Pattern::Bind { name, .. } | togi_hir::Pattern::Identifier { name, .. })
        if is_ident(name) =>
        name.clone(),
      _ => return self.emit_branch(body),
    };
    self.text.push_str("for (const ");
    self.text.push_str(&name);
    self.text.push_str(" of ");
    match iterable {
      ForIterable::Expr(expr) => self.emit_arg(*expr),
      ForIterable::Range { .. } => self.text.push_str("(undefined as any)"),
    }
    self.text.push_str(") ");
    let mut scope = FxHashSet::default();
    scope.insert(name);
    self.scopes.push(scope);
    let ok = self.emit_branch(body);
    self.scopes.pop();
    ok
  }

  /// One expression as a statement: control-flow expressions keep
  /// their shape, everything else is an argument-style emission
  /// (typed placeholder on failure) discarded with `;`.
  pub(super) fn emit_expr_statement(&mut self, id: ExprId) -> bool {
    self.emit_expr_statement_ret(id, None)
  }

  /// `emit_expr_statement` with a return-position type inherited
  /// by nested `if`/block tails.
  pub(super) fn emit_expr_statement_ret(&mut self, id: ExprId, ret: Option<Type>) -> bool {
    match self.ctx.body.exprs.get(id.index()).cloned() {
      Some(Expr::If { .. }) => self.emit_if_statement_ret(id, ret),
      Some(Expr::Block { statements, tail }) => {
        self.text.push_str("{ ");
        let ok = self.emit_statements_ret(&statements, tail, ret);
        self.text.push_str(" }\n");
        ok
      },
      Some(Expr::Return(Some(inner))) => {
        self.emit_return_statement(inner);
        true
      },
      Some(Expr::Return(None)) => {
        self.text.push_str("return;\n");
        true
      },
      Some(Expr::Break) => {
        self.text.push_str("break;\n");
        true
      },
      Some(Expr::Continue) => {
        self.text.push_str("continue;\n");
        true
      },
      _ => {
        self.emit_arg(id);
        self.text.push_str(";\n");
        true
      },
    }
  }

  /// Best-effort detached emission used when a sequence cannot be
  /// spelled as a whole: each statement's main expressions are
  /// still type-checked, just without enclosing control flow.
  pub(super) fn emit_statement_fallback(&mut self, statement: &Statement) {
    match statement {
      Statement::Let { init, .. } | Statement::Expr(init) => self.emit_arg(*init),
      Statement::Assign { target, value, .. } => {
        self.emit_arg(*target);
        self.text.push_str(" = ");
        self.emit_arg(*value);
      },
      Statement::Return(Some(expr)) => {
        self.text.push_str("return ");
        self.emit_arg(*expr);
      },
      Statement::Return(None) | Statement::Break | Statement::Continue => {
        self.text.push_str("return");
      },
      Statement::LocalFn { definition, .. } => self.emit_arg(*definition),
      Statement::For { iterable, body, .. } => {
        if let togi_hir::ForIterable::Expr(expr) = iterable {
          self.emit_arg(*expr);
        }
        self.emit_arg(*body);
      },
      Statement::While { condition, body } => {
        if let IfCondition::Expr(expr) = condition {
          self.emit_arg(*expr);
        }
        self.emit_arg(*body);
      },
      Statement::Unsupported { .. } => {},
    }
    self.text.push_str(";\n");
  }
}
