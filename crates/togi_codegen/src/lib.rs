//! JavaScript code generation: HIR → oxc AST → printed JS with a source map.
//!
//! The `emit_js` query is the only emission path. It refuses to emit while
//! the module has any diagnostic (syntax errors included), so an
//! `Unsupported` HIR node can never reach output: unsupported constructs are
//! errors, not wrong code. Output contains no helper functions (ADR-0014)
//! and no host paths (ADR-0033): the source map names the package-relative
//! `.tg` path from the `SourceFile` input. All CST spans come from the HIR
//! source maps, never from the position-free HIR itself.
//!
//! Three codegen concerns shape this file:
//!
//! * **Flattening.** `if`/blocks/`unsafe` in value position cannot be a
//!   JavaScript expression, so they are flattened into statements assigning
//!   a fresh temporary (`let _t0; if (c) { _t0 = a } …`), threaded through
//!   a statement sink. A two-branch `if` whose parts are pure expressions
//!   becomes `?:` instead. Temporaries are `_t0`, `_t1`, …, skipping every
//!   name the user wrote anywhere in the module.
//! * **Renaming.** JavaScript forbids redeclaring a `let` in one scope, but
//!   togi `let` shadows (`let x = 1` then `let x = x + 1`). Codegen tracks
//!   scopes mirroring the JS blocks it emits and renames later same-scope
//!   bindings deterministically (`x`, then `x$1`, …), rewriting every
//!   reference through the scope stack.
//! * **Number spelling.** Numbers are oxc `NumericLiteral`s, and oxc's
//!   JavaScript printer prints the `f64`, not the source spelling
//!   (`1_000` → `1e3`, `0xFF` → `255`). The value is the same; keeping the
//!   spelling is not worth a non-literal AST node.

use std::{
  collections::{BTreeMap, BTreeSet},
  path::PathBuf,
};

use oxc_allocator::{Allocator, ArenaVec, GetAllocator};
use oxc_ast::{
  ast::{
    Argument,
    ArrowFunctionBody,
    AssignmentOperator,
    AssignmentTarget,
    BinaryOperator,
    BindingPattern,
    Declaration,
    Expression,
    ForStatementInit,
    ForStatementLeft,
    FormalParameter,
    FormalParameterKind,
    FormalParameters,
    FunctionBody,
    FunctionType,
    IdentifierName,
    IdentifierReference,
    LogicalOperator,
    MemberExpression,
    ModuleDeclaration,
    ObjectPropertyKind,
    PropertyKey,
    SimpleAssignmentTarget,
    Statement,
    TemplateElement,
    TemplateElementValue,
    UnaryOperator,
    UpdateOperator,
    VariableDeclarationKind,
  },
  builder::AstBuilder,
};
use oxc_codegen::{Codegen, CodegenOptions, IndentChar};
use oxc_span::{SPAN, SourceType, Span};
use togi_db::{Db, SourceFile};
use togi_hir::{
  self,
  BinaryOp,
  Body,
  BodySourceMap,
  Expr,
  ExprId,
  ForIterable,
  IfCondition,
  Item,
  LiteralPattern,
  ModuleItemTreeSourceMap,
  Param,
  Pattern,
  PatternId,
  Statement as HirStatement,
  UnaryOp,
};
use togi_syntax::TextRange;

/// The result of emitting one module.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct EmitOutput {
  /// The JavaScript source, or `None` when the module has diagnostics.
  pub code: Option<String>,
  /// The source map JSON, present exactly when `code` is.
  pub source_map: Option<String>,
}

/// Emits a module's JavaScript (and source map) from its HIR.
///
/// Returns no code while `module_diagnostics` is non-empty for the file.
#[salsa::tracked(returns(clone))]
pub fn emit_js(db: &dyn Db, file: SourceFile) -> EmitOutput {
  if !togi_hir::module_diagnostics(db, file).is_empty() {
    return EmitOutput::default();
  }
  let allocator = Allocator::default();
  let builder = AstBuilder::new(&allocator);
  let source_owned = file.text(db).to_owned();
  let source_text = builder.allocator().alloc_str(&source_owned);

  let tree = togi_hir::module_item_tree_with_source_map(db, file);
  let all_user_names = collect_user_names(db, file, &tree.tree);
  let final_module_scope = final_module_scope(db, file, &tree.tree, &all_user_names);
  let mut emitter = Emitter {
    builder,
    temp_counter: 0,
    scopes: vec![seed_module_scope(&tree.tree, &all_user_names)],
    all_user_names,
    final_module_scope,
  };

  let mut statements: Vec<Statement<'_>> = Vec::new();
  for item in &tree.tree.items {
    match item {
      Item::Function(fn_item) => {
        // A `fn` body resolves against the final module scope (it sees
        // every top-level `let`, per resolution), not the sequential one.
        let saved = std::mem::replace(&mut emitter.scopes[0], emitter.final_module_scope.clone());
        let with = togi_hir::function_body_with_source_map(db, file, fn_item.id);
        let statement =
          emitter.lower_function(fn_item, &with.body, &with.source_map, &tree.source_map);
        emitter.scopes[0] = saved;
        statements.push(statement);
      },
      Item::TopLevel(top_level) => {
        let with = togi_hir::function_body_with_source_map(db, file, top_level.id);
        for stmt in &with.body.statements {
          emitter.lower_statement_into(&with.body, &with.source_map, stmt, &mut statements);
        }
      },
      // Type declarations are erased from JavaScript. Imports carry a
      // lowering diagnostic until module resolution implements them, so
      // emission never reaches a clean module with one.
      Item::Struct(_)
      | Item::Enum(_)
      | Item::TypeAlias(_)
      | Item::Import(_)
      | Item::Unsupported(_) => {},
    }
  }

  let mut body = ArenaVec::new_in(&emitter.builder);
  for statement in statements {
    body.push(statement);
  }
  let program = oxc_ast::ast::Program::new(
    Span::new(0, u32::try_from(source_owned.len()).unwrap_or(u32::MAX)),
    SourceType::mjs(),
    source_text,
    ArenaVec::new_in(&emitter.builder),
    None,
    ArenaVec::new_in(&emitter.builder),
    body,
    &emitter.builder,
  );
  let options = CodegenOptions {
    single_quote: true,
    indent_char: IndentChar::Space,
    indent_width: 2,
    source_map_path: Some(PathBuf::from(file.path(db))),
    ..CodegenOptions::default()
  };
  let output = Codegen::new().with_options(options).build(&program);
  EmitOutput {
    code: Some(output.code),
    source_map: output.map.map(|map| map.to_json_string()),
  }
}

/// One codegen scope: source name → JavaScript name, plus every JavaScript
/// name declared in this scope (renaming must not collide within a scope).
#[derive(Debug, Clone, Default)]
struct Scope {
  map: BTreeMap<String, String>,
  js_names: BTreeSet<String>,
}

impl Scope {
  /// Binds `name` in this scope and returns its JavaScript name: the name
  /// itself, unless this scope already declared it (same-scope shadowing),
  /// in which case the first free `name$N` that no user binding uses.
  fn bind(&mut self, name: &str, all_user_names: &BTreeSet<String>) -> String {
    let js = if self.js_names.contains(name) {
      let mut suffix = 1_u32;
      loop {
        let candidate = format!("{name}${suffix}");
        if !self.js_names.contains(&candidate) && !all_user_names.contains(&candidate) {
          break candidate;
        }
        suffix += 1;
      }
    } else {
      name.to_owned()
    };
    self.js_names.insert(js.clone());
    self.map.insert(name.to_owned(), js.clone());
    js
  }
}

/// The module scope seeded with `fn` names (function declarations occupy
/// their names JavaScript-side; a later top-level `let` of the same name
/// renames instead of colliding).
fn seed_module_scope(tree: &togi_hir::ModuleItemTree, all_user_names: &BTreeSet<String>) -> Scope {
  let mut scope = Scope::default();
  for item in &tree.items {
    if let Item::Function(item) = item {
      scope.bind(&item.name, all_user_names);
    }
  }
  scope
}

