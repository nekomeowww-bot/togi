//! JavaScript code generation: HIR → oxc AST → printed JS with a source map.
//!
//! The `emit_js` query is the only emission path. It refuses to emit while
//! the module has any diagnostic (syntax errors included), so an
//! `Unsupported` HIR node can never reach output: unsupported constructs are
//! errors, not wrong code. Output contains no helper functions (ADR-0014)
//! and no host paths (ADR-0033): the source map names the package-relative
//! `.tg` path from the `SourceFile` input. All CST spans come from the HIR
//! source maps, never from the position-free HIR itself.

use std::path::PathBuf;

use oxc_allocator::{Allocator, ArenaVec, GetAllocator};
use oxc_ast::{
  ast::{
    Argument,
    ArrowFunctionBody,
    AssignmentOperator,
    AssignmentTarget,
    BindingIdentifier,
    BindingPattern,
    Declaration,
    Expression,
    FormalParameter,
    FormalParameterKind,
    FormalParameters,
    FunctionBody,
    FunctionType,
    IdentifierName,
    IdentifierReference,
    MemberExpression,
    ModuleDeclaration,
    SimpleAssignmentTarget,
    Statement,
    VariableDeclarationKind,
  },
  builder::AstBuilder,
};
use oxc_codegen::{Codegen, CodegenOptions, IndentChar};
use oxc_span::{SPAN, SourceType, Span};
use togi_db::{Db, SourceFile};
use togi_hir::{
  Body,
  BodySourceMap,
  Expr,
  ExprId,
  Item,
  ModuleItemTreeSourceMap,
  Param,
  Pattern,
  PatternId,
  Statement as HirStatement,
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
  let emitter = Emitter { builder };
  let source_owned = file.text(db).to_owned();
  let source_text = emitter.builder.allocator().alloc_str(&source_owned);

  let tree = togi_hir::module_item_tree_with_source_map(db, file);
  let mut body = ArenaVec::new_in(&emitter.builder);
  for item in &tree.tree.items {
    if let Some(statement) = emitter.lower_item(db, file, item, &tree.source_map) {
      body.push(statement);
    }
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

struct Emitter<'a> {
  builder: AstBuilder<'a>,
}

impl<'a> Emitter<'a> {
  fn alloc(&self, text: &str) -> &'a str {
    self.builder.allocator().alloc_str(text)
  }

  fn lower_item(
    &self,
    db: &dyn Db,
    file: SourceFile,
    item: &Item,
    tree_map: &ModuleItemTreeSourceMap,
  ) -> Option<Statement<'a>> {
    match item {
      Item::Function(fn_item) => {
        let with = togi_hir::function_body_with_source_map(db, file, fn_item.id);
        Some(self.lower_function(fn_item, &with.body, &with.source_map, tree_map))
      },
      Item::TopLevel(top_level) => {
        let with = togi_hir::function_body_with_source_map(db, file, top_level.id);
        // Top-level bodies have no tail and exactly the lowered statements.
        with
          .body
          .statements
          .first()
          .map(|stmt| self.lower_statement(&with.body, &with.source_map, stmt))
      },
      // Type declarations are erased from JavaScript. Imports carry a
      // lowering diagnostic until module resolution implements them, so
      // emission never reaches a clean module with one; returning nothing
      // keeps this function total either way.
      Item::Struct(_)
      | Item::Enum(_)
      | Item::TypeAlias(_)
      | Item::Import(_)
      | Item::Unsupported(_) => None,
    }
  }

  fn formal_params(
    &self,
    params: &[Param],
    ranges: &[TextRange],
    fallback: Span,
  ) -> oxc_allocator::ArenaBox<'a, FormalParameters<'a>> {
    let mut formal = ArenaVec::new_in(&self.builder);
    for (index, param) in params.iter().enumerate() {
      let param_span = ranges.get(index).copied().map_or(fallback, span_of);
      let pattern =
        BindingPattern::new_binding_identifier(param_span, self.ident(&param.name), &self.builder);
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

  fn block_statements(
    &self,
    body: &Body,
    map: &BodySourceMap,
    span: Span,
    statements: &[HirStatement],
    tail: Option<ExprId>,
  ) -> oxc_allocator::ArenaBox<'a, FunctionBody<'a>> {
    let mut lowered = ArenaVec::new_in(&self.builder);
    for stmt in statements {
      lowered.push(self.lower_statement(body, map, stmt));
    }
    if let Some(tail) = tail {
      lowered.push(Statement::new_return_statement(
        span_of(map.expr_range(tail)),
        Some(self.lower_expr(body, map, tail)),
        &self.builder,
      ));
    }
    FunctionBody::boxed(
      span,
      ArenaVec::new_in(&self.builder),
      lowered,
      &self.builder,
    )
  }

  fn lower_function(
    &self,
    item: &togi_hir::FnItem,
    body: &Body,
    map: &BodySourceMap,
    tree_map: &ModuleItemTreeSourceMap,
  ) -> Statement<'a> {
    let item_map = tree_map.item(item.id);
    let span = span_of(item_map.range);
    let params = self.formal_params(&body.params, &map.param_ranges, span);
    let function_body = self.block_statements(body, map, span, &body.statements, body.tail);
    let id = BindingIdentifier::new(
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

  fn lower_statement(
    &self,
    body: &Body,
    map: &BodySourceMap,
    stmt: &HirStatement,
  ) -> Statement<'a> {
    match stmt {
      HirStatement::Let { pattern, init, .. } => self.lower_let(body, map, *pattern, *init),
      HirStatement::Assign { target, value } => {
        let span = span_of(map.expr_range(*target));
        let target = self.lower_assignment_target(body, map, *target);
        let value = self.lower_expr(body, map, *value);
        Statement::new_expression_statement(
          span,
          Expression::new_assignment_expression(
            span,
            AssignmentOperator::Assign,
            target,
            value,
            &self.builder,
          ),
          &self.builder,
        )
      },
      HirStatement::Expr(expr) => Statement::new_expression_statement(
        span_of(map.expr_range(*expr)),
        self.lower_expr(body, map, *expr),
        &self.builder,
      ),
      // Unreachable when emission runs (a diagnostic exists); an empty
      // statement keeps totality without inventing semantics.
      HirStatement::Unsupported { .. } => Statement::new_empty_statement(SPAN, &self.builder),
    }
  }

  fn lower_assignment_target(
    &self,
    body: &Body,
    map: &BodySourceMap,
    id: ExprId,
  ) -> AssignmentTarget<'a> {
    let span = span_of(map.expr_range(id));
    match body.expr(id) {
      Expr::Name(name) => {
        let reference = IdentifierReference::boxed(span, self.ident(name), &self.builder);
        AssignmentTarget::from(SimpleAssignmentTarget::AssignmentTargetIdentifier(
          reference,
        ))
      },
      Expr::Member { .. } => match self.lower_expr(body, map, id) {
        Expression::StaticMemberExpression(member) => AssignmentTarget::from(
          SimpleAssignmentTarget::from(MemberExpression::StaticMemberExpression(member)),
        ),
        // Member expressions lower to static members above; anything else
        // is unreachable while emission runs.
        _ => self.placeholder_target(span),
      },
      // Index and other targets are unsupported expressions by now.
      _ => self.placeholder_target(span),
    }
  }

  fn placeholder_target(&self, span: Span) -> AssignmentTarget<'a> {
    let reference = IdentifierReference::boxed(span, self.ident("_"), &self.builder);
    AssignmentTarget::from(SimpleAssignmentTarget::AssignmentTargetIdentifier(
      reference,
    ))
  }

  fn lower_let(
    &self,
    body: &Body,
    map: &BodySourceMap,
    pattern: PatternId,
    init: ExprId,
  ) -> Statement<'a> {
    let span = span_of(map.pattern_range(pattern));
    let init_expr = || self.lower_expr(body, map, init);
    match body.pattern(pattern) {
      // `let _ = expr` binds nothing: keep the evaluation, drop the binding.
      Pattern::Bind { name, mutable } if name != "_" => {
        let kind = if *mutable {
          VariableDeclarationKind::Let
        } else {
          VariableDeclarationKind::Const
        };
        let binding = BindingPattern::new_binding_identifier(span, self.ident(name), &self.builder);
        let mut declarations = ArenaVec::new_in(&self.builder);
        declarations.push(oxc_ast::ast::VariableDeclarator::new(
          span,
          binding,
          None,
          Some(init_expr()),
          false,
          &self.builder,
        ));
        Statement::new_variable_declaration(span, kind, declarations, false, &self.builder)
      },
      _ => Statement::new_expression_statement(
        span_of(map.expr_range(init)),
        init_expr(),
        &self.builder,
      ),
    }
  }

  fn lower_closure(
    &self,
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
    let formal = self.formal_params(params, ranges, span);
    let arrow_body = match body.expr(closure_body) {
      Expr::Block { statements, tail } => {
        let statements = statements.clone();
        let tail = *tail;
        ArrowFunctionBody::FunctionBody(self.block_statements(
          body,
          map,
          span_of(map.expr_range(closure_body)),
          &statements,
          tail,
        ))
      },
      _ => ArrowFunctionBody::from(self.lower_expr(body, map, closure_body)),
    };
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

  fn lower_expr(&self, body: &Body, map: &BodySourceMap, id: ExprId) -> Expression<'a> {
    let span = span_of(map.expr_range(id));
    match body.expr(id) {
      Expr::Name(name) => Expression::new_identifier(span, self.ident(name), &self.builder),
      Expr::StringLiteral(value) =>
        Expression::new_string_literal(span, self.alloc(value), None, &self.builder),
      Expr::NumberLiteral(raw) => self.lower_number(span, raw),
      Expr::Member { object, name } => {
        let object = self.lower_expr(body, map, *object);
        let property = IdentifierName::new(span, self.ident(name), &self.builder);
        Expression::new_static_member_expression(span, object, property, false, &self.builder)
      },
      Expr::Call { callee, args } => {
        let callee = self.lower_expr(body, map, *callee);
        let mut arguments = ArenaVec::new_in(&self.builder);
        for arg in args {
          arguments.push(Argument::from(self.lower_expr(body, map, *arg)));
        }
        Expression::new_call_expression(span, callee, None, arguments, false, &self.builder)
      },
      Expr::Closure {
        params,
        body: inner,
        ..
      } => self.lower_closure(body, map, id, params, *inner),
      // Blocks in value position are flattened by a later ticket; the only
      // blocks lowered today are closure bodies, handled in `lower_closure`.
      Expr::Block { .. } | Expr::Unsupported { .. } =>
        Expression::new_null_literal(span, &self.builder),
    }
  }

  fn lower_number(&self, span: Span, raw: &str) -> Expression<'a> {
    if let Some(digits) = raw.strip_suffix('n') {
      let value = digits.replace('_', "");
      return Expression::new_big_int_literal(
        span,
        self.alloc(&value),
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

  fn ident(&self, name: &str) -> oxc_str::Ident<'a> {
    oxc_str::Ident::from_str_in(name, &self.builder)
  }
}

