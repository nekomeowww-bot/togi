//! CST → HIR lowering, as salsa queries.
//!
//! `module_item_tree` reads signatures only (no bodies), `function_body`
//! lowers one item's body, and `module_diagnostics` concatenates the syntax,
//! item-tree and body diagnostics in source order. Unsupported constructs do
//! not stop lowering: they become `Unsupported` HIR nodes plus a
//! `togi/unsupported` diagnostic, and emission refuses to run while any
//! diagnostic exists.

use togi_db::{Db, Diagnostic, SourceFile};
use togi_syntax::{
  AnyTogiArgument,
  AnyTogiExpression,
  AnyTogiFunctionBody,
  AnyTogiItem,
  AnyTogiPathSegment,
  AnyTogiPattern,
  AnyTogiStatement,
  AstNode,
  FileKind,
  TextRange,
  TextSize,
  TogiBlockExpression,
  TogiLetStatement,
  TogiModule,
  TogiName,
};

use crate::{
  Body,
  Expr,
  ExprId,
  FnItem,
  Item,
  ItemId,
  ModuleExports,
  ModuleItemTree,
  Param,
  Pattern,
  PatternId,
  Statement,
  TopLevelItem,
  UnsupportedItem,
};

/// Lowers a module's item tree: names and kinds of items, imports and exports
/// are recorded, bodies are not (see `function_body`).
#[salsa::tracked(returns(clone))]
pub fn module_item_tree(db: &dyn Db, file: SourceFile) -> ModuleItemTree {
  let parsed = togi_db::parse(db, file);
  let cst_items = parsed
    .module()
    .map_or_else(Vec::new, |module| collect_items(&module));
  let mut items = Vec::new();
  let mut diagnostics = Vec::new();
  for (index, item) in cst_items.into_iter().enumerate() {
    let id = ItemId(u32::try_from(index).unwrap_or(u32::MAX));
    let range = item.range();
    let lowered = match &item {
      AnyTogiItem::TogiFnDeclaration(decl) => lower_fn_header(decl, id, range, &mut diagnostics),
      AnyTogiItem::TogiLetStatement(_) | AnyTogiItem::TogiExpressionStatement(_) =>
        Item::TopLevel(TopLevelItem { id, range }),
      AnyTogiItem::TogiBogusItem(_) => Item::Unsupported(UnsupportedItem {
        id,
        kind: "bogus items".to_owned(),
        range,
      }),
      other => {
        let kind = item_label(other);
        diagnostics.push(Diagnostic::unsupported(
          format!("not supported yet: {kind}"),
          range,
        ));
        Item::Unsupported(UnsupportedItem {
          id,
          kind: kind.to_owned(),
          range,
        })
      },
    };
    items.push(lowered);
  }
  ModuleItemTree { items, diagnostics }
}

/// The names a module exports: `export fn` names, in declaration order.
#[salsa::tracked(returns(clone))]
pub fn module_exports(db: &dyn Db, file: SourceFile) -> ModuleExports {
  let tree = module_item_tree(db, file);
  let names = tree
    .items
    .iter()
    .filter_map(|item| match item {
      Item::Function(item) if item.exported => Some(item.name.clone()),
      _ => None,
    })
    .collect();
  ModuleExports { names }
}

/// Lowers one item's body: a function body for `fn` items, a single statement
/// for top-level items, and an empty body for unsupported items.
#[salsa::tracked(returns(clone))]
pub fn function_body(db: &dyn Db, file: SourceFile, item: ItemId) -> Body {
  let tree = module_item_tree(db, file);
  let Some(item) = item.get(&tree) else {
    return Body::empty(Vec::new());
  };
  let parsed = togi_db::parse(db, file);
  let cst_items = parsed
    .module()
    .map_or_else(Vec::new, |module| collect_items(&module));
  let Some(cst_item) = cst_items.get(item.id().index()) else {
    return Body::empty(Vec::new());
  };
  let mut builder = BodyBuilder::default();
  match (item, cst_item) {
    (Item::Function(fn_item), AnyTogiItem::TogiFnDeclaration(decl)) => {
      let params = fn_item.params.clone();
      let (statements, tail) = lower_fn_body(&mut builder, decl);
      builder.finish(params, statements, tail)
    },
    (Item::TopLevel(_), AnyTogiItem::TogiLetStatement(stmt)) => {
      let statement = builder.lower_let(stmt);
      builder.finish(Vec::new(), vec![statement], None)
    },
    (Item::TopLevel(_), AnyTogiItem::TogiExpressionStatement(stmt)) => {
      let statement =
        builder.lower_statement(&AnyTogiStatement::TogiExpressionStatement(stmt.clone()));
      builder.finish(Vec::new(), vec![statement], None)
    },
    _ => Body::empty(Vec::new()),
  }
}

