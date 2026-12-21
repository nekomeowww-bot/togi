//! The `sumu/pedantic-copy` rule (ADR-0006/0024): a warning at each
//! aliasing copy site (`let ys = xs`) whose source binding is still
//! used afterwards, where the copy is a real one — the source holds
//! an `Array`/`Map`/`Set` or a record, the value shapes codegen
//! clones on binding. No warning when the source is dead after the
//! copy, and none for primitives or reference types (`JsArray` goes
//! through the same code path with no clone). A one-field newtype
//! struct (`struct UserId(Int)`) is not a copyable record shape:
//! codegen excludes it (its runtime value is its payload, not an
//! object), so a binding of a newtype type is no more copyable
//! than a binding of the payload type.
//!
//! Like the other rules here this is syntax-layer analysis (see the
//! crate docs): a binding counts as copyable when its own
//! declaration proves it — an `Array`/`Map`/`Set`/record type
//! annotation (through a local alias or non-newtype struct name,
//! declared in this file or any other package file — an imported
//! plain struct is cloned by codegen just the same),
//! an array or record literal, a `Map::new()`/`Set::new()`
//! construction, or a copy of an already-copyable binding. Later
//! use reuses the reference collection the unused-binding rules
//! already gather, scoped to the source declaration and stopped
//! at a shadowing redeclaration of the same name — including a
//! name bound by a destructuring pattern (`let [xs] = ys` shadows
//! an earlier `xs`), a match-arm pattern (`Some(xs) => xs` reads
//! the arm's binding), or an `if let`/`while let` pattern. A copy
//! inside a loop body whose source is referenced anywhere in
//! that body (before the copy included) or in the loop's
//! condition/iterable is still used: on the next iteration the
//! source is live again when the copy re-executes.

use std::collections::{BTreeMap, BTreeSet};

use togi_syntax::{
  AstNode as _,
  TextRange,
  TogiIdentifierPattern,
  TogiLetCondition,
  TogiLetStatement,
  TogiMatchArm,
  TogiParameter,
  TogiPathExpression,
  TogiPipeParameter,
  TogiStructDeclaration,
  TogiSyntaxKind,
  TogiSyntaxNode,
  TogiTypeAliasDeclaration,
  TogiTypeAnnotation,
};

use super::{
  helpers::{compact_text, name_info, unwrap_parenthesized},
  unused::enclosing_scope_range,
};
use crate::{LintDiagnostic, PEDANTIC_COPY_CODE, Severity, allow::State};

/// One whole-pattern binding whose copyability the rule could
/// decide from its declaration.
struct Decl {
  name: String,
  name_range: TextRange,
  scope: TextRange,
  copyable: bool,
}