fn span_of(range: TextRange) -> Span {
  Span::new(u32::from(range.start()), u32::from(range.end()))
}

/// The `f64` value of a togi number literal (source forms with separators and
/// radix prefixes included), for the oxc node; the original raw text is kept
/// alongside and is what prints.
#[allow(clippy::cast_precision_loss)]
fn number_value(raw: &str) -> f64 {
  let cleaned: String = raw.chars().filter(|c| *c != '_').collect();
  if let Ok(value) = cleaned.parse::<f64>() {
    return value;
  }
  for (prefix, radix) in [("0x", 16), ("0o", 8), ("0b", 2)] {
    if let Some(digits) = cleaned.strip_prefix(prefix)
      && let Ok(value) = i64::from_str_radix(digits, radix)
    {
      return value as f64;
    }
  }
  0.0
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
  use super::{name, number_value};

  #[test]
  fn name_is_stable() {
    assert_eq!(name(), "togi_codegen");
  }

  #[test]
  fn parses_every_number_form() {
    assert_eq!(number_value("0"), 0.0);
    assert_eq!(number_value("1_000"), 1000.0);
    assert_eq!(number_value("3.25"), 3.25);
    assert_eq!(number_value("1e-9"), 1e-9);
    assert_eq!(number_value("0xFF"), 255.0);
    assert_eq!(number_value("0o17"), 15.0);
    assert_eq!(number_value("0b1010"), 10.0);
  }
}