/// Every diagnostic for a file, from every stage, in source order: syntax
/// errors first or interleaved by range, then unsupported constructs.
#[salsa::tracked(returns(clone))]
pub fn module_diagnostics(db: &dyn Db, file: SourceFile) -> Vec<Diagnostic> {
  let mut diagnostics = Vec::new();
  if file.kind(db) == FileKind::Tgx {
    diagnostics.push(Diagnostic::unsupported(
      "not supported yet: .tgx (JSX) files",
      TextRange::empty(TextSize::from(0)),
    ));
  }
  let parsed = togi_db::parse(db, file);
  diagnostics.extend(parsed.diagnostics().iter().cloned());
  let tree = module_item_tree(db, file);
  diagnostics.extend(tree.diagnostics.iter().cloned());
  for item in &tree.items {
    diagnostics.extend(function_body(db, file, item.id()).diagnostics);
  }
  diagnostics.sort_by_key(|diagnostic| {
    diagnostic
      .range()
      .map_or(0, |range| u32::from(range.start()))
  });
  diagnostics
}

fn collect_items(module: &TogiModule) -> Vec<AnyTogiItem> {
  let list = module.items();
  let mut items = Vec::new();
  for item in &list {
    items.push(item);
  }
  items
}

fn lower_fn_header(
  decl: &togi_syntax::TogiFnDeclaration,
  id: ItemId,
  range: TextRange,
  diagnostics: &mut Vec<Diagnostic>,
) -> Item {
  if let Some(receiver) = decl.receiver() {
    diagnostics.push(Diagnostic::unsupported(
      "not supported yet: method declarations (fn Type::name)",
      receiver.range(),
    ));
    return Item::Unsupported(UnsupportedItem {
      id,
      kind: "method declarations".to_owned(),
      range,
    });
  }
  if let Some(attributes) = decl.attributes() {
    diagnostics.push(Diagnostic::unsupported(
      "not supported yet: attributes",
      attributes.range(),
    ));
  }
  if let Some(effects) = decl.effects() {
    diagnostics.push(Diagnostic::unsupported(
      "not supported yet: effect rows (with …)",
      effects.range(),
    ));
  }
  if let Some(contracts) = decl.contracts() {
    diagnostics.push(Diagnostic::unsupported(
      "not supported yet: contracts (requires/ensures)",
      contracts.range(),
    ));
  }
  // Type annotations and type parameters are erased: they do not affect the
  // JavaScript this ticket emits, so they are accepted and ignored.
  let Some(name_node) = decl.name().ok() else {
    return Item::Unsupported(UnsupportedItem {
      id,
      kind: "bogus items".to_owned(),
      range,
    });
  };
  Item::Function(FnItem {
    id,
    name: name_text(&name_node),
    name_range: name_node.range(),
    params: params_of(decl),
    exported: decl.export_token().is_some(),
    range,
  })
}

fn params_of(decl: &togi_syntax::TogiFnDeclaration) -> Vec<Param> {
  let Some(parameters) = decl.parameters().ok() else {
    return Vec::new();
  };
  let list = parameters.items();
  let mut params = Vec::new();
  for parameter in &list {
    match parameter.ok().and_then(|parameter| parameter.name().ok()) {
      Some(name) => params.push(Param {
        range: name.range(),
        name: name_text(&name),
      }),
      None => params.push(Param {
        range: decl.range(),
        name: "_".to_owned(),
      }),
    }
  }
  params
}

fn name_text(name: &TogiName) -> String {
  name
    .value_token()
    .ok()
    .map_or_else(String::new, |token| token.text_trimmed().to_owned())
}

fn lower_fn_body(
  builder: &mut BodyBuilder,
  decl: &togi_syntax::TogiFnDeclaration,
) -> (Vec<Statement>, Option<ExprId>) {
  let Some(body) = decl.body().ok() else {
    return (Vec::new(), None);
  };
  match body {
    AnyTogiFunctionBody::TogiExpressionBody(expr_body) => {
      let tail = expr_body
        .expression()
        .ok()
        .map(|expr| builder.lower_expr(&expr));
      (Vec::new(), tail)
    },
    AnyTogiFunctionBody::TogiBlockExpression(block) => builder.lower_block(&block),
  }
}