/// Every name the user wrote anywhere in the module (bindings, references,
/// parameters, pattern leaves, `fn` names). Temporaries and rename
/// suffixes must avoid all of these.
fn collect_user_names(
  db: &dyn Db,
  file: SourceFile,
  tree: &togi_hir::ModuleItemTree,
) -> BTreeSet<String> {
  let mut names = BTreeSet::new();
  for item in &tree.items {
    if let Item::Function(item) = item {
      names.insert(item.name.clone());
    }
    let with = togi_hir::function_body_with_source_map(db, file, item.id());
    for param in &with.body.params {
      names.insert(param.name.clone());
    }
    for expr in &with.body.exprs {
      match expr {
        Expr::Name(name) => {
          names.insert(name.clone());
        },
        Expr::Closure { params, .. } =>
          for param in params {
            names.insert(param.name.clone());
          },
        _ => {},
      }
    }
    for pattern in &with.body.patterns {
      if let Pattern::Bind { name, .. } = pattern {
        names.insert(name.clone());
      }
    }
  }
  names
}

/// The module scope a `fn` body resolves against: `fn` names, then every
/// top-level `let` binding in order (later ones shadow earlier ones),
/// renamed against the module scope as a whole. This mirrors resolution,
/// where a function body sees all top-level `let`s.
fn final_module_scope(
  db: &dyn Db,
  file: SourceFile,
  tree: &togi_hir::ModuleItemTree,
  all_user_names: &BTreeSet<String>,
) -> Scope {
  let mut scope = seed_module_scope(tree, all_user_names);
  for item in &tree.items {
    if !matches!(item, Item::TopLevel(_)) {
      continue;
    }
    let body = togi_hir::function_body(db, file, item.id());
    for statement in &body.statements {
      if let HirStatement::Let { pattern, .. } = statement {
        let mut binds = Vec::new();
        pattern_binds(&body, *pattern, &mut binds, 0);
        for (name, _) in binds {
          scope.bind(&name, all_user_names);
        }
      }
    }
  }
  scope
}

/// Every binding a pattern introduces, in source order.
fn pattern_binds(body: &Body, pattern: PatternId, out: &mut Vec<(String, bool)>, depth: usize) {
  if depth > 512 {
    return;
  }
  match body.patterns.get(pattern.index()) {
    Some(Pattern::Bind { name, mutable }) =>
      if name != "_" && !name.is_empty() {
        out.push((name.clone(), *mutable));
      },
    Some(Pattern::Tuple(elements)) => {
      let elements = elements.clone();
      for element in elements {
        pattern_binds(body, element, out, depth + 1);
      }
    },
    Some(Pattern::Record { fields, .. }) => {
      let fields = fields.clone();
      for field in fields {
        pattern_binds(body, field.pattern, out, depth + 1);
      }
    },
    Some(Pattern::Wildcard | Pattern::Rest | Pattern::Literal(_) | Pattern::Unsupported { .. })
    | None => {},
  }
}

/// The parts of an `if` expression, bundled for the lowering helpers.
#[derive(Clone, Copy)]
struct IfParts {
  condition: IfCondition,
  then_branch: ExprId,
  else_branch: Option<ExprId>,
  span: Span,
}

/// A segment of a pattern-access path from a subject temporary.
#[derive(Clone)]
enum PathSeg {
  Key(String),
  Index(usize),
}

struct Emitter<'a> {
  builder: AstBuilder<'a>,
  temp_counter: usize,
  scopes: Vec<Scope>,
  all_user_names: BTreeSet<String>,
  final_module_scope: Scope,
}

