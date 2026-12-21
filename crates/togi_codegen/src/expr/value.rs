use std::collections::BTreeSet;

use oxc_ast::ast::Statement;
use oxc_span::Span;
use togi_hir::{self, Body, BodySourceMap, Expr, ExprId, IfCondition, Statement as HirStatement};

use crate::{
  effects::handle::HandleParts,
  emitter::{Emitter, PatternUseCtx, span_of},
  expr::{intrinsic::IntrinsicParts, match_expr::MatchParts, try_expr::PropagateParts},
};

/// The parts of an `if` expression, bundled for the lowering helpers.
#[derive(Clone, Copy)]
pub struct IfParts {
  pub condition: IfCondition,
  pub then_branch: ExprId,
  pub else_branch: Option<ExprId>,
  pub span: Span,
}

/// Where a flattening expression's value goes: assigned to an
/// already-declared variable, returned from the enclosing function
/// (tail position), or discarded (statement position). Position-aware
/// emission lets a `match` in tail position `return` from each arm and
/// a statement `match` emit its arm bodies as plain statements, with
/// no result temporary in either case.
#[derive(Clone, PartialEq, Eq)]
pub enum ValueTarget {
  Assign(String),
  Return,
  Discard,
}

impl ValueTarget {
  pub fn assign(name: &str) -> Self {
    Self::Assign(name.to_owned())
  }
}

impl<'a> Emitter<'a> {
  /// Function-body contents: statements, then the tail as `return`.
  /// The current scope must already own the parameters' bindings.
  pub fn emit_body_contents(
    &mut self,
    body: &Body,
    map: &BodySourceMap,
    statements: &[HirStatement],
    tail: Option<ExprId>,
    skip_statements: &BTreeSet<usize>,
    sink: &mut Vec<Statement<'a>>,
  ) {
    self.pre_bind_local_fns(statements);
    for (index, stmt) in statements.iter().enumerate() {
      if skip_statements.contains(&index) {
        continue;
      }
      // A `let` pattern's uninformed leaves fall back to how the
      // following statements (and the tail) use them.
      let use_ctx = matches!(stmt, HirStatement::Let { .. }).then(|| PatternUseCtx::Following {
        statements: statements[index + 1 ..].to_vec(),
        tail,
        bodies: Vec::new(),
      });
      let saved_use_ctx = std::mem::replace(&mut self.pattern_use_ctx, use_ctx);
      if tail.is_none()
        && index + 1 == statements.len()
        && let HirStatement::Expr(expr) = stmt
        && self.emit_tail_self_call(*expr, body, map, sink)
      {
        self.pattern_use_ctx = saved_use_ctx;
        continue;
      }
      self.lower_statement_into(body, map, stmt, sink);
      self.pattern_use_ctx = saved_use_ctx;
    }
    if let Some(tail) = tail {
      self.emit_value_to(tail, ValueTarget::Return, body, map, sink);
    }
  }

  /// A block expression's contents in the current scope (the caller
  /// pushes/pops the scope owning this block). The tail goes to
  /// `target`: assigned to that already-declared name, returned, or
  /// emitted as an expression statement.
  pub fn emit_block_contents(
    &mut self,
    body: &Body,
    map: &BodySourceMap,
    block_id: ExprId,
    sink: &mut Vec<Statement<'a>>,
    target: ValueTarget,
  ) {
    let Expr::Block { statements, tail } = body.expr(block_id).clone() else {
      return;
    };
    self.pre_bind_local_fns(&statements);
    for (index, stmt) in statements.iter().enumerate() {
      // A `let` pattern's uninformed leaves fall back to how the
      // following statements (and the tail) use them.
      let use_ctx = matches!(stmt, HirStatement::Let { .. }).then(|| PatternUseCtx::Following {
        statements: statements[index + 1 ..].to_vec(),
        tail,
        bodies: Vec::new(),
      });
      let saved_use_ctx = std::mem::replace(&mut self.pattern_use_ctx, use_ctx);
      self.lower_statement_into(body, map, stmt, sink);
      self.pattern_use_ctx = saved_use_ctx;
    }
    if let Some(tail) = tail {
      self.emit_value_to(tail, target, body, map, sink);
    }
  }