#[derive(Default)]
struct BodyBuilder {
  exprs: Vec<Expr>,
  expr_ranges: Vec<TextRange>,
  patterns: Vec<Pattern>,
  pattern_ranges: Vec<TextRange>,
  diagnostics: Vec<Diagnostic>,
}

impl BodyBuilder {
  fn finish(self, params: Vec<Param>, statements: Vec<Statement>, tail: Option<ExprId>) -> Body {
    Body {
      params,
      statements,
      tail,
      exprs: self.exprs,
      patterns: self.patterns,
      diagnostics: self.diagnostics,
      expr_ranges: self.expr_ranges,
      pattern_ranges: self.pattern_ranges,
    }
  }

  fn push_expr(&mut self, expr: Expr, range: TextRange) -> ExprId {
    let id = ExprId(u32::try_from(self.exprs.len()).unwrap_or(u32::MAX));
    self.exprs.push(expr);
    self.expr_ranges.push(range);
    id
  }

  fn push_pattern(&mut self, pattern: Pattern, range: TextRange) -> PatternId {
    let id = PatternId(u32::try_from(self.patterns.len()).unwrap_or(u32::MAX));
    self.patterns.push(pattern);
    self.pattern_ranges.push(range);
    id
  }

  /// An unsupported expression, with a diagnostic unless `quiet` (the syntax
  /// error for this node was already reported by the parser).
  fn unsupported_expr(&mut self, message: String, range: TextRange, quiet: bool) -> ExprId {
    if !quiet {
      self
        .diagnostics
        .push(Diagnostic::unsupported(message.clone(), range));
    }
    self.push_expr(Expr::Unsupported { message }, range)
  }

  fn lower_block(&mut self, block: &TogiBlockExpression) -> (Vec<Statement>, Option<ExprId>) {
    let list = block.statements();
    let mut statements: Vec<AnyTogiStatement> = Vec::new();
    for statement in &list {
      statements.push(statement);
    }
    // A block's last expression statement is its value, not a statement.
    let tail_expr = match statements.last() {
      Some(AnyTogiStatement::TogiExpressionStatement(stmt)) => stmt.expression().ok(),
      _ => None,
    };
    let body_count = if tail_expr.is_some() {
      statements.len() - 1
    } else {
      statements.len()
    };
    let mut lowered = Vec::new();
    for statement in &statements[.. body_count] {
      lowered.push(self.lower_statement(statement));
    }
    let tail = tail_expr.map(|expr| self.lower_expr(&expr));
    (lowered, tail)
  }

  fn lower_statement(&mut self, stmt: &AnyTogiStatement) -> Statement {
    match stmt {
      AnyTogiStatement::TogiLetStatement(stmt) => self.lower_let(stmt),
      AnyTogiStatement::TogiExpressionStatement(stmt) => stmt.expression().ok().map_or_else(
        // The parser already reported the missing expression.
        || Statement::Unsupported {
          message: "bogus statements".to_owned(),
        },
        |expr| Statement::Expr(self.lower_expr(&expr)),
      ),
      other => {
        let label = statement_label(other);
        let range = other.range();
        let message = format!("not supported yet: {label}");
        if !matches!(other, AnyTogiStatement::TogiBogusStatement(_)) {
          self
            .diagnostics
            .push(Diagnostic::unsupported(message.clone(), range));
        }
        Statement::Unsupported { message }
      },
    }
  }

  fn lower_let(&mut self, stmt: &TogiLetStatement) -> Statement {
    let range = stmt.range();
    let pattern = match stmt.pattern().ok() {
      Some(pattern) => self.lower_pattern(&pattern),
      None => self.push_pattern(
        Pattern::Unsupported {
          message: "bogus patterns".to_owned(),
        },
        range,
      ),
    };
    let init = match stmt.initializer().ok() {
      Some(expr) => self.lower_expr(&expr),
      None => self.unsupported_expr("bogus expressions".to_owned(), range, true),
    };
    if stmt.else_clause().is_some() {
      let message = "not supported yet: let-else statements".to_owned();
      self
        .diagnostics
        .push(Diagnostic::unsupported(message.clone(), range));
      return Statement::Unsupported { message };
    }
    Statement::Let { pattern, init }
  }