pub fn check_pedantic_copies(
  db: &togi_db::Database,
  package: togi_db::Package,
  root: &TogiSyntaxNode,
  state: &mut State,
) {
  let (mut structs, aliases) = collect_type_names(root);
  // A plain struct declared in another package file is cloned by
  // codegen on binding just like a local one, so its name counts
  // as copyable here too (same newtype exclusion as codegen).
  for file in package.files(db).iter().copied() {
    let (other_structs, _) = collect_type_names(&togi_db::parse(db, file).syntax());
    structs.extend(other_structs);
  }
  let mut decls = collect_decls(root, &structs, &aliases);
  decls.sort_by_key(|decl| decl.name_range.start());
  // A copy of an already-copyable binding is itself copyable; the
  // declarations are now in source order, so one pass propagates
  // that through chains (`let ys = xs` after an array literal).
  let mut resolved: Vec<Decl> = Vec::with_capacity(decls.len());
  for raw in decls {
    let copyable = raw
      .init_name
      .as_ref()
      .is_some_and(|(name, range)| nearest_copyable(&resolved, name, range.start(), None));
    resolved.push(Decl {
      name: raw.name,
      name_range: raw.name_range,
      scope: raw.scope,
      copyable: raw.copyable || copyable,
    });
  }
  let decls = resolved;
  let rebinding_ranges = rebinding_ranges(root);

  for node in root.descendants() {
    if node.kind() != TogiSyntaxKind::TOGI_LET_STATEMENT {
      continue;
    }
    let Some(let_stmt) = TogiLetStatement::cast(node.clone()) else {
      continue;
    };
    let Ok(pattern) = let_stmt.pattern() else {
      continue;
    };
    if pattern.syntax().kind() != TogiSyntaxKind::TOGI_IDENTIFIER_PATTERN {
      continue;
    }
    let Some(target) = TogiIdentifierPattern::cast(pattern.syntax().clone())
      .and_then(|id| id.name().ok())
      .map(|name| name_info(&name))
    else {
      continue;
    };
    if target.0 == "_" || target.0.starts_with('_') {
      continue;
    }
    let Ok(initializer) = let_stmt.initializer() else {
      continue;
    };
    let Some((source, source_range)) = bare_name_read(&unwrap_parenthesized(initializer.syntax()))
    else {
      continue;
    };
    if source == target.0 {
      continue;
    }
    let Some(source_decl) = nearest_decl(&decls, &source, source_range.start(), Some(target.1))
    else {
      continue;
    };
    if !source_decl.copyable {
      continue;
    }
    let copy_end = node.text_range_with_trivia().end();
    let used_later = used_after_copy(
      &state.references,
      &decls,
      &source,
      source_decl,
      copy_end,
      &rebinding_ranges,
    );
    // A reference earlier in the same loop body is a later use on
    // the next iteration, when the copy executes again.
    let used_in_loop = used_in_enclosing_loop_body(
      &node,
      &decls,
      &source,
      source_decl,
      source_range,
      &rebinding_ranges,
      &state.references,
    );
    if !used_later && !used_in_loop {
      continue;
    }
    state.push(
      LintDiagnostic::new(
        PEDANTIC_COPY_CODE,
        Severity::Warning,
        format!(
          "copying `{source}` into `{}` while `{source}` is still used afterwards",
          target.0
        ),
        source_range,
      )
      .with_hint(format!(
        "`{source}` stays live after this copy, so the value is copied here; \
         restructure to avoid the copy (mutate one binding, or copy after \
         the last use of `{source}`)"
      )),
    );
  }
}

/// Bare rebinding (`xs = ...`) does not read the copied value, but
/// a member/index assignment (`r.x = ...`) does, so only the
/// former ranges are excluded from later-use references.
fn rebinding_ranges(root: &TogiSyntaxNode) -> BTreeSet<TextRange> {
  root
    .descendants()
    .filter_map(|node| {
      if node.kind() != TogiSyntaxKind::TOGI_ASSIGNMENT_STATEMENT {
        return None;
      }
      let assign = togi_syntax::TogiAssignmentStatement::cast(node)?;
      let target = assign.target().ok()?;
      bare_name_read(&unwrap_parenthesized(target.syntax())).map(|(_, range)| range)
    })
    .collect()
}

/// Whether `source` is referenced after the copy at `copy_end`
/// within the source declaration's scope, ignoring bare
/// rebinding writes and references a shadowing redeclaration
/// (simple or pattern) has claimed for itself.
fn used_after_copy(
  references: &[(String, TextRange)],
  decls: &[Decl],
  source: &str,
  source_decl: &Decl,
  copy_end: togi_syntax::TextSize,
  rebinding: &BTreeSet<TextRange>,
) -> bool {
  references.iter().any(|(name, range)| {
    *name == source
      && range.start() >= copy_end
      && range.start() >= source_decl.scope.start()
      && range.end() <= source_decl.scope.end()
      && !rebinding.contains(range)
      && !shadowed_before(decls, source, copy_end, *range)
  })
}

/// A declaration before its copyability is resolved: the annotation
/// and literal evidence directly, plus a bare-name initializer whose
/// copyability a later pass propagates.
struct RawDecl {
  name: String,
  name_range: TextRange,
  scope: TextRange,
  copyable: bool,
  init_name: Option<(String, TextRange)>,
}