  /// Emits `id` for `target`: a `Never` expression is its own
  /// statement; a flattening expression (`match`, a non-ternary `if`,
  /// a block, `unsafe`) writes the target directly; anything else is
  /// lowered to a value and assigned, returned, or stated as the
  /// target calls for.
  pub fn emit_value_to(
    &mut self,
    id: ExprId,
    target: ValueTarget,
    body: &Body,
    map: &BodySourceMap,
    sink: &mut Vec<Statement<'a>>,
  ) {
    match target {
      ValueTarget::Assign(target) => self.assign_expr_to(id, &target, body, map, sink),
      ValueTarget::Discard => self.lower_expr_statement_into(id, body, map, sink),
      ValueTarget::Return => {
        if self.emit_tail_self_call(id, body, map, sink) {
          return;
        }
        if self.is_never_statement_expr(body, id) {
          self.lower_expr_statement_into(id, body, map, sink);
          return;
        }
        let span = span_of(map.expr_range(id));
        match body.expr(id).clone() {
          Expr::Match { subject, arms } => {
            self.lower_match_into(
              MatchParts {
                id,
                subject,
                arms: &arms,
                target: ValueTarget::Return,
                span,
              },
              body,
              map,
              sink,
            );
          },
          Expr::If { .. } if self.ternary_parts(body, id).is_none() || self.tco.is_some() => {
            let Expr::If {
              condition,
              then_branch,
              else_branch,
            } = body.expr(id).clone()
            else {
              unreachable!("checked by the match guard");
            };
            self.lower_if_to_target(
              IfParts {
                condition,
                then_branch,
                else_branch,
                span,
              },
              &ValueTarget::Return,
              body,
              map,
              sink,
            );
          },
          Expr::Unsafe(block) => {
            self.push_inline_scope();
            self.emit_block_contents(body, map, block, sink, ValueTarget::Return);
            self.pop_scope();
          },
          Expr::Block { .. } => {
            self.push_inline_scope();
            self.emit_block_contents(body, map, id, sink, ValueTarget::Return);
            self.pop_scope();
          },
          Expr::Handle { expr, clauses } => {
            self.lower_handle_to(
              HandleParts {
                id,
                expr,
                clauses: &clauses,
                target: &ValueTarget::Return,
              },
              body,
              map,
              sink,
            );
          },
          _ => {
            let value = self.lower_expr(body, map, id, sink);
            self.emit_return_into(span, Some(value), body, map, sink);
          },
        }
      },
    }
  }

  /// Evaluates `id` and assigns the result to the already-declared
  /// JavaScript variable `target`, flattening conditionals into `sink`.
  #[allow(
    clippy::too_many_lines,
    reason = "one arm per flattening expression kind, mirroring emit_value_to"
  )]
  pub fn assign_expr_to(
    &mut self,
    id: ExprId,
    target: &str,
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
      } if self.ternary_parts(body, id).is_none() => {
        self.lower_if_to_target(
          IfParts {
            condition,
            then_branch,
            else_branch,
            span,
          },
          &ValueTarget::assign(target),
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
            target: ValueTarget::assign(target),
            span,
          },
          body,
          map,
          sink,
        );
      },
      Expr::Unsafe(block) => {
        self.push_inline_scope();
        self.emit_block_contents(body, map, block, sink, ValueTarget::assign(target));
        self.pop_scope();
      },
      Expr::Block { .. } => {
        self.push_inline_scope();
        self.emit_block_contents(body, map, id, sink, ValueTarget::assign(target));
        self.pop_scope();
      },
      Expr::Handle { expr, clauses } => {
        let target = ValueTarget::assign(target);
        self.lower_handle_to(
          HandleParts {
            id,
            expr,
            clauses: &clauses,
            target: &target,
          },
          body,
          map,
          sink,
        );
      },
      Expr::Try(argument) => {
        self.lower_try_to(argument, span, target, body, map, sink);
      },
      Expr::Propagate(argument) => {
        self.lower_propagate_to(
          PropagateParts {
            id,
            argument,
            target,
            span,
          },
          body,
          map,
          sink,
        );
      },
      Expr::Call { callee, args, .. } if self.intrinsic_calls.contains_key(&id.0) => {
        if let Some(Expr::Member { object, name }) = body.exprs.get(callee.index()).cloned() {
          self.lower_intrinsic_to(
            IntrinsicParts {
              id,
              object,
              name: &name,
              args: &args,
              span,
            },
            target,
            body,
            map,
            sink,
          );
        }
      },
      _ => {
        let value = self.lower_expr(body, map, id, sink);
        sink.push(self.assign_to(span, target, value));
      },
    }
  }
}