  fn lower_pattern(&mut self, pattern: &AnyTogiPattern) -> PatternId {
    let range = pattern.range();
    match pattern {
      AnyTogiPattern::TogiIdentifierPattern(identifier) => {
        let name = identifier
          .name()
          .ok()
          .map_or_else(String::new, |name| name_text(&name));
        let lowered = if name == "_" {
          Pattern::Wildcard
        } else {
          Pattern::Bind {
            name,
            mutable: identifier.mut_token().is_some(),
          }
        };
        self.push_pattern(lowered, range)
      },
      AnyTogiPattern::TogiWildcardPattern(_) => self.push_pattern(Pattern::Wildcard, range),
      other => {
        let label = pattern_label(other);
        let message = format!("not supported yet: {label}");
        let lowered = Pattern::Unsupported {
          message: message.clone(),
        };
        if !matches!(other, AnyTogiPattern::TogiBogusPattern(_)) {
          self
            .diagnostics
            .push(Diagnostic::unsupported(message, range));
        }
        self.push_pattern(lowered, range)
      },
    }
  }

  fn lower_expr(&mut self, expr: &AnyTogiExpression) -> ExprId {
    let range = expr.range();
    match expr {
      AnyTogiExpression::TogiNumberLiteralExpression(literal) => match literal.value_token().ok() {
        Some(token) => self.push_expr(Expr::NumberLiteral(token.text_trimmed().to_owned()), range),
        None => self.unsupported_expr("bogus expressions".to_owned(), range, true),
      },
      AnyTogiExpression::TogiStringLiteralExpression(literal) => match literal.value_token().ok() {
        Some(token) => self.push_expr(
          Expr::StringLiteral(decode_string_literal(token.text_trimmed())),
          range,
        ),
        None => self.unsupported_expr("bogus expressions".to_owned(), range, true),
      },
      AnyTogiExpression::TogiPathExpression(path) => self.lower_path(path, range),
      AnyTogiExpression::TogiMemberExpression(member) => {
        if member.type_arguments().is_some() {
          return self.unsupported_expr(
            "not supported yet: turbofish type arguments".to_owned(),
            range,
            false,
          );
        }
        let Some(object) = member.object().ok() else {
          return self.unsupported_expr("bogus expressions".to_owned(), range, true);
        };
        let object = self.lower_expr(&object);
        let name = member
          .member()
          .ok()
          .map_or_else(String::new, |name| name_text(&name));
        self.push_expr(Expr::Member { object, name }, range)
      },
      AnyTogiExpression::TogiCallExpression(call) => {
        let Some(callee) = call.callee().ok() else {
          return self.unsupported_expr("bogus expressions".to_owned(), range, true);
        };
        let callee = self.lower_expr(&callee);
        let mut args = Vec::new();
        if let Ok(arguments) = call.arguments() {
          let list = arguments.items();
          for argument in &list {
            match argument {
              Ok(AnyTogiArgument::AnyTogiExpression(arg)) => {
                args.push(self.lower_expr(&arg));
              },
              Ok(AnyTogiArgument::TogiNamedArgument(named)) => {
                let named_range = named.range();
                args.push(self.unsupported_expr(
                  "not supported yet: named arguments".to_owned(),
                  named_range,
                  false,
                ));
              },
              Err(_) => {
                args.push(self.unsupported_expr("bogus expressions".to_owned(), range, true));
              },
            }
          }
        }
        self.push_expr(Expr::Call { callee, args }, range)
      },
      other => {
        let label = expr_label(other);
        let quiet = matches!(other, AnyTogiExpression::TogiBogusExpression(_));
        self.unsupported_expr(format!("not supported yet: {label}"), range, quiet)
      },
    }
  }

  fn lower_path(&mut self, path: &togi_syntax::TogiPathExpression, range: TextRange) -> ExprId {
    if path.type_arguments().is_some() {
      return self.unsupported_expr(
        "not supported yet: turbofish type arguments".to_owned(),
        range,
        false,
      );
    }
    let list = path.segments();
    let mut segments: Vec<String> = Vec::new();
    for segment in &list {
      match segment {
        Ok(AnyTogiPathSegment::TogiName(name)) => segments.push(name_text(&name)),
        Ok(AnyTogiPathSegment::TogiSelf(_)) => {
          return self.unsupported_expr("not supported yet: self paths".to_owned(), range, false);
        },
        Err(_) => return self.unsupported_expr("bogus expressions".to_owned(), range, true),
      }
    }
    match segments.as_slice() {
      [name] => self.push_expr(Expr::Name(name.clone()), range),
      [] => self.unsupported_expr("bogus expressions".to_owned(), range, true),
      _ => self.unsupported_expr("not supported yet: paths with ::".to_owned(), range, false),
    }
  }
}