impl<'a> Emitter<'a> {
  fn alloc(&self, text: &str) -> &'a str {
    self.builder.allocator().alloc_str(text)
  }

  fn ident(&self, name: &str) -> oxc_str::Ident<'a> {
    oxc_str::Ident::from_str_in(name, &self.builder)
  }

  fn ident_expr(&self, span: Span, js_name: &str) -> Expression<'a> {
    Expression::new_identifier(span, self.ident(js_name), &self.builder)
  }

  /// A fresh temporary (`_t0`, `_t1`, …) that no user name collides with.
  fn fresh_temp(&mut self) -> String {
    loop {
      let candidate = format!("_t{}", self.temp_counter);
      self.temp_counter += 1;
      if !self.all_user_names.contains(&candidate) {
        return candidate;
      }
    }
  }

  fn push_scope(&mut self) {
    self.scopes.push(Scope::default());
  }

  fn pop_scope(&mut self) {
    self.scopes.pop();
  }

  /// Binds `name` in the innermost scope; returns its JavaScript name.
  fn bind_here(&mut self, name: &str) -> String {
    let all = &self.all_user_names;
    self
      .scopes
      .last_mut()
      .map_or_else(|| name.to_owned(), |scope| scope.bind(name, all))
  }

  fn lookup(&self, name: &str) -> String {
    self
      .scopes
      .iter()
      .rev()
      .find_map(|scope| scope.map.get(name).cloned())
      .unwrap_or_else(|| name.to_owned())
  }

  fn variable_statement(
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

  fn declare_temp(&self, span: Span, js_name: &str) -> Statement<'a> {
    self.variable_statement(span, VariableDeclarationKind::Let, js_name, None)
  }

  fn expr_statement(&self, span: Span, expr: Expression<'a>) -> Statement<'a> {
    Statement::new_expression_statement(span, expr, &self.builder)
  }

  fn assign_to(&self, span: Span, js_name: &str, value: Expression<'a>) -> Statement<'a> {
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

  fn block_statement(&self, span: Span, statements: Vec<Statement<'a>>) -> Statement<'a> {
    let mut body = ArenaVec::new_in(&self.builder);
    for statement in statements {
      body.push(statement);
    }
    Statement::new_block_statement(span, body, &self.builder)
  }

  fn function_body_boxed(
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

  fn formal_params(
    &self,
    js_names: &[String],
    ranges: &[TextRange],
    fallback: Span,
  ) -> oxc_allocator::ArenaBox<'a, FormalParameters<'a>> {
    let mut formal = ArenaVec::new_in(&self.builder);
    for (index, js_name) in js_names.iter().enumerate() {
      let param_span = ranges.get(index).copied().map_or(fallback, span_of);
      let pattern =
        BindingPattern::new_binding_identifier(param_span, self.ident(js_name), &self.builder);
      formal.push(FormalParameter::new_plain(fallback, pattern, &self.builder));
    }
    FormalParameters::boxed(
      fallback,
      FormalParameterKind::UniqueFormalParameters,
      formal,
      None,
      &self.builder,
    )
  }

  fn bind_params(&mut self, params: &[Param]) -> Vec<String> {
    params
      .iter()
      .map(|param| self.bind_here(&param.name))
      .collect()
  }

  fn lower_function(
    &mut self,
    item: &togi_hir::FnItem,
    body: &Body,
    map: &BodySourceMap,
    tree_map: &ModuleItemTreeSourceMap,
  ) -> Statement<'a> {
    let item_map = tree_map.item(item.id);
    let span = span_of(item_map.range);
    self.push_scope();
    let js_names = self.bind_params(&body.params);
    let params = self.formal_params(&js_names, &map.param_ranges, span);
    let mut statements = Vec::new();
    self.emit_body_contents(body, map, &body.statements, body.tail, &mut statements);
    self.pop_scope();
    let function_body = self.function_body_boxed(span, statements);
    let id = oxc_ast::ast::BindingIdentifier::new(
      item_map.name.map_or(span, span_of),
      self.ident(&item.name),
      &self.builder,
    );
    let declaration = Declaration::new_function_declaration(
      span,
      FunctionType::FunctionDeclaration,
      Some(id),
      false,
      false,
      false,
      None,
      None,
      params,
      None,
      Some(function_body),
      &self.builder,
    );
    if item.exported {
      let export = ModuleDeclaration::new_export_declaration(span, declaration, &self.builder);
      Statement::from(export)
    } else {
      Statement::from(declaration)
    }
  }

  /// Function-body contents: statements, then the tail as `return`.
  /// The current scope must already own the parameters' bindings.
  fn emit_body_contents(
    &mut self,
    body: &Body,
    map: &BodySourceMap,
    statements: &[HirStatement],
    tail: Option<ExprId>,
    sink: &mut Vec<Statement<'a>>,
  ) {
    for stmt in statements {
      self.lower_statement_into(body, map, stmt, sink);
    }
    if let Some(tail) = tail {
      let span = span_of(map.expr_range(tail));
      let value = self.lower_expr(body, map, tail, sink);
      sink.push(Statement::new_return_statement(
        span,
        Some(value),
        &self.builder,
      ));
    }
  }

  /// A block expression's contents in the current scope (the caller
  /// pushes/pops the scope owning this block). With `target`, the tail
  /// assigns to that already-declared name; without, it is an expression
  /// statement.
  fn emit_block_contents(
    &mut self,
    body: &Body,
    map: &BodySourceMap,
    block_id: ExprId,
    sink: &mut Vec<Statement<'a>>,
    target: Option<&str>,
  ) {
    let Expr::Block { statements, tail } = body.expr(block_id).clone() else {
      return;
    };
    for stmt in &statements {
      self.lower_statement_into(body, map, stmt, sink);
    }
    if let Some(tail) = tail {
      let span = span_of(map.expr_range(tail));
      match target {
        Some(target) => {
          let value = self.lower_expr(body, map, tail, sink);
          sink.push(self.assign_to(span, target, value));
        },
        None => {
          self.lower_expr_statement_into(tail, body, map, sink);
        },
      }
    }
  }

  /// Evaluates `id` and assigns the result to the already-declared
  /// JavaScript variable `target`, flattening conditionals into `sink`.
  fn assign_expr_to(
    &mut self,
    id: ExprId,
    target: &str,
    body: &Body,
    map: &BodySourceMap,
    sink: &mut Vec<Statement<'a>>,
  ) {
    let span = span_of(map.expr_range(id));
    match body.expr(id).clone() {
      Expr::If {
        condition,
        then_branch,
        else_branch,
      } if self.ternary_parts(body, id).is_none() => {
        self.lower_if_to_target(
          IfParts {
            condition,
            then_branch,
            else_branch,
            span,
          },
          target,
          body,
          map,
          sink,
        );
      },
      Expr::Unsafe(block) => {
        self.push_scope();
        self.emit_block_contents(body, map, block, sink, Some(target));
        self.pop_scope();
      },
      Expr::Block { .. } => {
        self.push_scope();
        self.emit_block_contents(body, map, id, sink, Some(target));
        self.pop_scope();
      },
      // Simple expressions — and ternary-eligible `if`s, which
      // `lower_expr` renders as a conditional expression.
      _ => {
        let value = self.lower_expr(body, map, id, sink);
        sink.push(self.assign_to(span, target, value));
      },
    }
  }

  fn lower_statement_into(
    &mut self,
    body: &Body,
    map: &BodySourceMap,
    stmt: &HirStatement,
    sink: &mut Vec<Statement<'a>>,
  ) {
    match stmt {
      HirStatement::Let {
        pattern,
        init,
        else_block,
        ..
      } => {
        let (pattern, init, else_block) = (*pattern, *init, *else_block);
        self.lower_let_into(pattern, init, else_block, body, map, sink);
      },
      HirStatement::Assign { target, value } => {
        let (target, value) = (*target, *value);
        let span = span_of(map.expr_range(target));
        let lowered_target = self.lower_expr(body, map, target, sink);
        let target = self.assignment_target(span, lowered_target);
        let value = self.lower_expr(body, map, value, sink);
        sink.push(self.expr_statement(
          span,
          Expression::new_assignment_expression(
            span,
            AssignmentOperator::Assign,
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
        let argument = value.map(|value| self.lower_expr(body, map, value, sink));
        sink.push(Statement::new_return_statement(
          SPAN,
          argument,
          &self.builder,
        ));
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
      // Unreachable when emission runs (a diagnostic exists); an empty
      // statement keeps totality without inventing semantics.
      HirStatement::Unsupported { .. } => {
        sink.push(Statement::new_empty_statement(SPAN, &self.builder));
      },
    }
  }

  fn lower_expr_statement_into(
    &mut self,
    id: ExprId,
    body: &Body,
    map: &BodySourceMap,
    sink: &mut Vec<Statement<'a>>,
  ) {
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
      Expr::Unsafe(block) => {
        self.push_scope();
        self.emit_block_contents(body, map, block, sink, None);
        self.pop_scope();
      },
      Expr::Block { .. } => {
        self.push_scope();
        self.emit_block_contents(body, map, id, sink, None);
        self.pop_scope();
      },
      _ => {
        let value = self.lower_expr(body, map, id, sink);
        sink.push(self.expr_statement(span, value));
      },
    }
  }

  fn lower_let_into(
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
      Pattern::Bind { name, mutable } if name != "_" => {
        let kind = if mutable {
          VariableDeclarationKind::Let
        } else {
          VariableDeclarationKind::Const
        };
        if self.is_pure(body, init, 0) {
          let value = self.lower_expr(body, map, init, sink);
          let js = self.bind_here(&name);
          sink.push(self.variable_statement(pattern_span, kind, &js, Some(value)));
        } else {
          let temp = self.fresh_temp();
          sink.push(self.declare_temp(init_span, &temp));
          self.assign_expr_to(init, &temp, body, map, sink);
          let js = self.bind_here(&name);
          sink.push(self.variable_statement(
            pattern_span,
            kind,
            &js,
            Some(self.ident_expr(init_span, &temp)),
          ));
        }
      },
      Pattern::Bind { .. } | Pattern::Wildcard => {
        // `let _ = expr` binds nothing: keep the evaluation, drop the
        // binding. (An `else` here is dead: `_` always matches.)
        let value = self.lower_expr(body, map, init, sink);
        sink.push(self.expr_statement(init_span, value));
      },
      _ => {
        // Composite or literal pattern: evaluate the initializer once
        // into a subject temporary, optionally guard with the `else`
        // block, then extract each binding from the subject.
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
          self.emit_block_contents(body, map, else_id, &mut else_sink, None);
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
      },
    }
  }

  fn lower_for_into(
    &mut self,
    pattern: PatternId,
    iterable: &ForIterable,
    loop_body: ExprId,
    body: &Body,
    map: &BodySourceMap,
    sink: &mut Vec<Statement<'a>>,
  ) {
    let pattern_span = span_of(map.pattern_range(pattern));
    let loop_var = self.fresh_temp();
    // The iterable and bounds evaluate outside the loop variable's scope.
    let right = match iterable {
      ForIterable::Expr(iterable) => Some(self.lower_expr(body, map, *iterable, sink)),
      ForIterable::Range { .. } => None,
    };
    let range_parts = match iterable {
      ForIterable::Range { start, end } => {
        let start_expr = self.lower_expr(body, map, *start, sink);
        // The end bound is evaluated once, before the loop.
        let end_temp = self.fresh_temp();
        let end_span = span_of(map.expr_range(*end));
        let end_expr = self.lower_expr(body, map, *end, sink);
        sink.push(self.variable_statement(
          end_span,
          VariableDeclarationKind::Const,
          &end_temp,
          Some(end_expr),
        ));
        Some((start_expr, end_temp))
      },
      ForIterable::Expr(_) => None,
    };
    let mut body_sink = Vec::new();
    self.push_scope();
    let mut path = Vec::new();
    self.emit_pattern_bindings(body, map, pattern, &loop_var, &mut path, &mut body_sink);
    self.emit_block_contents(body, map, loop_body, &mut body_sink, None);
    self.pop_scope();
    let js_body = self.block_statement(pattern_span, body_sink);
    match iterable {
      ForIterable::Expr(_) => {
        let right = right.expect("iterable lowered above");
        let left = ForStatementLeft::VariableDeclaration(self.variable_declaration_boxed(
          pattern_span,
          VariableDeclarationKind::Const,
          &loop_var,
          None,
        ));
        sink.push(Statement::new_for_of_statement(
          pattern_span,
          false,
          left,
          right,
          js_body,
          &self.builder,
        ));
      },
      ForIterable::Range { .. } => {
        let (start_expr, end_temp) = range_parts.expect("bounds lowered above");
        let init = ForStatementInit::VariableDeclaration(self.variable_declaration_boxed(
          pattern_span,
          VariableDeclarationKind::Let,
          &loop_var,
          Some(start_expr),
        ));
        let test = Expression::new_binary_expression(
          pattern_span,
          self.ident_expr(pattern_span, &loop_var),
          BinaryOperator::LessThan,
          self.ident_expr(pattern_span, &end_temp),
          &self.builder,
        );
        let update_target = SimpleAssignmentTarget::AssignmentTargetIdentifier(
          IdentifierReference::boxed(pattern_span, self.ident(&loop_var), &self.builder),
        );
        let update = Expression::new_update_expression(
          pattern_span,
          UpdateOperator::Increment,
          false,
          update_target,
          &self.builder,
        );
        sink.push(Statement::new_for_statement(
          pattern_span,
          Some(init),
          Some(test),
          Some(update),
          js_body,
          &self.builder,
        ));
      },
    }
  }

  fn variable_declaration_boxed(
    &self,
    span: Span,
    kind: VariableDeclarationKind,
    js_name: &str,
    init: Option<Expression<'a>>,
  ) -> oxc_allocator::ArenaBox<'a, oxc_ast::ast::VariableDeclaration<'a>> {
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
    oxc_ast::ast::VariableDeclaration::boxed(span, kind, declarations, false, &self.builder)
  }

  fn lower_while_into(
    &mut self,
    condition: IfCondition,
    loop_body: ExprId,
    body: &Body,
    map: &BodySourceMap,
    sink: &mut Vec<Statement<'a>>,
  ) {
    let span = match condition {
      IfCondition::Expr(id) => span_of(map.expr_range(id)),
      IfCondition::Let { pattern, .. } => span_of(map.pattern_range(pattern)),
    };
    let mut body_sink = Vec::new();
    match condition {
      IfCondition::Expr(condition) => {
        let test = self.lower_expr(body, map, condition, sink);
        self.push_scope();
        self.emit_block_contents(body, map, loop_body, &mut body_sink, None);
        self.pop_scope();
        sink.push(Statement::new_while_statement(
          span,
          test,
          self.block_statement(span, body_sink),
          &self.builder,
        ));
      },
      IfCondition::Let { pattern, value } => {
        // The subject is (re-)evaluated every iteration into a temp
        // declared before the loop; pattern bindings are extracted at
        // the top of each iteration's block.
        let subject = self.fresh_temp();
        sink.push(self.declare_temp(span, &subject));
        let value_expr = self.lower_expr(body, map, value, sink);
        let assign = Expression::new_assignment_expression(
          span,
          AssignmentOperator::Assign,
          AssignmentTarget::from(SimpleAssignmentTarget::AssignmentTargetIdentifier(
            IdentifierReference::boxed(span, self.ident(&subject), &self.builder),
          )),
          value_expr,
          &self.builder,
        );
        let test = match self.pattern_test(body, map, pattern, &subject, &mut Vec::new(), 0) {
          Some(test) => Expression::new_logical_expression(
            span,
            assign,
            LogicalOperator::And,
            test,
            &self.builder,
          ),
          None => assign,
        };
        self.push_scope();
        let mut path = Vec::new();
        self.emit_pattern_bindings(body, map, pattern, &subject, &mut path, &mut body_sink);
        self.emit_block_contents(body, map, loop_body, &mut body_sink, None);
        self.pop_scope();
        sink.push(Statement::new_while_statement(
          span,
          test,
          self.block_statement(span, body_sink),
          &self.builder,
        ));
      },
    }
  }

  /// An `if` in statement position.
  fn lower_if_statement(
    &mut self,
    parts: IfParts,
    body: &Body,
    map: &BodySourceMap,
    sink: &mut Vec<Statement<'a>>,
  ) {
    let IfParts {
      condition,
      then_branch,
      else_branch,
      span,
    } = parts;
    match condition {
      IfCondition::Expr(condition) => {
        let test = self.lower_expr(body, map, condition, sink);
        // Bindings from the branch are emitted in the scope pushed here,
        // which is exactly the JS block's scope.
        let mut then_sink = Vec::new();
        self.push_scope();
        self.emit_block_contents(body, map, then_branch, &mut then_sink, None);
        self.pop_scope();
        let alternate = else_branch.map(|else_id| {
          let mut else_sink = Vec::new();
          self.emit_branch_statement(else_id, body, map, &mut else_sink);
          self.block_statement(span, else_sink)
        });
        sink.push(Statement::new_if_statement(
          span,
          test,
          self.block_statement(span, then_sink),
          alternate,
          &self.builder,
        ));
      },
      IfCondition::Let { pattern, value } => {
        let subject = self.fresh_temp();
        let value_expr = self.lower_expr(body, map, value, sink);
        sink.push(self.variable_statement(
          span,
          VariableDeclarationKind::Const,
          &subject,
          Some(value_expr),
        ));
        let test = self.pattern_test(body, map, pattern, &subject, &mut Vec::new(), 0);
        let mut then_sink = Vec::new();
        self.push_scope();
        let mut path = Vec::new();
        self.emit_pattern_bindings(body, map, pattern, &subject, &mut path, &mut then_sink);
        self.emit_block_contents(body, map, then_branch, &mut then_sink, None);
        self.pop_scope();
        match test {
          Some(test) => {
            let alternate = else_branch.map(|else_id| {
              let mut else_sink = Vec::new();
              self.emit_branch_statement(else_id, body, map, &mut else_sink);
              self.block_statement(span, else_sink)
            });
            sink.push(Statement::new_if_statement(
              span,
              test,
              self.block_statement(span, then_sink),
              alternate,
              &self.builder,
            ));
          },
          // Always matches: the `else` is dead. Keep the JS block so the
          // pattern bindings stay scoped to the branch.
          None => {
            sink.push(self.block_statement(span, then_sink));
          },
        }
      },
    }
  }

  fn emit_branch_statement(
    &mut self,
    branch_id: ExprId,
    body: &Body,
    map: &BodySourceMap,
    sink: &mut Vec<Statement<'a>>,
  ) {
    match body.expr(branch_id).clone() {
      Expr::Block { .. } => {
        self.push_scope();
        self.emit_block_contents(body, map, branch_id, sink, None);
        self.pop_scope();
      },
      Expr::If {
        condition,
        then_branch,
        else_branch,
      } => {
        let span = span_of(map.expr_range(branch_id));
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
      _ => {
        let span = span_of(map.expr_range(branch_id));
        let value = self.lower_expr(body, map, branch_id, sink);
        sink.push(self.expr_statement(span, value));
      },
    }
  }

  /// An `if` in value position, assigning both branches to `target`.
  fn lower_if_to_target(
    &mut self,
    parts: IfParts,
    target: &str,
    body: &Body,
    map: &BodySourceMap,
    sink: &mut Vec<Statement<'a>>,
  ) {
    let IfParts {
      condition,
      then_branch,
      else_branch,
      span,
    } = parts;
    let build_alternate = |emitter: &mut Self| {
      else_branch.map(|else_id| {
        let mut else_sink = Vec::new();
        emitter.emit_branch_to_target(else_id, target, span, body, map, &mut else_sink);
        emitter.block_statement(span, else_sink)
      })
    };
    match condition {
      IfCondition::Expr(condition) => {
        let test = self.lower_expr(body, map, condition, sink);
        let mut then_sink = Vec::new();
        self.push_scope();
        self.emit_block_contents(body, map, then_branch, &mut then_sink, Some(target));
        self.pop_scope();
        sink.push(Statement::new_if_statement(
          span,
          test,
          self.block_statement(span, then_sink),
          build_alternate(self),
          &self.builder,
        ));
      },
      IfCondition::Let { pattern, value } => {
        let subject = self.fresh_temp();
        let value_expr = self.lower_expr(body, map, value, sink);
        sink.push(self.variable_statement(
          span,
          VariableDeclarationKind::Const,
          &subject,
          Some(value_expr),
        ));
        let test = self.pattern_test(body, map, pattern, &subject, &mut Vec::new(), 0);
        let mut then_sink = Vec::new();
        self.push_scope();
        let mut path = Vec::new();
        self.emit_pattern_bindings(body, map, pattern, &subject, &mut path, &mut then_sink);
        self.emit_block_contents(body, map, then_branch, &mut then_sink, Some(target));
        self.pop_scope();
        match test {
          Some(test) => {
            sink.push(Statement::new_if_statement(
              span,
              test,
              self.block_statement(span, then_sink),
              build_alternate(self),
              &self.builder,
            ));
          },
          None => {
            sink.push(self.block_statement(span, then_sink));
          },
        }
      },
    }
  }

  fn emit_branch_to_target(
    &mut self,
    branch_id: ExprId,
    target: &str,
    span: Span,
    body: &Body,
    map: &BodySourceMap,
    sink: &mut Vec<Statement<'a>>,
  ) {
    match body.expr(branch_id).clone() {
      Expr::Block { .. } => {
        self.push_scope();
        self.emit_block_contents(body, map, branch_id, sink, Some(target));
        self.pop_scope();
      },
      Expr::If {
        condition,
        then_branch,
        else_branch,
      } => {
        self.lower_if_to_target(
          IfParts {
            condition,
            then_branch,
            else_branch,
            span,
          },
          target,
          body,
          map,
          sink,
        );
      },
      _ => {
        self.assign_expr_to(branch_id, target, body, map, sink);
      },
    }
  }

  /// A block that is a single tail expression (a ternary branch).
  fn branch_tail(body: &Body, branch_id: ExprId) -> Option<ExprId> {
    match body.exprs.get(branch_id.index()) {
      Some(Expr::Block { statements, tail }) if statements.is_empty() => *tail,
      _ => None,
    }
  }

  /// The parts of a ternary-eligible `if`: plain-expression condition,
  /// single-tail-expression branches, `else if` chains allowed.
  fn ternary_parts(&self, body: &Body, id: ExprId) -> Option<(ExprId, ExprId, Option<ExprId>)> {
    let Expr::If {
      condition: IfCondition::Expr(condition),
      then_branch,
      else_branch,
    } = body.exprs.get(id.index())?
    else {
      return None;
    };
    let (condition, then_branch, else_branch) = (*condition, *then_branch, *else_branch);
    if !self.is_pure(body, condition, 0) {
      return None;
    }
    let then_tail = Self::branch_tail(body, then_branch)?;
    if !self.is_pure(body, then_tail, 0) {
      return None;
    }
    if let Some(else_id) = else_branch {
      match body.exprs.get(else_id.index()) {
        Some(Expr::Block { .. }) => {
          let tail = Self::branch_tail(body, else_id)?;
          if !self.is_pure(body, tail, 0) {
            return None;
          }
        },
        Some(Expr::If { .. }) => {
          self.ternary_parts(body, else_id)?;
        },
        _ => return None,
      }
    }
    Some((condition, then_tail, else_branch))
  }

  /// Whether `id` can be lowered as a pure JavaScript expression (no
  /// statements hoisted into the sink, no repeated evaluation).
  fn is_pure(&self, body: &Body, id: ExprId, depth: usize) -> bool {
    if depth > 512 {
      return false;
    }
    match body.exprs.get(id.index()) {
      Some(
        Expr::Name(_)
        | Expr::StringLiteral(_)
        | Expr::NumberLiteral(_)
        | Expr::BooleanLiteral(_)
        | Expr::Closure { .. },
      ) => true,
      Some(Expr::Member { object, .. }) => self.is_pure(body, *object, depth + 1),
      Some(Expr::Index { object, index }) =>
        self.is_pure(body, *object, depth + 1) && self.is_pure(body, *index, depth + 1),
      Some(Expr::Call { callee, args }) =>
        self.is_pure(body, *callee, depth + 1)
          && args.iter().all(|arg| self.is_pure(body, *arg, depth + 1)),
      Some(Expr::New { callee, args }) =>
        self.is_pure(body, *callee, depth + 1)
          && args.iter().all(|arg| self.is_pure(body, *arg, depth + 1)),
      Some(Expr::Binary { op, left, right }) => {
        if matches!(op, BinaryOp::Equal | BinaryOp::NotEqual)
          && !Self::is_non_nan_literal(body, *left)
          && !Self::is_non_nan_literal(body, *right)
        {
          // The SameValueZero expansion evaluates operands more than
          // once unless they are simple names.
          return self.is_pure(body, *left, depth + 1)
            && self.is_pure(body, *right, depth + 1)
            && Self::is_simple_name(body, *left)
            && Self::is_simple_name(body, *right);
        }
        self.is_pure(body, *left, depth + 1) && self.is_pure(body, *right, depth + 1)
      },
      Some(Expr::Unary { arg, .. }) => self.is_pure(body, *arg, depth + 1),
      Some(Expr::Array(elements) | Expr::Tuple(elements)) =>
        elements.iter().all(|e| self.is_pure(body, *e, depth + 1)),
      Some(Expr::Record { fields }) => fields
        .iter()
        .all(|f| self.is_pure(body, f.value, depth + 1)),
      Some(Expr::Template { exprs, .. }) => exprs.iter().all(|e| self.is_pure(body, *e, depth + 1)),
      Some(Expr::Pipe { left, right }) =>
        self.is_pure(body, *left, depth + 1) && self.is_pure(body, *right, depth + 1),
      Some(Expr::If { .. }) => self.ternary_parts(body, id).is_some(),
      Some(
        Expr::Block { .. } | Expr::Range { .. } | Expr::Unsafe(_) | Expr::Unsupported { .. },
      )
      | None => false,
    }
  }

  fn is_simple_name(body: &Body, id: ExprId) -> bool {
    matches!(body.exprs.get(id.index()), Some(Expr::Name(_)))
  }

  fn is_non_nan_literal(body: &Body, id: ExprId) -> bool {
    match body.exprs.get(id.index()) {
      Some(Expr::StringLiteral(_) | Expr::BooleanLiteral(_) | Expr::NumberLiteral(_)) => true,
      Some(Expr::Unary {
        op: UnaryOp::Negate | UnaryOp::Plus,
        arg,
      }) => matches!(body.exprs.get(arg.index()), Some(Expr::NumberLiteral(_))),
      _ => false,
    }
  }

  fn lower_equality(
    &mut self,
    id: ExprId,
    body: &Body,
    map: &BodySourceMap,
    sink: &mut Vec<Statement<'a>>,
  ) -> Expression<'a> {
    let span = span_of(map.expr_range(id));
    let Expr::Binary { op, left, right } = body.expr(id).clone() else {
      return Expression::new_null_literal(span, &self.builder);
    };
    let negated = op == BinaryOp::NotEqual;
    if Self::is_non_nan_literal(body, left) || Self::is_non_nan_literal(body, right) {
      // ADR-0025: a non-`NaN` literal on either side compares with `===`
      // (for numbers, `0 === -0` is already true).
      let l = self.lower_expr(body, map, left, sink);
      let r = self.lower_expr(body, map, right, sink);
      let operator = if negated {
        BinaryOperator::StrictInequality
      } else {
        BinaryOperator::StrictEquality
      };
      return Expression::new_binary_expression(span, l, operator, r, &self.builder);
    }
    // SameValueZero, inline (ADR-0014): `a === b || (a !== a && b !== b)`.
    // Non-name operands are bound to temporaries first, so nothing is
    // evaluated twice. Prepared operands are just JavaScript names,
    // rebuilt as fresh identifier nodes at each use.
    let mut prepare = |emitter: &mut Self, id: ExprId| -> String {
      if Self::is_simple_name(body, id) {
        match body.exprs.get(id.index()) {
          Some(Expr::Name(name)) => emitter.lookup(name),
          _ => String::new(),
        }
      } else {
        let temp = emitter.fresh_temp();
        let temp_span = span_of(map.expr_range(id));
        sink.push(emitter.declare_temp(temp_span, &temp));
        emitter.assign_expr_to(id, &temp, body, map, sink);
        temp
      }
    };
    let l = prepare(self, left);
    let r = prepare(self, right);
    let eq = Expression::new_binary_expression(
      span,
      self.ident_expr(span, &l),
      BinaryOperator::StrictEquality,
      self.ident_expr(span, &r),
      &self.builder,
    );
    let l_nan = Expression::new_binary_expression(
      span,
      self.ident_expr(span, &l),
      BinaryOperator::StrictInequality,
      self.ident_expr(span, &l),
      &self.builder,
    );
    let r_nan = Expression::new_binary_expression(
      span,
      self.ident_expr(span, &r),
      BinaryOperator::StrictInequality,
      self.ident_expr(span, &r),
      &self.builder,
    );
    let both_nan =
      Expression::new_logical_expression(span, l_nan, LogicalOperator::And, r_nan, &self.builder);
    let either =
      Expression::new_logical_expression(span, eq, LogicalOperator::Or, both_nan, &self.builder);
    if negated {
      Expression::new_unary_expression(span, UnaryOperator::LogicalNot, either, &self.builder)
    } else {
      either
    }
  }

  /// Emits the bindings of `pattern` extracted from the subject at
  /// `base_js` (through `path`), in the current scope.
  fn emit_pattern_bindings(
    &mut self,
    body: &Body,
    map: &BodySourceMap,
    pattern: PatternId,
    base_js: &str,
    path: &mut Vec<PathSeg>,
    sink: &mut Vec<Statement<'a>>,
  ) {
    let span = span_of(map.pattern_range(pattern));
    match body.pattern(pattern).clone() {
      Pattern::Bind { name, mutable } => {
        if name == "_" {
          return;
        }
        let js = self.bind_here(&name);
        let kind = if mutable {
          VariableDeclarationKind::Let
        } else {
          VariableDeclarationKind::Const
        };
        let value = self.path_expr(span, base_js, path);
        sink.push(self.variable_statement(span, kind, &js, Some(value)));
      },
      Pattern::Tuple(elements) =>
        for (index, element) in elements.into_iter().enumerate() {
          path.push(PathSeg::Index(index));
          self.emit_pattern_bindings(body, map, element, base_js, path, sink);
          path.pop();
        },
      Pattern::Record { fields, .. } =>
        for field in fields {
          path.push(PathSeg::Key(field.key));
          self.emit_pattern_bindings(body, map, field.pattern, base_js, path, sink);
          path.pop();
        },
      Pattern::Wildcard | Pattern::Rest | Pattern::Literal(_) | Pattern::Unsupported { .. } => {},
    }
  }

  fn path_expr(&self, span: Span, base_js: &str, path: &[PathSeg]) -> Expression<'a> {
    let mut expr = self.ident_expr(span, base_js);
    for seg in path {
      expr = match seg {
        PathSeg::Key(key) if is_valid_ident(key) => {
          let property = IdentifierName::new(span, self.ident(key), &self.builder);
          Expression::new_static_member_expression(span, expr, property, false, &self.builder)
        },
        PathSeg::Key(key) => Expression::new_computed_member_expression(
          span,
          expr,
          Expression::new_string_literal(span, self.alloc(key), None, &self.builder),
          false,
          &self.builder,
        ),
        PathSeg::Index(index) => Expression::new_computed_member_expression(
          span,
          expr,
          self.lower_number(span, &index.to_string()),
          false,
          &self.builder,
        ),
      };
    }
    expr
  }

  /// The match test for a pattern against the subject at `base_js`
  /// (through `path`), or `None` when the pattern always matches.
  /// Tuple/record patterns also require a non-null subject so that
  /// `if let { … } = undefined` falls through instead of throwing.
  fn pattern_test(
    &mut self,
    body: &Body,
    map: &BodySourceMap,
    pattern: PatternId,
    base_js: &str,
    path: &mut Vec<PathSeg>,
    depth: usize,
  ) -> Option<Expression<'a>> {
    if depth > 512 {
      return None;
    }
    let span = span_of(map.pattern_range(pattern));
    match body.pattern(pattern).clone() {
      Pattern::Literal(literal) => {
        let left = self.path_expr(span, base_js, path);
        let right = self.literal_expr(span, &literal);
        Some(Expression::new_binary_expression(
          span,
          left,
          BinaryOperator::StrictEquality,
          right,
          &self.builder,
        ))
      },
      Pattern::Tuple(elements) => {
        let mut acc = self.not_null(span, self.path_expr(span, base_js, path));
        for (index, element) in elements.into_iter().enumerate() {
          path.push(PathSeg::Index(index));
          if let Some(test) = self.pattern_test(body, map, element, base_js, path, depth + 1) {
            acc = Expression::new_logical_expression(
              span,
              acc,
              LogicalOperator::And,
              test,
              &self.builder,
            );
          }
          path.pop();
        }
        Some(acc)
      },
      Pattern::Record { fields, .. } => {
        let mut acc = self.not_null(span, self.path_expr(span, base_js, path));
        for field in fields {
          path.push(PathSeg::Key(field.key));
          if let Some(test) = self.pattern_test(body, map, field.pattern, base_js, path, depth + 1)
          {
            acc = Expression::new_logical_expression(
              span,
              acc,
              LogicalOperator::And,
              test,
              &self.builder,
            );
          }
          path.pop();
        }
        Some(acc)
      },
      Pattern::Bind { .. } | Pattern::Wildcard | Pattern::Rest | Pattern::Unsupported { .. } =>
        None,
    }
  }

  fn not_null(&self, span: Span, expr: Expression<'a>) -> Expression<'a> {
    Expression::new_binary_expression(
      span,
      expr,
      BinaryOperator::Inequality,
      Expression::new_null_literal(span, &self.builder),
      &self.builder,
    )
  }

  fn literal_expr(&self, span: Span, literal: &LiteralPattern) -> Expression<'a> {
    match literal {
      LiteralPattern::String(value) =>
        Expression::new_string_literal(span, self.alloc(value), None, &self.builder),
      LiteralPattern::Bool(value) => Expression::new_boolean_literal(span, *value, &self.builder),
      LiteralPattern::Number(raw) => raw.strip_prefix('-').map_or_else(
        || self.lower_number(span, raw),
        |rest| {
          Expression::new_unary_expression(
            span,
            UnaryOperator::UnaryNegation,
            self.lower_number(span, rest),
            &self.builder,
          )
        },
      ),
    }
  }

  fn assignment_target(&self, span: Span, lowered: Expression<'a>) -> AssignmentTarget<'a> {
    match lowered {
      Expression::Identifier(reference) => AssignmentTarget::from(
        SimpleAssignmentTarget::AssignmentTargetIdentifier(reference),
      ),
      Expression::StaticMemberExpression(member) => AssignmentTarget::from(
        SimpleAssignmentTarget::from(MemberExpression::StaticMemberExpression(member)),
      ),
      Expression::ComputedMemberExpression(member) => AssignmentTarget::from(
        SimpleAssignmentTarget::from(MemberExpression::ComputedMemberExpression(member)),
      ),
      // Member/index targets lower to member expressions above; anything
      // else is unreachable while emission runs.
      _ => self.placeholder_target(span),
    }
  }

  fn placeholder_target(&self, span: Span) -> AssignmentTarget<'a> {
    let reference = IdentifierReference::boxed(span, self.ident("_"), &self.builder);
    AssignmentTarget::from(SimpleAssignmentTarget::AssignmentTargetIdentifier(
      reference,
    ))
  }

  fn lower_closure(
    &mut self,
    body: &Body,
    map: &BodySourceMap,
    id: ExprId,
    params: &[Param],
    closure_body: ExprId,
  ) -> Expression<'a> {
    let span = span_of(map.expr_range(id));
    let ranges = map
      .closure_param_ranges
      .get(id.index())
      .map_or(&[][..], Vec::as_slice);
    self.push_scope();
    let js_names = self.bind_params(params);
    let formal = self.formal_params(&js_names, ranges, span);
    let mut inner = Vec::new();
    let arrow_body = if let Expr::Block { statements, tail } = body.expr(closure_body).clone() {
      self.emit_body_contents(body, map, &statements, tail, &mut inner);
      ArrowFunctionBody::FunctionBody(
        self.function_body_boxed(span_of(map.expr_range(closure_body)), inner),
      )
    } else {
      let value = self.lower_expr(body, map, closure_body, &mut inner);
      if inner.is_empty() {
        ArrowFunctionBody::from(value)
      } else {
        let return_span = span_of(map.expr_range(closure_body));
        inner.push(Statement::new_return_statement(
          return_span,
          Some(value),
          &self.builder,
        ));
        ArrowFunctionBody::FunctionBody(self.function_body_boxed(return_span, inner))
      }
    };
    self.pop_scope();
    Expression::new_arrow_function_expression(
      span,
      false,
      None,
      formal,
      None,
      arrow_body,
      &self.builder,
    )
  }

  fn lower_args(
    &mut self,
    body: &Body,
    map: &BodySourceMap,
    args: &[ExprId],
    sink: &mut Vec<Statement<'a>>,
    first: Option<Expression<'a>>,
  ) -> ArenaVec<'a, Argument<'a>> {
    let mut arguments = ArenaVec::new_in(&self.builder);
    if let Some(first) = first {
      arguments.push(Argument::from(first));
    }
    for arg in args {
      let value = self.lower_expr(body, map, *arg, sink);
      arguments.push(Argument::from(value));
    }
    arguments
  }

  fn lower_ternary(
    &mut self,
    id: ExprId,
    body: &Body,
    map: &BodySourceMap,
    sink: &mut Vec<Statement<'a>>,
  ) -> Option<Expression<'a>> {
    let (condition, then_tail, else_branch) = self.ternary_parts(body, id)?;
    let span = span_of(map.expr_range(id));
    let test = self.lower_expr(body, map, condition, sink);
    let consequent = self.lower_expr(body, map, then_tail, sink);
    let alternate = match else_branch {
      None => self.ident_expr(span, "undefined"),
      Some(else_id) => match body.exprs.get(else_id.index()) {
        Some(Expr::Block { .. }) => {
          let tail = Self::branch_tail(body, else_id)?;
          self.lower_expr(body, map, tail, sink)
        },
        Some(Expr::If { .. }) => self.lower_ternary(else_id, body, map, sink)?,
        _ => return None,
      },
    };
    Some(Expression::new_conditional_expression(
      span,
      test,
      consequent,
      alternate,
      &self.builder,
    ))
  }

  fn lower_pipe_expr(
    &mut self,
    left: ExprId,
    right: ExprId,
    span: Span,
    body: &Body,
    map: &BodySourceMap,
    sink: &mut Vec<Statement<'a>>,
  ) -> Expression<'a> {
    if let Expr::Call { callee, args } = body.expr(right).clone() {
      let callee = self.lower_expr(body, map, callee, sink);
      let first = self.lower_expr(body, map, left, sink);
      let arguments = self.lower_args(body, map, &args, sink, Some(first));
      Expression::new_call_expression(span, callee, None, arguments, false, &self.builder)
    } else {
      let callee = self.lower_expr(body, map, right, sink);
      let first = self.lower_expr(body, map, left, sink);
      let arguments = self.lower_args(body, map, &[], sink, Some(first));
      Expression::new_call_expression(span, callee, None, arguments, false, &self.builder)
    }
  }

  fn lower_binary_expr(
    &mut self,
    id: ExprId,
    span: Span,
    body: &Body,
    map: &BodySourceMap,
    sink: &mut Vec<Statement<'a>>,
  ) -> Expression<'a> {
    let Expr::Binary { op, left, right } = body.expr(id).clone() else {
      return Expression::new_null_literal(span, &self.builder);
    };
    match op {
      BinaryOp::Equal | BinaryOp::NotEqual => self.lower_equality(id, body, map, sink),
      BinaryOp::And | BinaryOp::Or => {
        let left = self.lower_expr(body, map, left, sink);
        let right = self.lower_expr(body, map, right, sink);
        Expression::new_logical_expression(
          span,
          left,
          if op == BinaryOp::And {
            LogicalOperator::And
          } else {
            LogicalOperator::Or
          },
          right,
          &self.builder,
        )
      },
      _ => {
        let left = self.lower_expr(body, map, left, sink);
        let right = self.lower_expr(body, map, right, sink);
        Expression::new_binary_expression(span, left, binary_operator(op), right, &self.builder)
      },
    }
  }

  fn lower_array_like(
    &mut self,
    elements: &[ExprId],
    empty_is_undefined: bool,
    span: Span,
    body: &Body,
    map: &BodySourceMap,
    sink: &mut Vec<Statement<'a>>,
  ) -> Expression<'a> {
    if elements.is_empty() && empty_is_undefined {
      // `()` — the unit — as `undefined`.
      return self.ident_expr(span, "undefined");
    }
    let mut lowered = ArenaVec::new_in(&self.builder);
    for element in elements {
      let value = self.lower_expr(body, map, *element, sink);
      lowered.push(value.into());
    }
    Expression::new_array_expression(span, lowered, &self.builder)
  }

  fn lower_record_expr(
    &mut self,
    fields: &[togi_hir::RecordField],
    span: Span,
    body: &Body,
    map: &BodySourceMap,
    sink: &mut Vec<Statement<'a>>,
  ) -> Expression<'a> {
    let mut properties = ArenaVec::new_in(&self.builder);
    for field in fields {
      let field_span = span_of(map.expr_range(field.value));
      let value = self.lower_expr(body, map, field.value, sink);
      let shorthand = matches!(body.exprs.get(field.value.index()), Some(Expr::Name(name)) if *name == field.key && self.lookup(name) == field.key);
      let key = if is_valid_ident(&field.key) {
        PropertyKey::new_static_identifier(field_span, self.ident(&field.key), &self.builder)
      } else {
        PropertyKey::new_static_string_literal(
          field_span,
          self.alloc(&field.key),
          None,
          &self.builder,
        )
      };
      let property =
        oxc_ast::ast::ObjectProperty::boxed(field_span, key, value, shorthand, &self.builder);
      properties.push(ObjectPropertyKind::ObjectProperty(property));
    }
    Expression::new_object_expression(span, properties, &self.builder)
  }

  fn lower_template_expr(
    &mut self,
    quasis: &[String],
    exprs: &[ExprId],
    span: Span,
    body: &Body,
    map: &BodySourceMap,
    sink: &mut Vec<Statement<'a>>,
  ) -> Expression<'a> {
    let mut lowered_exprs = ArenaVec::new_in(&self.builder);
    for expr in exprs {
      let value = self.lower_expr(body, map, *expr, sink);
      lowered_exprs.push(value);
    }
    let mut lowered_quasis = ArenaVec::new_in(&self.builder);
    let count = quasis.len();
    for (index, quasi) in quasis.iter().enumerate() {
      let element = TemplateElement::new(
        span,
        TemplateElementValue {
          raw: self.alloc(quasi).into(),
          cooked: Some(self.alloc(quasi).into()),
        },
        index + 1 == count,
        &self.builder,
      );
      lowered_quasis.push(element);
    }
    Expression::new_template_literal(span, lowered_quasis, lowered_exprs, &self.builder)
  }

  fn lower_expr(
    &mut self,
    body: &Body,
    map: &BodySourceMap,
    id: ExprId,
    sink: &mut Vec<Statement<'a>>,
  ) -> Expression<'a> {
    let span = span_of(map.expr_range(id));
    match body.expr(id).clone() {
      Expr::Name(name) => {
        let js = self.lookup(&name);
        self.ident_expr(span, &js)
      },
      Expr::StringLiteral(value) =>
        Expression::new_string_literal(span, self.alloc(&value), None, &self.builder),
      Expr::BooleanLiteral(value) => Expression::new_boolean_literal(span, value, &self.builder),
      Expr::NumberLiteral(raw) => self.lower_number(span, &raw),
      Expr::Member { object, name } => {
        let object_expr = self.lower_expr(body, map, object, sink);
        let property = IdentifierName::new(span, self.ident(&name), &self.builder);
        Expression::new_static_member_expression(span, object_expr, property, false, &self.builder)
      },
      Expr::Index { object, index } => {
        let object = self.lower_expr(body, map, object, sink);
        let index = self.lower_expr(body, map, index, sink);
        Expression::new_computed_member_expression(span, object, index, false, &self.builder)
      },
      Expr::Call { callee, args } => {
        let callee = self.lower_expr(body, map, callee, sink);
        let arguments = self.lower_args(body, map, &args, sink, None);
        Expression::new_call_expression(span, callee, None, arguments, false, &self.builder)
      },
      Expr::New { callee, args } => {
        let callee = self.lower_expr(body, map, callee, sink);
        let arguments = self.lower_args(body, map, &args, sink, None);
        Expression::new_new_expression(span, callee, None, arguments, &self.builder)
      },
      Expr::Pipe { left, right } => self.lower_pipe_expr(left, right, span, body, map, sink),
      Expr::Binary { .. } => self.lower_binary_expr(id, span, body, map, sink),
      Expr::Unary { op, arg } => {
        let arg = self.lower_expr(body, map, arg, sink);
        Expression::new_unary_expression(span, unary_operator(op), arg, &self.builder)
      },
      Expr::Array(elements) => self.lower_array_like(&elements, false, span, body, map, sink),
      Expr::Tuple(elements) => self.lower_array_like(&elements, true, span, body, map, sink),
      Expr::Record { fields } => self.lower_record_expr(&fields, span, body, map, sink),
      Expr::Template { quasis, exprs } =>
        self.lower_template_expr(&quasis, &exprs, span, body, map, sink),
      Expr::Closure {
        params,
        body: inner,
        ..
      } => self.lower_closure(body, map, id, &params, inner),
      Expr::If {
        condition,
        then_branch,
        else_branch,
      } => self.lower_ternary(id, body, map, sink).unwrap_or_else(|| {
        let temp = self.fresh_temp();
        sink.push(self.declare_temp(span, &temp));
        self.lower_if_to_target(
          IfParts {
            condition,
            then_branch,
            else_branch,
            span,
          },
          &temp,
          body,
          map,
          sink,
        );
        self.ident_expr(span, &temp)
      }),
      Expr::Unsafe(block) => {
        let temp = self.fresh_temp();
        sink.push(self.declare_temp(span, &temp));
        self.push_scope();
        self.emit_block_contents(body, map, block, sink, Some(&temp));
        self.pop_scope();
        self.ident_expr(span, &temp)
      },
      Expr::Block { .. } => {
        let temp = self.fresh_temp();
        sink.push(self.declare_temp(span, &temp));
        self.push_scope();
        self.emit_block_contents(body, map, id, sink, Some(&temp));
        self.pop_scope();
        self.ident_expr(span, &temp)
      },
      // Ranges outside `for` carry a lowering diagnostic, so emission
      // never reaches them; keep totality with `null` either way.
      Expr::Range { .. } | Expr::Unsupported { .. } =>
        Expression::new_null_literal(span, &self.builder),
    }
  }

  fn lower_number(&self, span: Span, raw: &str) -> Expression<'a> {
    if let Some(digits) = raw.strip_suffix('n') {
      // oxc prints a BigInt's `value` verbatim plus `n`, so the raw
      // digits (prefix and separators included) go in `value`.
      return Expression::new_big_int_literal(
        span,
        self.alloc(digits),
        Some(self.alloc(raw).into()),
        &self.builder,
      );
    }
    Expression::new_numeric_literal(
      span,
      number_value(raw),
      Some(self.alloc(raw).into()),
      &self.builder,
    )
  }
}

