use togi_hir::{CallArg, ConstructorKind, Expr, ExprId, RecordField, ResolvedExpr};
use togi_syntax::TextRange;
use togi_types::Type;

use super::{
  Builder,
  paths::{escape_template, is_ident, key_text, quote_string},
};

impl Builder<'_> {
  pub(super) fn emit_expr_inner(&mut self, id: ExprId) -> bool {
    let start = self.text.len();
    let Some(expr) = self.ctx.body.exprs.get(id.index()).cloned() else {
      return false;
    };
    let ok = match &expr {
      Expr::StringLiteral(text) => {
        self.text.push_str(&quote_string(text));
        true
      },
      Expr::NumberLiteral(text) => {
        self.text.push_str(text);
        true
      },
      Expr::BooleanLiteral(value) => {
        self.text.push_str(if *value { "true" } else { "false" });
        true
      },
      Expr::Name(name) => self.emit_name(id, name),
      Expr::Path(segments) => self.emit_path(id, segments),
      Expr::Member { object, name } => {
        if !self.emit_expr(*object) {
          return false;
        }
        if is_ident(name) {
          self.text.push('.');
          self.text.push_str(name);
        } else {
          self.text.push('[');
          self.text.push_str(&quote_string(name));
          self.text.push(']');
        }
        true
      },
      Expr::Index { object, index } => {
        if !self.emit_expr(*object) {
          return false;
        }
        self.text.push('[');
        self.emit_arg(*index);
        self.text.push(']');
        true
      },
      Expr::Call { callee, args, .. } => self.emit_call(id, *callee, args),
      Expr::New { callee, args } => self.emit_new(*callee, args),
      Expr::Array(elems) | Expr::Tuple(elems) => {
        self.text.push('[');
        for (i, elem) in elems.iter().enumerate() {
          if i > 0 {
            self.text.push_str(", ");
          }
          self.emit_arg(*elem);
        }
        self.text.push(']');
        true
      },
      Expr::Record { fields } => self.emit_record(fields),
      Expr::Template { quasis, exprs } => self.emit_template(quasis, exprs),
      Expr::Await(inner) => {
        self.text.push_str("(await ");
        if !self.emit_expr(*inner) {
          return false;
        }
        self.text.push(')');
        true
      },
      Expr::Try(inner) | Expr::Propagate(inner) | Expr::Unsafe(inner) => self.emit_expr(*inner),
      Expr::Spread(inner) => {
        self.text.push_str("...");
        self.emit_expr(*inner)
      },
      Expr::Pipe { left, right } => self.emit_pipe(*left, *right),
      Expr::Closure { params, body, .. } => self.emit_closure(params, *body),
      _ => false,
    };
    if ok {
      self.record(start, self.ctx.range(id));
    }
    ok
  }

  pub(super) fn emit_name(&mut self, id: ExprId, name: &str) -> bool {
    if let Some(ResolvedExpr::Constructor(target)) = self.ctx.resolved.get(&id).cloned() {
      return self.emit_bare_constructor(&target);
    }
    if self.ctx.resolved.contains_key(&id) {
      return false;
    }
    if !is_ident(name) {
      return false;
    }
    if self.in_scope(name) || self.checker.imported_locals.contains(name) {
      // An arrow parameter shadows any import/global of its name.
      self.text.push_str(name);
      return true;
    }
    let shadowed_global = togi_hir::JS_GLOBALS.contains(&name)
      && !self.ctx.declared_names.contains(name)
      && !self.checker.module_value_names.contains(name);
    if !shadowed_global {
      let ty = self.ctx.expr_type(id).unwrap_or_else(Type::unknown);
      self.declare(name, &ty, id);
    }
    self.text.push_str(name);
    true
  }

  pub(super) fn emit_path(&mut self, id: ExprId, segments: &[String]) -> bool {
    match self.ctx.resolved.get(&id).cloned() {
      Some(ResolvedExpr::Number(name)) => {
        self.text.push_str(&name);
        true
      },
      Some(ResolvedExpr::Constructor(target)) => self.emit_bare_constructor(&target),
      _ => segments.len() == 1 && self.emit_name(id, &segments[0]),
    }
  }

  pub(super) fn emit_bare_constructor(&mut self, target: &togi_hir::ConstructorTarget) -> bool {
    match target.kind {
      ConstructorKind::Variant if target.fields.is_empty() => {
        self.text.push_str(&quote_string(&target.name));
        true
      },
      ConstructorKind::None => {
        self.text.push_str("undefined");
        true
      },
      _ => false,
    }
  }

  pub(super) fn emit_call(&mut self, id: ExprId, callee: ExprId, args: &[CallArg]) -> bool {
    if let Some(ResolvedExpr::Constructor(target)) = self.ctx.resolved.get(&id) {
      let target = target.clone();
      return self.emit_constructor_call(&target, args);
    }
    if self
      .ctx
      .types
      .intrinsic_calls
      .iter()
      .any(|(call, _)| *call == id)
      || self
        .ctx
        .types
        .method_calls
        .iter()
        .any(|(call, _)| *call == id)
    {
      return false;
    }
    if let Some(ResolvedExpr::BuiltinNew(name)) = self.ctx.resolved.get(&callee).cloned() {
      self.text.push_str("new ");
      self.text.push_str(&name);
      self.text.push('(');
      self.emit_positional_args(args);
      self.text.push(')');
      return true;
    }
    if self.ctx.resolved.contains_key(&callee) {
      return false;
    }
    let cp = self.checkpoint();
    if !self.emit_expr(callee) {
      self.rollback(cp);
      return false;
    }
    self.text.push('(');
    self.emit_positional_args(args);
    self.text.push(')');
    true
  }

  pub(super) fn emit_positional_args(&mut self, args: &[CallArg]) {
    let mut first = true;
    for arg in args {
      match arg {
        CallArg::Positional(expr) | CallArg::Spread(expr) => {
          if !first {
            self.text.push_str(", ");
          }
          first = false;
          if matches!(arg, CallArg::Spread(_)) {
            self.text.push_str("...");
          }
          self.emit_arg(*expr);
        },
        CallArg::Named { value, .. } => {
          // Named arguments only occur on constructors (handled
          // separately); keep the value so arity stays honest.
          if !first {
            self.text.push_str(", ");
          }
          first = false;
          self.emit_arg(*value);
        },
      }
    }
  }

  fn emit_new(&mut self, callee: ExprId, args: &[ExprId]) -> bool {
    let cp = self.checkpoint();
    if !self.emit_expr(callee) {
      self.rollback(cp);
      return false;
    }
    let callee_text = self.text[cp.0 ..].to_owned();
    let callee_spans: Vec<(usize, usize, TextRange)> = self.spans[cp.1 ..]
      .iter()
      .map(|(s, e, r)| (*s + 4, *e + 4, *r))
      .collect();
    self.rollback(cp);
    self.text.push_str("new ");
    self.text.push_str(&callee_text);
    self.spans.extend(callee_spans);
    self.text.push('(');
    for (i, arg) in args.iter().enumerate() {
      if i > 0 {
        self.text.push_str(", ");
      }
      self.emit_arg(*arg);
    }
    self.text.push(')');
    true
  }

  fn emit_record(&mut self, fields: &[RecordField]) -> bool {
    self.text.push_str("{ ");
    let mut first = true;
    for field in fields {
      if !first {
        self.text.push_str(", ");
      }
      first = false;
      match field {
        RecordField::Field { key, value } => {
          self.text.push_str(&key_text(key));
          self.text.push_str(": ");
          self.emit_arg(*value);
        },
        RecordField::Spread(base) => {
          self.text.push_str("...");
          self.emit_arg(*base);
        },
      }
    }
    self.text.push_str(" }");
    true
  }

  fn emit_template(&mut self, quasis: &[String], exprs: &[ExprId]) -> bool {
    self.text.push('`');
    for (i, quasi) in quasis.iter().enumerate() {
      self.text.push_str(&escape_template(quasi));
      if let Some(expr) = exprs.get(i) {
        self.text.push_str("${");
        self.emit_arg(*expr);
        self.text.push('}');
      }
    }
    self.text.push('`');
    true
  }
}