/// Decodes a plain (interpolation-free) string literal token: strips the
/// quotes and resolves backslash escapes with JavaScript semantics for the
/// common escapes (`\'`, `\n`, `\u{…}`); an unknown escape keeps the escaped
/// character. The grammar defines no other escape rules yet.
fn decode_string_literal(raw: &str) -> String {
  let inner = if raw.len() >= 2
    && ((raw.starts_with('\'') && raw.ends_with('\''))
      || (raw.starts_with('"') && raw.ends_with('"')))
  {
    &raw[1 .. raw.len() - 1]
  } else {
    raw
  };
  let mut decoded = String::with_capacity(inner.len());
  let mut chars = inner.chars().peekable();
  while let Some(character) = chars.next() {
    if character != '\\' {
      decoded.push(character);
      continue;
    }
    match chars.next() {
      None => decoded.push('\\'),
      Some(escaped) => decoded.push(decode_escape(escaped, &mut chars)),
    }
  }
  decoded
}

fn decode_escape(escaped: char, chars: &mut std::iter::Peekable<std::str::Chars<'_>>) -> char {
  match escaped {
    'n' => '\n',
    'r' => '\r',
    't' => '\t',
    '0' => '\0',
    'b' => '\u{8}',
    'f' => '\u{c}',
    'v' => '\u{b}',
    'u' => decode_unicode_escape(chars),
    'x' => decode_hex_escape(chars, 2),
    other => other,
  }
}

fn decode_unicode_escape(chars: &mut std::iter::Peekable<std::str::Chars<'_>>) -> char {
  if chars.peek() == Some(&'{') {
    chars.next();
    let mut hex = String::new();
    for character in chars.by_ref() {
      if character == '}' {
        break;
      }
      hex.push(character);
    }
    u32::from_str_radix(&hex, 16)
      .ok()
      .and_then(char::from_u32)
      .unwrap_or('\u{fffd}')
  } else {
    decode_hex_escape(chars, 4)
  }
}

fn decode_hex_escape(chars: &mut std::iter::Peekable<std::str::Chars<'_>>, digits: usize) -> char {
  let mut hex = String::new();
  while hex.len() < digits {
    match chars.peek() {
      Some(character) if character.is_ascii_hexdigit() => {
        hex.push(chars.next().expect("peeked a character"));
      },
      _ => break,
    }
  }
  u32::from_str_radix(&hex, 16)
    .ok()
    .and_then(char::from_u32)
    .unwrap_or('\u{fffd}')
}

const fn item_label(item: &AnyTogiItem) -> &'static str {
  match item {
    AnyTogiItem::TogiImportDeclaration(_) => "import declarations",
    AnyTogiItem::TogiExportNamedDeclaration(_) => "export declarations",
    AnyTogiItem::TogiExportAllDeclaration(_) => "export * declarations",
    AnyTogiItem::TogiExportDefaultDeclaration(_) => "export default declarations",
    AnyTogiItem::TogiFnDeclaration(_) => "fn declarations",
    AnyTogiItem::TogiStructDeclaration(_) => "struct declarations",
    AnyTogiItem::TogiEnumDeclaration(_) => "enum declarations",
    AnyTogiItem::TogiTypeAliasDeclaration(_) => "type alias declarations",
    AnyTogiItem::TogiAssignmentStatement(_) => "assignment statements",
    AnyTogiItem::TogiEffectDeclaration(_) => "effect declarations",
    AnyTogiItem::TogiEffectAliasDeclaration(_) => "effect alias declarations",
    AnyTogiItem::TogiLetStatement(_)
    | AnyTogiItem::TogiExpressionStatement(_)
    | AnyTogiItem::TogiBogusItem(_) => "bogus items",
  }
}