fn collect_decls(
  root: &TogiSyntaxNode,
  structs: &BTreeSet<String>,
  aliases: &BTreeMap<String, TogiSyntaxNode>,
) -> Vec<RawDecl> {
  let mut decls = Vec::new();
  for node in root.descendants() {
    if push_scoped_pattern_bindings(&node, &mut decls) {
      continue;
    }
    match node.kind() {
      TogiSyntaxKind::TOGI_LET_STATEMENT => {
        let Some(let_stmt) = TogiLetStatement::cast(node.clone()) else {
          continue;
        };
        let Ok(pattern) = let_stmt.pattern() else {
          continue;
        };
        let scope = enclosing_scope_range(&node);
        let Some((name, range)) = simple_pattern_name(&pattern.syntax().clone()) else {
          // A destructuring pattern binds each nested name; those
          // redeclarations shadow an earlier same-name binding (and
          // are not themselves provably copyable).
          push_pattern_bindings(&mut decls, pattern.syntax(), scope);
          continue;
        };
        let mut copyable = annotation_is_copyable(let_stmt.type_annotation(), structs, aliases);
        let mut init_name = None;
        if !copyable && let Ok(initializer) = let_stmt.initializer() {
          let init = unwrap_parenthesized(initializer.syntax());
          copyable = initializer_is_copyable(&init);
          if !copyable {
            init_name = bare_name_read(&init);
          }
        }
        decls.push(RawDecl {
          name,
          name_range: range,
          scope,
          copyable,
          init_name,
        });
      },
      TogiSyntaxKind::TOGI_PARAMETER => {
        let Some(param) = TogiParameter::cast(node.clone()) else {
          continue;
        };
        let Ok(pattern) = param.pattern() else {
          continue;
        };
        let scope = enclosing_scope_range(&node);
        let Some((name, range)) = simple_pattern_name(&pattern.syntax().clone()) else {
          push_pattern_bindings(&mut decls, pattern.syntax(), scope);
          continue;
        };
        let copyable = annotation_is_copyable(param.type_annotation(), structs, aliases);
        decls.push(RawDecl {
          name,
          name_range: range,
          scope,
          copyable,
          init_name: None,
        });
      },
      TogiSyntaxKind::TOGI_FOR_STATEMENT => {
        let Some(for_stmt) = togi_syntax::TogiForStatement::cast(node) else {
          continue;
        };
        let Ok(pattern) = for_stmt.pattern() else {
          continue;
        };
        let Ok(body) = for_stmt.body() else {
          continue;
        };
        // A `for` binding is in scope only in the loop body, which
        // is the range a later reference must fall in to count (or
        // be shadowed) as belonging to it.
        let scope = body.syntax().text_range_with_trivia();
        push_pattern_bindings(&mut decls, pattern.syntax(), scope);
      },
      TogiSyntaxKind::TOGI_PIPE_PARAMETER => {
        let Some(param) = TogiPipeParameter::cast(node.clone()) else {
          continue;
        };
        let Ok(name_node) = param.name() else {
          continue;
        };
        let (name, range) = name_info(&name_node);
        let copyable = annotation_is_copyable(param.type_annotation(), structs, aliases);
        decls.push(RawDecl {
          name,
          name_range: range,
          scope: enclosing_scope_range(&node),
          copyable,
          init_name: None,
        });
      },
      _ => {},
    }
  }
  decls
}

/// Record the pattern bindings of a match arm (in scope over the
/// whole arm, so `Some(xs) => xs` reads the arm's `xs`) or of an
/// `if let`/`while let` condition (in scope over the then-branch/
/// body only). Returns whether `node` was such a construct.
fn push_scoped_pattern_bindings(node: &TogiSyntaxNode, decls: &mut Vec<RawDecl>) -> bool {
  match node.kind() {
    TogiSyntaxKind::TOGI_MATCH_ARM => {
      let Some(arm) = TogiMatchArm::cast(node.clone()) else {
        return false;
      };
      let Ok(pattern) = arm.pattern() else {
        return false;
      };
      push_pattern_bindings(decls, pattern.syntax(), node.text_range_with_trivia());
      true
    },
    TogiSyntaxKind::TOGI_LET_CONDITION => {
      let Some(condition) = TogiLetCondition::cast(node.clone()) else {
        return false;
      };
      let Ok(pattern) = condition.pattern() else {
        return false;
      };
      push_pattern_bindings(decls, pattern.syntax(), let_condition_scope(node));
      true
    },
    _ => false,
  }
}