const fn binary_operator(op: BinaryOp) -> BinaryOperator {
  match op {
    BinaryOp::Subtract => BinaryOperator::Subtraction,
    BinaryOp::Multiply => BinaryOperator::Multiplication,
    BinaryOp::Divide => BinaryOperator::Division,
    BinaryOp::Remainder => BinaryOperator::Remainder,
    BinaryOp::LessThan => BinaryOperator::LessThan,
    BinaryOp::GreaterThan => BinaryOperator::GreaterThan,
    BinaryOp::LessOrEqual => BinaryOperator::LessEqualThan,
    BinaryOp::GreaterOrEqual => BinaryOperator::GreaterEqualThan,
    // Equality is handled by `lower_equality`; logical operators by
    // `LogicalExpression`. Keep the mapping total for both.
    BinaryOp::Equal => BinaryOperator::StrictEquality,
    BinaryOp::NotEqual => BinaryOperator::StrictInequality,
    BinaryOp::Add | BinaryOp::And | BinaryOp::Or => BinaryOperator::Addition,
  }
}

const fn unary_operator(op: UnaryOp) -> UnaryOperator {
  match op {
    UnaryOp::Negate => UnaryOperator::UnaryNegation,
    UnaryOp::Plus => UnaryOperator::UnaryPlus,
    UnaryOp::Not => UnaryOperator::LogicalNot,
  }
}

