//! The `sumu/pedantic-copy` rule (ADR-0006/0024): a warning at each
//! aliasing copy site (`let ys = xs`) whose source binding is still
//! used afterwards, where the copy is a real one — the source holds
//! an `Array`/`Map`/`Set` or a record, the value shapes codegen
//! clones on binding. No warning when the source is dead after the
//! copy, and none for primitives or reference types (`JsArray` goes
//! through the same code path with no clone).
//!
//! Like the other rules here this is syntax-layer analysis (see the
//! crate docs): a binding counts as copyable when its own
//! declaration proves it — an `Array`/`Map`/`Set`/record type
//! annotation (through a local alias or struct name), an array or
//! record literal, a `Map::new()`/`Set::new()` construction, or a
//! copy of an already-copyable binding. Later use reuses the
//! reference collection the unused-binding rules already gather,
//! scoped to the source declaration and stopped at a shadowing
//! redeclaration of the same name.

use std::collections::{BTreeMap, BTreeSet};

use togi_syntax::{
  AstNode as _,
  TextRange,
  TogiIdentifierPattern,
  TogiLetStatement,
  TogiParameter,
  TogiPathExpression,
  TogiPipeParameter,
  TogiStructDeclaration,
  TogiSyntaxKind,
  TogiSyntaxNode,
  TogiTypeAliasDeclaration,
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

pub fn check_pedantic_copies(root: &TogiSyntaxNode, state: &mut State) {
  let (structs, aliases) = collect_type_names(root);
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
  // Bare rebinding (`xs = ...`) does not read the copied value, but
  // a member/index assignment (`r.x = ...`) does, so only the
  // former ranges are excluded from later-use references.
  let rebinding_ranges: BTreeSet<TextRange> = root
    .descendants()
    .filter_map(|node| {
      if node.kind() != TogiSyntaxKind::TOGI_ASSIGNMENT_STATEMENT {
        return None;
      }
      let assign = togi_syntax::TogiAssignmentStatement::cast(node)?;
      let target = assign.target().ok()?;
      bare_name_read(&unwrap_parenthesized(target.syntax())).map(|(_, range)| range)
    })
    .collect();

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
    let used_later = state.references.iter().any(|(name, range)| {
      *name == source
        && range.start() >= copy_end
        && range.start() >= source_decl.scope.start()
        && range.end() <= source_decl.scope.end()
        && !rebinding_ranges.contains(range)
        && !shadowed_before(&decls, &source, copy_end, *range)
    });
    if !used_later {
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
    match node.kind() {
      TogiSyntaxKind::TOGI_LET_STATEMENT => {
        let Some(let_stmt) = TogiLetStatement::cast(node.clone()) else {
          continue;
        };
        let Ok(pattern) = let_stmt.pattern() else {
          continue;
        };
        let Some((name, range)) = simple_pattern_name(&pattern.syntax().clone()) else {
          continue;
        };
        let mut copyable = let_stmt.type_annotation().is_some_and(|annotation| {
          annotation
            .ty()
            .is_ok_and(|ty| type_is_copyable(ty.syntax(), structs, aliases, &mut BTreeSet::new()))
        });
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
          scope: enclosing_scope_range(&node),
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
        let Some((name, range)) = simple_pattern_name(&pattern.syntax().clone()) else {
          continue;
        };
        let copyable = param.type_annotation().is_some_and(|annotation| {
          annotation
            .ty()
            .is_ok_and(|ty| type_is_copyable(ty.syntax(), structs, aliases, &mut BTreeSet::new()))
        });
        decls.push(RawDecl {
          name,
          name_range: range,
          scope: enclosing_scope_range(&node),
          copyable,
          init_name: None,
        });
      },
      TogiSyntaxKind::TOGI_PIPE_PARAMETER => {
        let Some(param) = TogiPipeParameter::cast(node.clone()) else {
          continue;
        };
        let Ok(name_node) = param.name() else {
          continue;
        };
        let (name, range) = name_info(&name_node);
        let copyable = param.type_annotation().is_some_and(|annotation| {
          annotation
            .ty()
            .is_ok_and(|ty| type_is_copyable(ty.syntax(), structs, aliases, &mut BTreeSet::new()))
        });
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

/// Local struct names (records) and type aliases by name.
fn collect_type_names(
  root: &TogiSyntaxNode,
) -> (BTreeSet<String>, BTreeMap<String, TogiSyntaxNode>) {
  let mut structs = BTreeSet::new();
  let mut aliases = BTreeMap::new();
  for node in root.descendants() {
    match node.kind() {
      TogiSyntaxKind::TOGI_STRUCT_DECLARATION => {
        if let Some(decl) = TogiStructDeclaration::cast(node)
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