/// The range an `if let`/`while let` pattern binding is visible
/// over: the `then` branch of the `if`, or the body of the
/// `while`.
fn let_condition_scope(node: &TogiSyntaxNode) -> TextRange {
  if let Some(parent) = node.parent() {
    match parent.kind() {
      TogiSyntaxKind::TOGI_IF_EXPRESSION => {
        if let Some(if_expression) = togi_syntax::TogiIfExpression::cast(parent)
          && let Ok(branch) = if_expression.then_branch()
        {
          return branch.syntax().text_range_with_trivia();
        }
      },
      TogiSyntaxKind::TOGI_WHILE_STATEMENT => {
        if let Some(while_statement) = togi_syntax::TogiWhileStatement::cast(parent)
          && let Ok(body) = while_statement.body()
        {
          return body.syntax().text_range_with_trivia();
        }
      },
      _ => {},
    }
  }
  node.text_range_with_trivia()
}

/// Local struct names (plain-object records) and type aliases by
/// name. One-field newtype structs are excluded, matching codegen:
/// their runtime value is the payload, so binding one emits no
/// copy (`stmt.rs`'s plain-object nominals require the field list
/// to not be a single unnamed field).
fn collect_type_names(
  root: &TogiSyntaxNode,
) -> (BTreeSet<String>, BTreeMap<String, TogiSyntaxNode>) {
  let mut structs = BTreeSet::new();
  let mut aliases = BTreeMap::new();
  for node in root.descendants() {
    match node.kind() {
      TogiSyntaxKind::TOGI_STRUCT_DECLARATION => {
        if let Some(decl) = TogiStructDeclaration::cast(node)
          && !is_one_field_newtype(&decl)
          && let Ok(name) = decl.name()
        {
          structs.insert(name_info(&name).0);
        }
      },
      TogiSyntaxKind::TOGI_TYPE_ALIAS_DECLARATION => {
        if let Some(decl) = TogiTypeAliasDeclaration::cast(node)
          && let Ok(name) = decl.name()
          && let Ok(ty) = decl.ty()
        {
          aliases.insert(name_info(&name).0, ty.syntax().clone());
        }
      },
      _ => {},
    }
  }
  (structs, aliases)
}

fn simple_pattern_name(pattern: &TogiSyntaxNode) -> Option<(String, TextRange)> {
  if pattern.kind() != TogiSyntaxKind::TOGI_IDENTIFIER_PATTERN {
    return None;
  }
  let id = TogiIdentifierPattern::cast(pattern.clone())?;
  let name = id.name().ok()?;
  Some(name_info(&name))
}

/// Whether a struct declaration is a one-field newtype: exactly
/// one field and it is unnamed (`struct UserId(Int)`), as opposed
/// to a named record field (`struct Point { x: Int }`).
fn is_one_field_newtype(decl: &TogiStructDeclaration) -> bool {
  let Some(fields) = decl.fields() else {
    return false;
  };
  let list = fields.fields();
  let mut iter = (&list).into_iter();
  matches!(
    (iter.next(), iter.next()),
    (Some(Ok(field)), None) if field.name().is_none()
  )
}

