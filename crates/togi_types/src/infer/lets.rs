use super::{
  BTreeMap,
  Body,
  CallArg,
  Checker,
  Expr,
  ExprId,
  HirTypeId,
  IfCondition,
  IssueAt,
  Item,
  ItemId,
  PatternId,
  RecordField,
  Statement,
  Type,
  expr::JsConversion,
  pattern_names,
};

impl Checker<'_> {
  pub(super) fn process_let_stmt(
    &mut self,
    pattern: PatternId,
    init: ExprId,
    ty: Option<HirTypeId>,
    else_block: Option<ExprId>,
  ) {
    let annotation = ty.map(|ty_id| self.body_type(ty_id, false, IssueAt::BodyType(ty_id)));
    // Taint is decided against the bindings in effect before this
    // `let` (an alias chain reads the previous binding of a name),
    // while the binding indices it marks are those recorded by
    // the `bind_pattern` below.
    let taint = self.unsafe_taint_kind(init);
    // Genuine-extern provenance, decided against the same
    // pre-`let` bindings: a binding initialized from a member
    // access/call on a non-genuine receiver is itself
    // non-genuine, so extracting `g.take` into `let h` cannot
    // launder an as-cast allowance through `h(...)`.
    let genuine = self.init_genuine_extern(init);
    if let Some(else_id) = else_block {
      let _ = self.infer(else_id, Some(&Type::never()));
    }
    let subject = match &annotation {
      Some(ann) => {
        self.infer(init, Some(ann));
        ann.clone()
      },
      None => self.infer(init, None),
    };
    let before = self.bindings.len();
    self.bind_pattern(pattern, subject.clone());
    if let Some(kind) = taint {
      let names = pattern_names(&self.body, pattern);
      for (index, (bound, _, _)) in self.bindings.iter().enumerate().skip(before) {
        if names.iter().any(|name| name == bound) {
          self.unsafe_tainted_bindings.insert(index, kind);
        }
      }
    }
    if let Some(genuine) = genuine {
      let names = pattern_names(&self.body, pattern);
      for (index, (bound, _, _)) in self.bindings.iter().enumerate().skip(before) {
        if names.iter().any(|name| name == bound) {
          self.genuine_extern_bindings.insert(index, genuine);
        }
      }
    }
    if self.param_patterns.contains(&pattern) {
      self.check_refutable_parameter(pattern, &subject);
    }
  }

  /// The unchecked conversion an initializer derives from, when
  /// it is the `unsafe`-wrapped conversion path (or a closure or
  /// other value built from it inside the `unsafe` block), or a
  /// binding already tainted that way (ADR-0024).
  pub(super) fn unsafe_taint_kind(&mut self, init: ExprId) -> Option<JsConversion> {
    self.unsafe_taint_in(init, false, 0)
  }

  fn unsafe_taint_any(
    &mut self,
    ids: &[ExprId],
    in_unsafe: bool,
    depth: usize,
  ) -> Option<JsConversion> {
    for id in ids {
      if let Some(kind) = self.unsafe_taint_in(*id, in_unsafe, depth) {
        return Some(kind);
      }
    }
    None
  }

  #[allow(clippy::too_many_lines, reason = "one arm per expression kind")]
  pub(super) fn unsafe_taint_in(
    &mut self,
    id: ExprId,
    in_unsafe: bool,
    depth: usize,
  ) -> Option<JsConversion> {
    if depth > 256 {
      return None;
    }
    match self.body.exprs.get(id.index())?.clone() {
      Expr::Unsafe(inner) => self.unsafe_taint_in(inner, true, depth + 1),
      Expr::Path(_) => {
        let kind = self.js_conversion_kind(id)?;
        if in_unsafe && kind.is_unchecked() {
          Some(kind)
        } else {
          None
        }
      },
      Expr::Name(name) => self.unsafe_tainted_kind(&name),
      Expr::Closure { body, .. } => self.unsafe_taint_in(body, in_unsafe, depth + 1),
      Expr::Block { statements, tail } => {
        for statement in &statements {
          if let Some(kind) = self.unsafe_taint_in_statement(statement, in_unsafe, depth + 1) {
            return Some(kind);
          }
        }
        tail.and_then(|tail| self.unsafe_taint_in(tail, in_unsafe, depth + 1))
      },
      Expr::Call { callee, args, .. } => {
        if let Some(kind) = self.unsafe_taint_in(callee, in_unsafe, depth + 1) {
          return Some(kind);
        }
        if let Some(kind) = self.module_fn_return_taint(callee) {
          return Some(kind);
        }
        for arg in &args {
          let arg_id = match arg {
            CallArg::Positional(arg_id)
            | CallArg::Named { value: arg_id, .. }
            | CallArg::Spread(arg_id) => *arg_id,
          };
          if let Some(kind) = self.unsafe_taint_in(arg_id, in_unsafe, depth + 1) {
            return Some(kind);
          }
        }
        None
      },
      Expr::Binary { left, right, .. } | Expr::Pipe { left, right } =>
        self.unsafe_taint_any(&[left, right], in_unsafe, depth + 1),
      Expr::Range { start, end, .. } => self.unsafe_taint_any(&[start, end], in_unsafe, depth + 1),
      Expr::Unary { arg, .. }
      | Expr::Spread(arg)
      | Expr::Propagate(arg)
      | Expr::Try(arg)
      | Expr::Await(arg)
      | Expr::Member { object: arg, .. } => self.unsafe_taint_in(arg, in_unsafe, depth + 1),
      Expr::Index { object, index } =>
        self.unsafe_taint_any(&[object, index], in_unsafe, depth + 1),
      Expr::Array(elems) | Expr::Tuple(elems) =>
        self.unsafe_taint_any(&elems, in_unsafe, depth + 1),
      Expr::Record { fields } => {
        for field in &fields {
          let value = match field {
            RecordField::Field { value, .. } => *value,
            RecordField::Spread(spread) => *spread,
          };
          if let Some(kind) = self.unsafe_taint_in(value, in_unsafe, depth + 1) {
            return Some(kind);
          }
        }
        None
      },
      Expr::Template { exprs, .. } => self.unsafe_taint_any(&exprs, in_unsafe, depth + 1),
      Expr::If {
        condition,
        then_branch,
        else_branch,
      } => {
        let in_condition = match condition {
          IfCondition::Expr(cond) => self.unsafe_taint_in(cond, in_unsafe, depth + 1),
          IfCondition::Let { value, .. } => self.unsafe_taint_in(value, in_unsafe, depth + 1),
        };
        in_condition
          .or_else(|| self.unsafe_taint_in(then_branch, in_unsafe, depth + 1))
          .or_else(|| {
            else_branch.and_then(|else_id| self.unsafe_taint_in(else_id, in_unsafe, depth + 1))
          })
      },
      Expr::Match { subject, arms } => {
        if let Some(kind) = self.unsafe_taint_in(subject, in_unsafe, depth + 1) {
          return Some(kind);
        }
        for arm in arms {
          if let Some(guard) = arm.guard
            && let Some(kind) = self.unsafe_taint_in(guard, in_unsafe, depth + 1)
          {
            return Some(kind);
          }
          if let Some(kind) = self.unsafe_taint_in(arm.body, in_unsafe, depth + 1) {
            return Some(kind);
          }
        }
        None
      },
      Expr::Handle { expr, clauses } => {
        if let Some(kind) = self.unsafe_taint_in(expr, in_unsafe, depth + 1) {
          return Some(kind);
        }
        for clause in clauses {
          let body = match clause {
            togi_hir::HandlerClause::Operation { body, .. }
            | togi_hir::HandlerClause::Return { body, .. } => body,
          };
          if let Some(kind) = self.unsafe_taint_in(body, in_unsafe, depth + 1) {
            return Some(kind);
          }
        }
        None
      },
      Expr::New { callee, args } => self
        .unsafe_taint_in(callee, in_unsafe, depth + 1)
        .or_else(|| self.unsafe_taint_any(&args, in_unsafe, depth + 1)),
      Expr::Jsx {
        tag,
        attributes,
        children,
      } => {
        let in_tag = match tag {
          togi_hir::JsxTag::Component(tag_expr) =>
            self.unsafe_taint_in(tag_expr, in_unsafe, depth + 1),
          togi_hir::JsxTag::Intrinsic(_) | togi_hir::JsxTag::Fragment => None,
        };
        if let Some(kind) = in_tag {
          return Some(kind);
        }
        for attribute in attributes {
          if let Some(kind) = self.unsafe_taint_in(attribute.value(), in_unsafe, depth + 1) {
            return Some(kind);
          }
        }
        self.unsafe_taint_any(&children, in_unsafe, depth + 1)
      },
      Expr::Return(value) =>
        value.and_then(|value| self.unsafe_taint_in(value, in_unsafe, depth + 1)),
      _ => None,
    }
  }

  fn unsafe_taint_in_statement(
    &mut self,
    statement: &Statement,
    in_unsafe: bool,
    depth: usize,
  ) -> Option<JsConversion> {
    match statement {
      Statement::Let {
        init, else_block, ..
      } => self
        .unsafe_taint_in(*init, in_unsafe, depth)
        .or_else(|| else_block.and_then(|id| self.unsafe_taint_in(id, in_unsafe, depth))),
      Statement::Assign { target, value, .. } =>
        self.unsafe_taint_any(&[*target, *value], in_unsafe, depth),
      Statement::Expr(id)
      | Statement::Return(Some(id))
      | Statement::LocalFn { definition: id, .. } => self.unsafe_taint_in(*id, in_unsafe, depth),
      Statement::For { iterable, body, .. } => {
        let in_iterable = match iterable {
          togi_hir::ForIterable::Range { start, end, .. } =>
            self.unsafe_taint_any(&[*start, *end], in_unsafe, depth),
          togi_hir::ForIterable::Expr(id) => self.unsafe_taint_in(*id, in_unsafe, depth),
        };
        in_iterable.or_else(|| self.unsafe_taint_in(*body, in_unsafe, depth))
      },
      Statement::While { condition, body } => {
        let in_condition = match condition {
          IfCondition::Expr(id) => self.unsafe_taint_in(*id, in_unsafe, depth),
          IfCondition::Let { value, .. } => self.unsafe_taint_in(*value, in_unsafe, depth),
        };
        in_condition.or_else(|| self.unsafe_taint_in(*body, in_unsafe, depth))
      },
      Statement::Return(None)
      | Statement::Break
      | Statement::Continue
      | Statement::Unsupported { .. } => None,
    }
  }

  // Cross-body taint scan: module-level `let`s and same-module
  // functions returning an unchecked conversion cannot be seen
  // through this checker's scopes/bindings (they live in other
  // items' bodies), so they are scanned syntactically, tracking
  // sequential `let`/assignment updates within each scanned body.
  // `depth` bounds expression nesting within one body; `hop`
  // bounds crossings between bodies (cycles included).

  /// The unchecked-conversion kind a module-level `let name`
  /// binding derives from, when that binding (the last writer in
  /// source order) is tainted; `None` when it is clean or unbound.
  pub(super) fn module_binding_taint(&self, name: &str) -> Option<JsConversion> {
    self.module_binding_taint_depth(name, 0)
  }

  fn module_binding_taint_depth(&self, name: &str, hop: usize) -> Option<JsConversion> {
    if hop > 16 {
      return None;
    }
    for item in self.tree.items.iter().rev() {
      let Item::TopLevel(top) = item else {
        continue;
      };
      let body = togi_hir::function_body(self.db, self.file, top.id);
      for (index, statement) in body.statements.iter().enumerate().rev() {
        let writes = match statement {
          Statement::Let { pattern, .. } => pattern_names(&body, *pattern)
            .iter()
            .any(|bound| bound == name),
          Statement::Assign {
            target,
            operator: None,
            ..
          } => matches!(body.exprs.get(target.index()), Some(Expr::Name(bound)) if bound == name),
          _ => false,
        };
        if !writes {
          continue;
        }
        let mut locals: BTreeMap<String, Option<JsConversion>> = BTreeMap::new();
        for previous in &body.statements[.. index] {
          let _ = self.scan_stmt_taint(&body, previous, &mut locals, hop + 1);
        }
        return match statement {
          Statement::Let { init, .. } =>
            self.scan_expr_taint(&body, *init, false, &locals, 0, hop + 1),
          Statement::Assign { value, .. } =>
            self.scan_expr_taint(&body, *value, false, &locals, 0, hop + 1),
          _ => None,
        };
      }
    }
    None
  }

  /// Whether any module-level `let` binds `name` (clean or not).
  fn module_let_binds(&self, name: &str) -> bool {
    for item in &self.tree.items {
      let Item::TopLevel(top) = item else {
        continue;
      };
      let body = togi_hir::function_body(self.db, self.file, top.id);
      for statement in &body.statements {
        if let Statement::Let { pattern, .. } = statement
          && pattern_names(&body, *pattern)
            .iter()
            .any(|bound| bound == name)
        {
          return true;
        }
      }
    }
    false
  }

  /// The taint of calling the same-module function named by the
  /// (current-body) callee expression: its scan-visible return
  /// taint, when it is no local or module-`let` binding.
  fn module_fn_return_taint(&self, callee: ExprId) -> Option<JsConversion> {
    let Expr::Name(name) = self.body.exprs.get(callee.index())? else {
      return None;
    };
    let name = name.clone();
    if self.scopes.iter().any(|scope| scope.contains_key(&name)) {
      return None;
    }
    self.scan_named_fn_return(&name, 0)
  }

  /// The return taint of the same-module function `name`, when no
  /// module-level `let` shadows that name.
  fn scan_named_fn_return(&self, name: &str, hop: usize) -> Option<JsConversion> {
    if self.module_let_binds(name) {
      return None;
    }
    for item in &self.tree.items {
      if let Item::Function(fn_item) = item
        && fn_item.name == name
        && !fn_item.is_method()
      {
        return self.fn_return_taint_depth(fn_item.id, hop);
      }
    }
    None
  }

  /// Whether `item`'s body returns (tail or `return`) a value
  /// deriving from an `unsafe`-wrapped unchecked conversion.
  fn fn_return_taint_depth(&self, item: ItemId, hop: usize) -> Option<JsConversion> {
    if hop > 16 {
      return None;
    }
    let body = togi_hir::function_body(self.db, self.file, item);
    let mut locals: BTreeMap<String, Option<JsConversion>> = BTreeMap::new();
    for param in &body.params {
      locals.insert(param.name.clone(), None);
      if let Some(pattern) = param.pattern {
        for bound in pattern_names(&body, pattern) {
          locals.insert(bound, None);
        }
      }
    }
    let mut escaped = None;
    for statement in &body.statements {
      if escaped.is_none() {
        escaped = self.scan_stmt_taint(&body, statement, &mut locals, hop + 1);
      }
    }
    if let Some(kind) = escaped {
      return Some(kind);
    }
    body
      .tail
      .and_then(|tail| self.scan_expr_taint(&body, tail, false, &locals, 0, hop + 1))
  }

  /// Sequential-scan one statement of another body: `let` and
  /// plain-name assignment update `locals` (set/clear), a tainted
  /// member/index store taints its root binding, and a `return`
  /// value's taint is reported.
  fn scan_stmt_taint(
    &self,
    body: &Body,
    statement: &Statement,
    locals: &mut BTreeMap<String, Option<JsConversion>>,
    hop: usize,
  ) -> Option<JsConversion> {
    match statement {
      Statement::Let { pattern, init, .. } => {
        let taint = self.scan_expr_taint(body, *init, false, locals, 0, hop);
        for bound in pattern_names(body, *pattern) {
          locals.insert(bound, taint);
        }
        None
      },
      Statement::Assign {
        target,
        operator,
        value,
      } => {
        let taint = self.scan_expr_taint(body, *value, false, locals, 0, hop);
        match body.exprs.get(target.index()).cloned() {
          Some(Expr::Name(name)) => {
            let effective = if operator.is_some() {
              locals.get(&name).copied().flatten().or(taint)
            } else {
              taint
            };
            locals.insert(name, effective);
          },
          Some(Expr::Member { .. } | Expr::Index { .. }) => {
            if let Some(kind) = taint
              && let Some(root) = scan_root_name(body, *target)
            {
              locals.insert(root, Some(kind));
            }
          },
          _ => {},
        }
        None
      },
      Statement::Expr(id) => {
        let _ = self.scan_expr_taint(body, *id, false, locals, 0, hop);
        None
      },
      Statement::Return(value) =>
        value.and_then(|id| self.scan_expr_taint(body, id, false, locals, 0, hop)),
      Statement::LocalFn { name, definition } => {
        let taint = self.scan_expr_taint(body, *definition, false, locals, 0, hop);
        locals.insert(name.clone(), taint);
        None
      },
      Statement::For {
        pattern,
        iterable,
        body: loop_body,
      } => {
        let elem = match iterable {
          togi_hir::ForIterable::Range { start, end, .. } => self
            .scan_expr_taint(body, *start, false, locals, 0, hop)
            .or_else(|| self.scan_expr_taint(body, *end, false, locals, 0, hop)),
          togi_hir::ForIterable::Expr(id) => self.scan_expr_taint(body, *id, false, locals, 0, hop),
        };
        let mut inner = locals.clone();
        for bound in pattern_names(body, *pattern) {
          inner.insert(bound, elem);
        }
        self.scan_expr_taint(body, *loop_body, false, &inner, 0, hop)
      },
      Statement::While {
        condition,
        body: loop_body,
      } => {
        let mut inner = locals.clone();
        match condition {
          IfCondition::Expr(id) => {
            let _ = self.scan_expr_taint(body, *id, false, &inner, 0, hop);
          },
          IfCondition::Let { pattern, value } => {
            let taint = self.scan_expr_taint(body, *value, false, &inner, 0, hop);
            for bound in pattern_names(body, *pattern) {
              inner.insert(bound, taint);
            }
          },
        }
        self.scan_expr_taint(body, *loop_body, false, &inner, 0, hop)
      },
      Statement::Break | Statement::Continue | Statement::Unsupported { .. } => None,
    }
  }

  /// Whether expression `id` of another body derives from an
  /// `unsafe`-wrapped unchecked conversion, given the sequential
  /// local taints in `locals` (a present clean entry shadows
  /// module bindings; an absent name falls back to them).
  #[allow(clippy::too_many_lines, reason = "one arm per expression kind")]
  fn scan_expr_taint(
    &self,
    body: &Body,
    id: ExprId,
    in_unsafe: bool,
    locals: &BTreeMap<String, Option<JsConversion>>,
    depth: usize,
    hop: usize,
  ) -> Option<JsConversion> {
    if depth > 256 {
      return None;
    }
    let scan = |this: &Self, id: ExprId, locals: &BTreeMap<String, Option<JsConversion>>| {
      this.scan_expr_taint(body, id, in_unsafe, locals, depth + 1, hop)
    };
    match body.exprs.get(id.index())?.clone() {
      Expr::Unsafe(inner) => self.scan_expr_taint(body, inner, true, locals, depth + 1, hop),
      Expr::Path(segments) => {
        let kind = syntactic_js_conversion(&segments)?;
        if in_unsafe && kind.is_unchecked() {
          Some(kind)
        } else {
          None
        }
      },
      Expr::Name(name) => locals.get(&name).map_or_else(
        || self.module_binding_taint_depth(&name, hop + 1),
        |taint| *taint,
      ),
      Expr::Closure {
        params,
        body: inner_body,
        ..
      } => {
        let mut inner = locals.clone();
        for param in &params {
          inner.insert(param.name.clone(), None);
          if let Some(pattern) = param.pattern {
            for bound in pattern_names(body, pattern) {
              inner.insert(bound, None);
            }
          }
        }
        self.scan_expr_taint(body, inner_body, in_unsafe, &inner, depth + 1, hop)
      },
      Expr::Block { statements, tail } => {
        let mut inner = locals.clone();
        let mut escaped = None;
        for statement in &statements {
          if escaped.is_none() {
            escaped = self.scan_stmt_taint(body, statement, &mut inner, hop);
          }
        }
        escaped.or_else(|| {
          tail.and_then(|tail| self.scan_expr_taint(body, tail, in_unsafe, &inner, depth + 1, hop))
        })
      },
      Expr::Call { callee, args, .. } => {
        if let Some(kind) = scan(self, callee, locals) {
          return Some(kind);
        }
        if let Some(Expr::Name(name)) = body.exprs.get(callee.index()).cloned()
          && !locals.contains_key(&name)
          && let Some(kind) = self.scan_named_fn_return(&name, hop + 1)
        {
          return Some(kind);
        }
        for arg in &args {
          let arg_id = match arg {
            CallArg::Positional(arg_id)
            | CallArg::Named { value: arg_id, .. }
            | CallArg::Spread(arg_id) => *arg_id,
          };
          if let Some(kind) = scan(self, arg_id, locals) {
            return Some(kind);
          }
        }
        None
      },
      Expr::Binary { left, right, .. } | Expr::Pipe { left, right } =>
        scan(self, left, locals).or_else(|| scan(self, right, locals)),
      Expr::Range { start, end, .. } =>
        scan(self, start, locals).or_else(|| scan(self, end, locals)),
      Expr::Unary { arg, .. }
      | Expr::Spread(arg)
      | Expr::Propagate(arg)
      | Expr::Try(arg)
      | Expr::Await(arg)
      | Expr::Member { object: arg, .. } => scan(self, arg, locals),
      Expr::Index { object, index } =>
        scan(self, object, locals).or_else(|| scan(self, index, locals)),
      Expr::Array(elems) | Expr::Tuple(elems) =>
        elems.iter().find_map(|elem| scan(self, *elem, locals)),
      Expr::Record { fields } => {
        for field in &fields {
          let value = match field {
            RecordField::Field { value, .. } => *value,
            RecordField::Spread(spread) => *spread,
          };
          if let Some(kind) = scan(self, value, locals) {
            return Some(kind);
          }
        }
        None
      },
      Expr::Template { exprs, .. } => exprs.iter().find_map(|expr| scan(self, *expr, locals)),
      Expr::If {
        condition,
        then_branch,
        else_branch,
      } => {
        let mut cond_locals = locals.clone();
        let in_condition = match condition {
          IfCondition::Expr(cond) => scan(self, cond, locals),
          IfCondition::Let { pattern, value } => {
            let taint = scan(self, value, locals);
            for bound in pattern_names(body, pattern) {
              cond_locals.insert(bound, taint);
            }
            taint
          },
        };
        in_condition
          .or_else(|| scan(self, then_branch, &cond_locals))
          .or_else(|| else_branch.and_then(|else_id| scan(self, else_id, &cond_locals)))
      },
      Expr::Match { subject, arms } => {
        if let Some(kind) = scan(self, subject, locals) {
          return Some(kind);
        }
        for arm in &arms {
          let mut inner = locals.clone();
          for bound in pattern_names(body, arm.pattern) {
            inner.insert(bound, None);
          }
          if let Some(guard) = arm.guard
            && let Some(kind) = scan(self, guard, &inner)
          {
            return Some(kind);
          }
          if let Some(kind) = scan(self, arm.body, &inner) {
            return Some(kind);
          }
        }
        None
      },
      Expr::Handle { expr, clauses } => {
        if let Some(kind) = scan(self, expr, locals) {
          return Some(kind);
        }
        for clause in &clauses {
          let clause_body = match clause {
            togi_hir::HandlerClause::Operation { body, .. }
            | togi_hir::HandlerClause::Return { body, .. } => *body,
          };
          if let Some(kind) = scan(self, clause_body, locals) {
            return Some(kind);
          }
        }
        None
      },
      Expr::New { callee, args } =>
        scan(self, callee, locals).or_else(|| args.iter().find_map(|arg| scan(self, *arg, locals))),
      Expr::Jsx {
        tag,
        attributes,
        children,
      } => {
        let in_tag = match tag {
          togi_hir::JsxTag::Component(tag_expr) => scan(self, tag_expr, locals),
          togi_hir::JsxTag::Intrinsic(_) | togi_hir::JsxTag::Fragment => None,
        };
        if let Some(kind) = in_tag {
          return Some(kind);
        }
        for attribute in &attributes {
          if let Some(kind) = scan(self, attribute.value(), locals) {
            return Some(kind);
          }
        }
        children.iter().find_map(|child| scan(self, *child, locals))
      },
      Expr::Return(value) => value.and_then(|value| scan(self, value, locals)),
      _ => None,
    }
  }
}

/// The built-in collection conversion a written path names,
/// syntactically (no resolution of the scanned body: a user
/// definition shadowing these exact builtin paths would be
/// over-approximated as the conversion).
fn syntactic_js_conversion(segments: &[String]) -> Option<JsConversion> {
  match (
    segments.first().map(String::as_str),
    segments.get(1).map(String::as_str),
    segments.len(),
  ) {
    (Some("Array"), Some("from"), 2) => Some(JsConversion::ArrayFrom),
    (Some("Map"), Some("from"), 2) => Some(JsConversion::MapFrom),
    (Some("Array"), Some("fromJsUnchecked"), 2) => Some(JsConversion::ArrayFromJsUnchecked),
    (Some("Map"), Some("fromJsUnchecked"), 2) => Some(JsConversion::MapFromJsUnchecked),
    _ => None,
  }
}

/// The root binding name under a member/index chain in `body`.
fn scan_root_name(body: &Body, mut target: ExprId) -> Option<String> {
  for _ in 0 .. 64 {
    match body.exprs.get(target.index())?.clone() {
      Expr::Name(name) => return Some(name),
      Expr::Member { object, .. } | Expr::Index { object, .. } => target = object,
      _ => return None,
    }
  }
  None
}
