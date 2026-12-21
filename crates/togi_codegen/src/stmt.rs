use oxc_allocator::ArenaVec;
use oxc_ast::ast::{
  Argument,
  ArrayExpressionElement,
  AssignmentOperator,
  AssignmentTarget,
  BindingPattern,
  Expression,
  FunctionBody,
  IdentifierReference,
  ObjectPropertyKind,
  SimpleAssignmentTarget,
  SpreadElement,
  Statement,
  UnaryOperator,
  VariableDeclarationKind,
};
use oxc_span::{SPAN, Span};
use togi_hir::{
  self,
  Body,
  BodySourceMap,
  Expr,
  ExprId,
  Pattern,
  PatternId,
  Statement as HirStatement,
};

use crate::{
  effects::handle::HandleParts,
  emitter::{Emitter, assignment_operator, span_of},
  expr::{
    intrinsic::IntrinsicParts,
    match_expr::MatchParts,
    value::{IfParts, ValueTarget},
  },
};

/// The shallow-copy shape emitted when a collection or record value
/// is bound or plain-assigned from an existing binding/member
/// (ADR-0006).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CollectionClone {
  Array,
  Map,
  Set,
  /// A plain-object record (`{...r}`): an anonymous record type or a
  /// struct (never a one-field newtype, whose value is its payload).
  Record,
}