/// Every name bound by a (possibly destructuring) pattern: the
/// identifier patterns nested anywhere inside it. `_`-prefixed
/// names bind nothing referable, and a bare `PascalCase` name is a
/// variant/constant reference rather than a binding (both as in
/// the unused-binding rule's own pattern walk).
fn pattern_binding_names(pattern: &TogiSyntaxNode) -> Vec<(String, TextRange)> {
  let mut bindings = Vec::new();
  for node in pattern.descendants() {
    if node.kind() != TogiSyntaxKind::TOGI_IDENTIFIER_PATTERN {
      continue;
    }
    let Some(id) = TogiIdentifierPattern::cast(node) else {
      continue;
    };
    let Ok(name_node) = id.name() else {
      continue;
    };
    let (name, range) = name_info(&name_node);
    if name == "_" || name.starts_with('_') {
      continue;
    }
    if name.chars().next().is_some_and(char::is_uppercase) && !name.contains('_') {
      continue;
    }
    bindings.push((name, range));
  }
  bindings
}

/// Record every name a destructuring pattern binds as a
/// declaration in `scope` with no copyability evidence of its
/// own: it shadows an earlier same-name binding, and a copy of
/// the element it binds is not provably a collection copy.
fn push_pattern_bindings(decls: &mut Vec<RawDecl>, pattern: &TogiSyntaxNode, scope: TextRange) {
  for (name, range) in pattern_binding_names(pattern) {
    decls.push(RawDecl {
      name,
      name_range: range,
      scope,
      copyable: false,
      init_name: None,
    });
  }
}

/// Whether an optional type annotation proves a copyable type.
fn annotation_is_copyable(
  annotation: Option<TogiTypeAnnotation>,
  structs: &BTreeSet<String>,
  aliases: &BTreeMap<String, TogiSyntaxNode>,
) -> bool {
  annotation.is_some_and(|annotation| {
    annotation
      .ty()
      .is_ok_and(|ty| type_is_copyable(ty.syntax(), structs, aliases, &mut BTreeSet::new()))
  })
}

/// The name read by a bare `name` expression (one path segment),
/// with its range.
fn bare_name_read(expr: &TogiSyntaxNode) -> Option<(String, TextRange)> {
  if expr.kind() != TogiSyntaxKind::TOGI_PATH_EXPRESSION {
    return None;
  }
  let path = TogiPathExpression::cast(expr.clone())?;
  let segments = path.segments();
  let mut segments = (&segments).into_iter();
  let first = segments.next()?.ok()?;
  if segments.next().is_some() {
    return None;
  }
  let name_node = first.as_togi_name()?;
  Some(name_info(name_node))
}

/// Fresh literals and constructors whose value is already a
/// copyable collection/record shape: an array or record literal,
/// or a `Map::new()` / `Set::new()` / `new Map()` / `new Set()`.
fn initializer_is_copyable(init: &TogiSyntaxNode) -> bool {
  match init.kind() {
    TogiSyntaxKind::TOGI_ARRAY_EXPRESSION | TogiSyntaxKind::TOGI_RECORD_EXPRESSION => true,
    TogiSyntaxKind::TOGI_CALL_EXPRESSION => {
      let text = compact_text(init);
      text.starts_with("Map::new")
        || text.starts_with("Set::new")
        || text.starts_with("newMap(")
        || text.starts_with("newSet(")
    },
    _ => false,
  }
}

/// Whether a type is one whose values codegen clones on binding:
/// `Array`/`Map`/`Set`, a record type, a local struct name, or a
/// local alias of one of those. Reference types (`JsArray` and
/// friends) and primitives are not.
fn type_is_copyable(
  ty: &TogiSyntaxNode,
  structs: &BTreeSet<String>,
  aliases: &BTreeMap<String, TogiSyntaxNode>,
  visited: &mut BTreeSet<String>,
) -> bool {
  match ty.kind() {
    TogiSyntaxKind::TOGI_RECORD_TYPE => true,
    TogiSyntaxKind::TOGI_PARENTHESIZED_TYPE => {
      let Some(paren) = togi_syntax::TogiParenthesizedType::cast(ty.clone()) else {
        return false;
      };
      paren
        .ty()
        .is_ok_and(|inner| type_is_copyable(inner.syntax(), structs, aliases, visited))
    },
    TogiSyntaxKind::TOGI_REFERENCE_TYPE => {
      let Some(reference) = togi_syntax::TogiReferenceType::cast(ty.clone()) else {
        return false;
      };
      let names = reference.names();
      let Some(Ok(last)) = (&names).into_iter().next_back() else {
        return false;
      };
      let head = name_info(&last).0;
      if matches!(head.as_str(), "Array" | "Map" | "Set") || structs.contains(&head) {
        return true;
      }
      if visited.insert(head.clone())
        && let Some(target) = aliases.get(&head)
      {
        return type_is_copyable(target, structs, aliases, visited);
      }
      false
    },
    _ => false,
  }
}