/// The value of a JavaScript number literal (decimal, exponent, `0x`, `0o`,
/// `0b`, `_` separators). Prefixed literals accumulate in `f64`, rounding as
/// JavaScript does for values beyond 2^53.
fn number_value(raw: &str) -> f64 {
  let cleaned: String = raw.chars().filter(|c| *c != '_').collect();
  for (prefix, radix) in [("0x", 16), ("0o", 8), ("0b", 2)] {
    let digits = cleaned
      .strip_prefix(prefix)
      .or_else(|| cleaned.strip_prefix(&prefix.to_uppercase()));
    if let Some(digits) = digits {
      return digits
        .chars()
        .filter_map(|c| c.to_digit(radix))
        .fold(0.0, |acc, digit| {
          acc.mul_add(f64::from(radix), f64::from(digit))
        });
    }
  }
  cleaned.parse::<f64>().unwrap_or(f64::NAN)
}

fn is_valid_ident(name: &str) -> bool {
  let mut chars = name.chars();
  match chars.next() {
    Some(first) if first.is_alphabetic() || first == '_' || first == '$' => {},
    _ => return false,
  }
  chars.all(|c| c.is_alphanumeric() || c == '_' || c == '$')
}

fn span_of(range: TextRange) -> Span {
  Span::new(u32::from(range.start()), u32::from(range.end()))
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
  use super::{is_valid_ident, name};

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