impl<'a> Emitter<'a> {
  pub fn variable_statement(
    &self,
    span: Span,
    kind: VariableDeclarationKind,
    js_name: &str,
    init: Option<Expression<'a>>,
  ) -> Statement<'a> {
    let binding = BindingPattern::new_binding_identifier(span, self.ident(js_name), &self.builder);
    let mut declarations = ArenaVec::new_in(&self.builder);
    declarations.push(oxc_ast::ast::VariableDeclarator::new(
      span,
      binding,
      None,
      init,
      false,
      &self.builder,
    ));
    Statement::new_variable_declaration(span, kind, declarations, false, &self.builder)
  }

  pub fn declare_temp(&self, span: Span, js_name: &str) -> Statement<'a> {
    self.variable_statement(span, VariableDeclarationKind::Let, js_name, None)
  }

  pub fn expr_statement(&self, span: Span, expr: Expression<'a>) -> Statement<'a> {
    Statement::new_expression_statement(span, expr, &self.builder)
  }

  pub fn assign_to(&self, span: Span, js_name: &str, value: Expression<'a>) -> Statement<'a> {
    let target = AssignmentTarget::from(SimpleAssignmentTarget::AssignmentTargetIdentifier(
      IdentifierReference::boxed(span, self.ident(js_name), &self.builder),
    ));
    self.expr_statement(
      span,
      Expression::new_assignment_expression(
        span,
        AssignmentOperator::Assign,
        target,
        value,
        &self.builder,
      ),
    )
  }

  /// A boxed block statement body (a `try` block or `catch` clause
  /// body, which take the block directly rather than as a statement).
  pub fn block_boxed(
    &self,
    span: Span,
    statements: Vec<Statement<'a>>,
  ) -> oxc_allocator::ArenaBox<'a, oxc_ast::ast::BlockStatement<'a>> {
    let mut body = ArenaVec::new_in(&self.builder);
    for statement in statements {
      body.push(statement);
    }
    oxc_ast::ast::BlockStatement::boxed(span, body, &self.builder)
  }

  pub fn block_statement(&self, span: Span, statements: Vec<Statement<'a>>) -> Statement<'a> {
    let mut body = ArenaVec::new_in(&self.builder);
    for statement in statements {
      body.push(statement);
    }
    Statement::new_block_statement(span, body, &self.builder)
  }

  /// The `else` counterpart of a branch's statements: a branch that is
  /// a single `if` stays an `if`, so chains print as `else if` rather
  /// than `else { if … }`; anything else keeps its block. A single
  /// statement carries no hoisted declarations (those would precede
  /// the `if` in the branch sink), so unwrapping cannot change which
  /// scope a declaration lands in.
  pub fn else_statement(&self, span: Span, mut statements: Vec<Statement<'a>>) -> Statement<'a> {
    if let [Statement::IfStatement(_)] = statements.as_slice() {
      return statements
        .pop()
        .expect("else_statement unwraps a verified single statement");
    }
    self.block_statement(span, statements)
  }

  pub fn function_body_boxed(
    &self,
    span: Span,
    statements: Vec<Statement<'a>>,
  ) -> oxc_allocator::ArenaBox<'a, FunctionBody<'a>> {
    let mut body = ArenaVec::new_in(&self.builder);
    for statement in statements {
      body.push(statement);
    }
    FunctionBody::boxed(span, ArenaVec::new_in(&self.builder), body, &self.builder)
  }

  pub fn lower_statement_into(
    &mut self,
    body: &Body,
    map: &BodySourceMap,
    stmt: &HirStatement,
    sink: &mut Vec<Statement<'a>>,
  ) {
    match stmt {
      HirStatement::LocalFn { name, definition } => {
        let (name, definition) = (name.clone(), *definition);
        self.emit_local_fn(&name, definition, body, map, sink);
      },
      HirStatement::Let {
        pattern,
        init,
        else_block,
        ..
      } => {
        let (pattern, init, else_block) = (*pattern, *init, *else_block);
        self.lower_let_into(pattern, init, else_block, body, map, sink);
      },
      HirStatement::Assign {
        target,
        operator,
        value,
      } => {
        let (target, operator, value) = (*target, *operator, *value);
        let span = span_of(map.expr_range(target));
        let lowered_target = self.lower_expr(body, map, target, sink);
        let target = self.assignment_target(span, lowered_target);
        // Value semantics (ADR-0006): a plain `b = a` of a
        // collection read from an existing binding/member copies.
        let value_id = value;
        let value = self.lower_expr(body, map, value, sink);
        let value = if operator.is_none() {
          self.maybe_clone_collection(body, span, value_id, value)
        } else {
          value
        };
        sink.push(self.expr_statement(
          span,
          Expression::new_assignment_expression(
            span,
            assignment_operator(operator),
            target,
            value,
            &self.builder,
          ),
        ));
      },
      HirStatement::Expr(expr) => {
        let expr = *expr;
        self.lower_expr_statement_into(expr, body, map, sink);
      },
      HirStatement::Return(value) => {
        if self.tco.is_some()
          && let Some(value) = value
          && matches!(
            body.expr(*value),
            Expr::Call { .. }
              | Expr::Return(_)
              | Expr::If { .. }
              | Expr::Match { .. }
              | Expr::Block { .. }
              | Expr::Unsafe(_)
          )
        {
          self.emit_value_to(*value, ValueTarget::Return, body, map, sink);
        } else {
          let argument = value.map(|value| {
            let lowered = self.lower_expr(body, map, value, sink);
            self.maybe_clone_collection(body, span_of(map.expr_range(value)), value, lowered)
          });
          self.emit_return_into(SPAN, argument, body, map, sink);
        }
      },
      HirStatement::Break => {
        sink.push(Statement::new_break_statement(SPAN, None, &self.builder));
      },
      HirStatement::Continue => {
        sink.push(Statement::new_continue_statement(SPAN, None, &self.builder));
      },
      HirStatement::For {
        pattern,
        iterable,
        body: loop_body,
      } => {
        let (pattern, iterable, loop_body) = (*pattern, iterable.clone(), *loop_body);
        self.lower_for_into(pattern, &iterable, loop_body, body, map, sink);
      },
      HirStatement::While {
        condition,
        body: loop_body,
      } => {
        let (condition, loop_body) = (*condition, *loop_body);
        self.lower_while_into(condition, loop_body, body, map, sink);
      },
      HirStatement::Unsupported { .. } => {
        sink.push(Statement::new_empty_statement(SPAN, &self.builder));
      },
    }
  }

  pub fn lower_expr_statement_into(
    &mut self,
    id: ExprId,
    body: &Body,
    map: &BodySourceMap,
    sink: &mut Vec<Statement<'a>>,
  ) {
    if self.emit_throw_for_never(body, map, id, sink) {
      return;
    }
    if self.is_never_statement_expr(body, id) {
      self.lower_expr(body, map, id, sink);
      return;
    }
    let span = span_of(map.expr_range(id));
    match body.expr(id).clone() {
      Expr::If {
        condition,
        then_branch,
        else_branch,
      } => {
        self.lower_if_statement(
          IfParts {
            condition,
            then_branch,
            else_branch,
            span,
          },
          body,
          map,
          sink,
        );
      },
      Expr::Match { subject, arms } => {
        self.lower_match_into(
          MatchParts {
            id,
            subject,
            arms: &arms,
            target: ValueTarget::Discard,
            span,
          },
          body,
          map,
          sink,
        );
      },
      Expr::Unsafe(block) => {
        self.push_inline_scope();
        self.emit_block_contents(body, map, block, sink, ValueTarget::Discard);
        self.pop_scope();
      },
      Expr::Block { .. } => {
        self.push_inline_scope();
        self.emit_block_contents(body, map, id, sink, ValueTarget::Discard);
        self.pop_scope();
      },
      Expr::Handle { expr, clauses } => {
        self.lower_handle_to(
          HandleParts {
            id,
            expr,
            clauses: &clauses,
            target: &ValueTarget::Discard,
          },
          body,
          map,
          sink,
        );
      },
      Expr::Try(argument) => {
        self.lower_try(argument, span, body, map, sink);
      },
      Expr::Propagate(argument) => {
        self.lower_propagate(id, argument, span, body, map, sink);
      },
      Expr::Call { callee, args, .. } if self.intrinsic_calls.contains_key(&id.0) => {
        if let Some(Expr::Member { object, name }) = body.exprs.get(callee.index()).cloned() {
          let _ = self.lower_intrinsic(
            IntrinsicParts {
              id,
              object,
              name: &name,
              args: &args,
              span,
            },
            body,
            map,
            sink,
          );
        }
      },
      _ => {
        let value = self.lower_expr(body, map, id, sink);
        sink.push(self.expr_statement(span, value));
      },
    }
  }

  /// The shallow-copy shape a collection value read at `id` needs
  /// on binding or plain assignment (value semantics, ADR-0006):
  /// only a name/member/index read (an existing value another
  /// binding may alias), never a fresh literal, `new`, or call —
  /// those are already unaliased. `None` for primitives and every
  /// other shape, keeping those paths zero-overhead.
  pub fn collection_clone_kind(&self, body: &Body, id: ExprId) -> Option<CollectionClone> {
    // `opt.unwrapOr(default)` / `res.unwrapOr(default)` returns the
    // payload itself, which may alias a caller's collection; a
    // binding of that result copies it like any other collection
    // read (ADR-0006).
    let is_unwrap_or = matches!(
      body.expr(id),
      Expr::Call { callee, .. } if matches!(
        body.exprs.get(callee.index()),
        Some(Expr::Member { name, .. }) if name == "unwrapOr"
      )
    );
    // A plain user-function call (`let b = id(a)`) may return its
    // argument (or a value aliasing it); binding the result copies
    // it so later mutation of the source cannot leak into `b`
    // (ADR-0006). Member calls (`JSON.stringify(x)`, methods) are
    // interop/fresh results and are left alone.
    let is_plain_call = matches!(
      body.expr(id),
      Expr::Call { callee, .. } if matches!(
        body.exprs.get(callee.index()),
        Some(Expr::Name(_))
      ) || matches!(
        body.exprs.get(callee.index()),
        // `Map::new()` / `Set::new()` are fresh built-ins, already
        // unaliased; every other path callee is a user function.
        Some(Expr::Path(segments))
          if !(segments.len() == 2
            && (segments[0] == "Map" || segments[0] == "Set")
            && segments[1] == "new")
      )
    );
    if !is_unwrap_or
      && !is_plain_call
      && !matches!(
        body.expr(id),
        Expr::Name(_) | Expr::Member { .. } | Expr::Index { .. }
      )
    {
      return None;
    }
    // A constructor call builds a fresh record/struct value, so it
    // is already unaliased (like a fresh literal); only a plain
    // function call may return an existing record.
    let is_ctor_call = matches!(
      body.expr(id),
      Expr::Call { callee, .. } if self.ctor_of_expr(*callee).is_some()
    );
    match self.expr_types.get(&id.0)?.data() {
      togi_types::TypeData::Array(_) => Some(CollectionClone::Array),
      togi_types::TypeData::Map(..) => Some(CollectionClone::Map),
      togi_types::TypeData::Set(_) => Some(CollectionClone::Set),
      _ if !is_ctor_call && self.type_is_plain_object_record(self.expr_types.get(&id.0)?) =>
        Some(CollectionClone::Record),
      _ => None,
    }
  }

  /// Whether `ty` is a plain-object record value at runtime: an
  /// anonymous record type, or a struct declaration in
  /// [`Self::plain_object_nominals`] (every struct except a one-field
  /// newtype, whose runtime value is its payload, not an object).
  /// Enums (unit variants are strings), core nominals (`Option`,
  /// `Result`, `Ref`), and extern values are not record-copied.
  pub fn type_is_plain_object_record(&self, ty: &togi_types::Type) -> bool {
    match ty.data() {
      togi_types::TypeData::Record { .. } => true,
      togi_types::TypeData::Nominal { decl, .. } => self
        .plain_object_nominals
        .contains(&(decl.module.clone(), decl.name.clone())),
      _ => false,
    }
  }

  /// Loads the plain-object struct declarations among the nominal
  /// types in the current body (the `load_eq_shapes` walk, without
  /// the `Eq` restriction): a `struct` whose runtime value is an
  /// object, i.e. not a one-field newtype.
  pub fn load_plain_object_nominals(&mut self, db: &dyn togi_db::Db) {
    use std::collections::BTreeSet;

    self.plain_object_nominals = BTreeSet::new();
    let mut queue: Vec<togi_types::DeclKey> = Vec::new();
    for ty in self.expr_types.values() {
      crate::derive::collect_nominals(ty, &mut queue, 0);
    }
    for ty in &self.body_param_types {
      crate::derive::collect_nominals(ty, &mut queue, 0);
    }
    // This module's own plain-object structs are classified too, so
    // a written same-module name resolves by identity even when the
    // nominal never appears in an expression type (handler-clause
    // parameters carry no resolved type at their seam).
    if let Some(file) = togi_db::package_file(db, self.package, self.from_path.clone()) {
      let tree = togi_hir::module_item_tree(db, file);
      for item in &tree.items {
        if let togi_hir::Item::Struct(item) = item
          && !(item.fields.len() == 1 && item.fields[0].name.is_none())
        {
          queue.push(togi_types::DeclKey::new(
            self.from_path.clone(),
            item.name.clone(),
          ));
        }
      }
    }
    let mut seen: BTreeSet<(String, String)> = BTreeSet::new();
    while let Some(decl) = queue.pop() {
      if decl.module == "core" || !seen.insert((decl.module.clone(), decl.name.clone())) {
        continue;
      }
      let Some(file) = togi_db::package_file(db, self.package, decl.module.clone()) else {
        continue;
      };
      let tree = togi_hir::module_item_tree(db, file);
      let is_plain_struct = tree.items.iter().any(|item| match item {
        togi_hir::Item::Struct(item) if item.name == decl.name =>
          !(item.fields.len() == 1 && item.fields[0].name.is_none()),
        _ => false,
      });
      if is_plain_struct {
        self
          .plain_object_nominals
          .insert((decl.module.clone(), decl.name));
      }
    }
  }

  /// Emits the shallow copy for [`CollectionClone`]: `[...xs]` for
  /// an `Array`, `new Map(xs)` / `new Set(xs)` for `Map`/`Set`, and
  /// `{...r}` for a record.
  pub fn clone_collection(
    &self,
    span: Span,
    kind: CollectionClone,
    value: Expression<'a>,
  ) -> Expression<'a> {
    match kind {
      CollectionClone::Record => {
        let mut properties = ArenaVec::new_in(&self.builder);
        properties.push(ObjectPropertyKind::SpreadProperty(SpreadElement::boxed(
          span,
          value,
          &self.builder,
        )));
        Expression::new_object_expression(span, properties, &self.builder)
      },
      CollectionClone::Array => {
        let mut elements = ArenaVec::new_in(&self.builder);
        elements.push(ArrayExpressionElement::new_spread_element(
          span,
          value,
          &self.builder,
        ));
        Expression::new_array_expression(span, elements, &self.builder)
      },
      CollectionClone::Map | CollectionClone::Set => {
        let ctor = match kind {
          CollectionClone::Map => "Map",
          CollectionClone::Set => "Set",
          CollectionClone::Array | CollectionClone::Record => {
            unreachable!("array and record handled above")
          },
        };
        let mut arguments = ArenaVec::new_in(&self.builder);
        arguments.push(Argument::from(value));
        Expression::new_new_expression(
          span,
          self.ident_expr(span, ctor),
          None,
          arguments,
          &self.builder,
        )
      },
    }
  }

  /// Applies [`Self::collection_clone_kind`] to an already-lowered
  /// value: clones when `id` reads an existing collection value,
  /// passes through otherwise.
  pub fn maybe_clone_collection(
    &self,
    body: &Body,
    span: Span,
    id: ExprId,
    value: Expression<'a>,
  ) -> Expression<'a> {
    match self.collection_clone_kind(body, id) {
      Some(kind) => self.clone_collection(span, kind, value),
      None => value,
    }
  }

  pub fn lower_let_into(
    &mut self,
    pattern: PatternId,
    init: ExprId,
    else_block: Option<ExprId>,
    body: &Body,
    map: &BodySourceMap,
    sink: &mut Vec<Statement<'a>>,
  ) {
    let pattern_span = span_of(map.pattern_range(pattern));
    let init_span = span_of(map.expr_range(init));
    match body.pattern(pattern).clone() {
      Pattern::Bind { name, mutable } | Pattern::Identifier { name, mutable }
        if name != "_" && !self.pattern_is_ctor(pattern) =>
      {
        let kind = if mutable {
          VariableDeclarationKind::Let
        } else {
          VariableDeclarationKind::Const
        };
        if self.is_pure(body, init, 0) {
          // Value semantics (ADR-0006): `let b = a` of a collection
          // read from an existing binding/member copies, so later
          // mutation of `a` cannot leak into `b`. Fresh literals
          // and primitives pass through untouched.
          let value = self.lower_expr(body, map, init, sink);
          let value = self.maybe_clone_collection(body, init_span, init, value);
          let js = self.bind_let_here(&name);
          sink.push(self.variable_statement(pattern_span, kind, &js, Some(value)));
        } else if self.direct_match_let_target(body, init, &name) {
          sink.push(self.declare_temp(init_span, &name));
          self.assign_expr_to(init, &name, body, map, sink);
          let js = self.bind_let_here(&name);
          if js != name {
            let value = self.ident_expr(init_span, &name);
            let value = self.maybe_clone_collection(body, init_span, init, value);
            sink.push(self.variable_statement(pattern_span, kind, &js, Some(value)));
          } else if let Some(clone_kind) = self.collection_clone_kind(body, init) {
            // The temp already carries the binding's name: copy the
            // (possibly aliasing) result in place.
            let cloned =
              self.clone_collection(init_span, clone_kind, self.ident_expr(init_span, &name));
            sink.push(self.assign_to(init_span, &name, cloned));
          }
        } else {
          let temp = self.fresh_temp();
          sink.push(self.declare_temp(init_span, &temp));
          self.assign_expr_to(init, &temp, body, map, sink);
          let js = self.bind_let_here(&name);
          let value = self.ident_expr(init_span, &temp);
          let value = self.maybe_clone_collection(body, init_span, init, value);
          sink.push(self.variable_statement(pattern_span, kind, &js, Some(value)));
        }
      },
      Pattern::Bind { .. } | Pattern::Identifier { .. } | Pattern::Wildcard => {
        let value = self.lower_expr(body, map, init, sink);
        sink.push(self.expr_statement(init_span, value));
      },
      _ => {
        let subject = if self.is_simple_name(body, init)
          && let Some(Expr::Name(init_name)) = body.exprs.get(init.index())
        {
          self.lookup(init_name)
        } else {
          let subject = self.fresh_temp();
          if self.is_pure(body, init, 0) {
            let value = self.lower_expr(body, map, init, sink);
            sink.push(self.variable_statement(
              init_span,
              VariableDeclarationKind::Const,
              &subject,
              Some(value),
            ));
          } else {
            sink.push(self.declare_temp(init_span, &subject));
            self.assign_expr_to(init, &subject, body, map, sink);
          }
          subject
        };
        let saved_decode_temps = std::mem::take(&mut self.decode_temps);
        {
          let mut path = Vec::new();
          self.declare_decode_temps(body, map, pattern, &subject, &mut path, sink);
        }
        if let Some(else_id) = else_block
          && let Some(test) = self.pattern_test(body, map, pattern, &subject, &mut Vec::new(), 0)
        {
          let negated = Expression::new_unary_expression(
            pattern_span,
            UnaryOperator::LogicalNot,
            test,
            &self.builder,
          );
          let mut else_sink = Vec::new();
          self.push_scope();
          self.emit_block_contents(body, map, else_id, &mut else_sink, ValueTarget::Discard);
          self.pop_scope();
          sink.push(Statement::new_if_statement(
            pattern_span,
            negated,
            self.block_statement(pattern_span, else_sink),
            None,
            &self.builder,
          ));
        }
        let mut path = Vec::new();
        self.emit_pattern_bindings(body, map, pattern, &subject, &mut path, sink);
        self.decode_temps = saved_decode_temps;
      },
    }
  }
}