fn nearest_decl<'a>(
  decls: &'a [Decl],
  name: &str,
  pos: togi_syntax::TextSize,
  exclude: Option<TextRange>,
) -> Option<&'a Decl> {
  decls
    .iter()
    .filter(|decl| {
      decl.name == name
        && decl.name_range.start() < pos
        && decl.scope.start() <= pos
        && pos <= decl.scope.end()
        && Some(decl.name_range) != exclude
    })
    .max_by_key(|decl| decl.name_range.start())
}

fn nearest_copyable(
  decls: &[Decl],
  name: &str,
  pos: togi_syntax::TextSize,
  exclude: Option<TextRange>,
) -> bool {
  nearest_decl(decls, name, pos, exclude).is_some_and(|decl| decl.copyable)
}

/// Whether the source is referenced anywhere in a loop
/// enclosing the copy at `node` — in its body before the copy
/// included, or in its condition/iterable expression — since
/// that reference executes again on the iteration after each
/// re-copy. The copy's own initializer read does not count,
/// and a reference counts only when it still belongs to the
/// source declaration (its nearest preceding declaration of the
/// name, in scope, is the source — not a shadowing pattern bind).
fn used_in_enclosing_loop_body(
  node: &TogiSyntaxNode,
  decls: &[Decl],
  source: &str,
  source_decl: &Decl,
  source_range: TextRange,
  rebinding_ranges: &BTreeSet<TextRange>,
  references: &[(String, TextRange)],
) -> bool {
  let mut ranges = Vec::new();
  for ancestor in node.ancestors() {
    match ancestor.kind() {
      TogiSyntaxKind::TOGI_FOR_STATEMENT => {
        if let Some(stmt) = togi_syntax::TogiForStatement::cast(ancestor) {
          if let Ok(iterable) = stmt.iterable() {
            ranges.push(iterable.syntax().text_range_with_trivia());
          }
          if let Ok(body) = stmt.body() {
            ranges.push(body.syntax().text_range_with_trivia());
          }
        }
      },
      TogiSyntaxKind::TOGI_WHILE_STATEMENT => {
        if let Some(stmt) = togi_syntax::TogiWhileStatement::cast(ancestor) {
          if let Ok(condition) = stmt.condition() {
            ranges.push(condition.syntax().text_range_with_trivia());
          }
          if let Ok(body) = stmt.body() {
            ranges.push(body.syntax().text_range_with_trivia());
          }
        }
      },
      _ => {},
    }
  }
  if ranges.is_empty() {
    return false;
  }
  references.iter().any(|(name, range)| {
    *name == source
      && *range != source_range
      && ranges
        .iter()
        .any(|body| range.start() >= body.start() && range.end() <= body.end())
      && range.start() >= source_decl.scope.start()
      && range.end() <= source_decl.scope.end()
      && !rebinding_ranges.contains(range)
      && nearest_decl(decls, source, range.start(), None)
        .is_some_and(|decl| decl.name_range == source_decl.name_range)
  })
}

/// Whether a same-name redeclaration between the copy and `range`
/// means the reference belongs to the shadow, not the source.
fn shadowed_before(
  decls: &[Decl],
  name: &str,
  after: togi_syntax::TextSize,
  range: TextRange,
) -> bool {
  decls.iter().any(|decl| {
    decl.name == name
      && decl.name_range.start() > after
      && decl.name_range.start() < range.start()
      && decl.scope.start() <= range.start()
      && range.end() <= decl.scope.end()
  })
}