const fn statement_label(stmt: &AnyTogiStatement) -> &'static str {
  match stmt {
    AnyTogiStatement::TogiAssignmentStatement(_) => "assignment statements",
    AnyTogiStatement::TogiReturnStatement(_) => "return statements",
    AnyTogiStatement::TogiForStatement(_) => "for statements",
    AnyTogiStatement::TogiWhileStatement(_) => "while statements",
    AnyTogiStatement::TogiBreakStatement(_) => "break statements",
    AnyTogiStatement::TogiContinueStatement(_) => "continue statements",
    AnyTogiStatement::TogiBogusStatement(_)
    | AnyTogiStatement::TogiLetStatement(_)
    | AnyTogiStatement::TogiExpressionStatement(_) => "bogus statements",
  }
}

const fn pattern_label(pattern: &AnyTogiPattern) -> &'static str {
  match pattern {
    AnyTogiPattern::TogiTuplePattern(_) => "tuple patterns",
    AnyTogiPattern::TogiVariantPattern(_) => "variant patterns",
    AnyTogiPattern::TogiRecordPattern(_) => "record patterns",
    AnyTogiPattern::TogiLiteralPattern(_) => "literal patterns",
    AnyTogiPattern::TogiRestPattern(_) => "rest patterns",
    AnyTogiPattern::TogiBogusPattern(_)
    | AnyTogiPattern::TogiWildcardPattern(_)
    | AnyTogiPattern::TogiIdentifierPattern(_) => "bogus patterns",
  }
}

const fn expr_label(expr: &AnyTogiExpression) -> &'static str {
  match expr {
    AnyTogiExpression::TogiArrayExpression(_) => "array expressions",
    AnyTogiExpression::TogiAwaitExpression(_) => "await expressions (.await)",
    AnyTogiExpression::TogiBinaryExpression(_) => "binary expressions",
    AnyTogiExpression::TogiBooleanLiteralExpression(_) => "boolean literals",
    AnyTogiExpression::TogiClosureExpression(_) => "closures",
    AnyTogiExpression::TogiHandleExpression(_) => "handle expressions",
    AnyTogiExpression::TogiIfExpression(_) => "if expressions",
    AnyTogiExpression::TogiIndexExpression(_) => "index expressions",
    AnyTogiExpression::TogiJsxElementExpression(_)
    | AnyTogiExpression::TogiJsxFragmentExpression(_)
    | AnyTogiExpression::TogiJsxSelfClosingElementExpression(_) => "JSX expressions",
    AnyTogiExpression::TogiMatchExpression(_) => "match expressions",
    AnyTogiExpression::TogiNewExpression(_) => "new expressions",
    AnyTogiExpression::TogiParenthesizedExpression(_) => "parenthesized expressions",
    AnyTogiExpression::TogiPipeClosureExpression(_) => "pipe closures",
    AnyTogiExpression::TogiPipeExpression(_) => "pipe expressions (|>)",
    AnyTogiExpression::TogiPropagateExpression(_) => "propagate expressions (?)",
    AnyTogiExpression::TogiRangeExpression(_) => "range expressions",
    AnyTogiExpression::TogiRecordExpression(_) => "record expressions",
    AnyTogiExpression::TogiTemplateExpression(_) => "string interpolation",
    AnyTogiExpression::TogiTryExpression(_) => "try expressions (.try)",
    AnyTogiExpression::TogiTupleExpression(_) => "tuple expressions",
    AnyTogiExpression::TogiUnaryExpression(_) => "unary expressions",
    AnyTogiExpression::TogiUnsafeExpression(_) => "unsafe blocks",
    AnyTogiExpression::TogiBogusExpression(_)
    | AnyTogiExpression::TogiCallExpression(_)
    | AnyTogiExpression::TogiMemberExpression(_)
    | AnyTogiExpression::TogiNumberLiteralExpression(_)
    | AnyTogiExpression::TogiPathExpression(_)
    | AnyTogiExpression::TogiStringLiteralExpression(_) => "bogus expressions",
  }
}

#[cfg(test)]
mod tests {
  use super::decode_string_literal;

  #[test]
  fn decodes_plain_strings() {
    assert_eq!(decode_string_literal("'plain'"), "plain");
    assert_eq!(decode_string_literal("'it\\'s'"), "it's");
    assert_eq!(
      decode_string_literal("'escaped \\{brace}'"),
      "escaped {brace}"
    );
    assert_eq!(decode_string_literal("''"), "");
    assert_eq!(decode_string_literal(r"'a\nb\t\\'"), "a\nb\t\\");
    assert_eq!(decode_string_literal(r"'Aé'"), "Aé");
  }
}
