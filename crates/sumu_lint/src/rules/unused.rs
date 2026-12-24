//! The `sumu/unused-binding`, `sumu/unnecessary-mut` and
//! `sumu/unused-import` rules, plus usage collection.

use togi_syntax::{
  AnyTogiPattern,
  AstNode as _,
  TextRange,
  TogiEffect,
  TogiIdentifierPattern,
  TogiImportDeclaration,
  TogiLetStatement,
  TogiName,
  TogiSyntaxKind,
  TogiSyntaxNode,
};

use super::{helpers::name_info, naming::ignored_name};

/// Collection methods that mutate their receiver in place. ADR-0006/0024
/// requires `let mut` for these (`togi/assign-to-immutable`), so a call
/// `binding.<method>(...)` is a legitimate use of `mut` and must suppress
/// `sumu/unnecessary-mut`.
const MUTATING_METHODS: &[&str] = &[
  "push",
  "pop",
  "shift",
  "unshift",
  "splice",
  "sort",
  "reverse",
  "fill",
  "copyWithin",
  "set",
  "delete",
  "clear",
  "add",
];
use crate::{
  LintDiagnostic,
  Severity,
  UNNECESSARY_MUT_CODE,
  UNUSED_BINDING_CODE,
  UNUSED_IMPORT_CODE,
  allow::{ImportBinding, State},
};

pub fn collect_usages(root: &TogiSyntaxNode, state: &mut State) {
  for node in root.descendants() {
    match node.kind() {
      TogiSyntaxKind::TOGI_PATH_EXPRESSION => {
        if let Some(path) = togi_syntax::TogiPathExpression::cast(node.clone())
          && let Some(first) = first_path_segment(&path)
          && let Some(name_node) = first.as_togi_name()
        {
          state.references.push(name_info(name_node));
        }
      },
      TogiSyntaxKind::TOGI_REFERENCE_TYPE => {
        if let Some(ty) = togi_syntax::TogiReferenceType::cast(node.clone())
          && let Some(Ok(name_node)) = first_type_name(&ty)
        {
          state.references.push(name_info(&name_node));
        }
      },
      TogiSyntaxKind::TOGI_SHORTHAND_RECORD_FIELD => {
        if let Some(field) = togi_syntax::TogiShorthandRecordField::cast(node.clone())
          && let Ok(name_node) = field.name()
        {
          state.references.push(name_info(&name_node));
        }
      },
      TogiSyntaxKind::TOGI_EXPORT_SPECIFIER => {
        if let Some(spec) = togi_syntax::TogiExportSpecifier::cast(node.clone())
          && let Ok(name_node) = spec.name()
        {
          state.references.push(name_info(&name_node));
        }
      },
      TogiSyntaxKind::TOGI_EFFECT => {
        if let Some(effect) = TogiEffect::cast(node.clone())
          && let Ok(name_node) = effect.name()
        {
          let info = name_info(&name_node);
          state.effects.push(info.clone());
          state.references.push(info);
        }
      },
      TogiSyntaxKind::TOGI_ASSIGNMENT_STATEMENT => {
        if let Some(assign) = togi_syntax::TogiAssignmentStatement::cast(node.clone())
          && let Ok(target) = assign.target()
          && let Some(root_name) = assignment_root_name(&target.syntax().clone())
        {
          state.assignments.push(root_name);
        }
      },
      TogiSyntaxKind::TOGI_CALL_EXPRESSION => {
        if let Some(call) = togi_syntax::TogiCallExpression::cast(node.clone())
          && let Ok(callee) = call.callee()
          && callee.syntax().kind() == TogiSyntaxKind::TOGI_MEMBER_EXPRESSION
          && let Some(member) = togi_syntax::TogiMemberExpression::cast(callee.syntax().clone())
          && let Ok(member_name) = member.member()
          && MUTATING_METHODS.contains(&name_info(&member_name).0.as_str())
          && let Ok(object) = member.object()
          && let Some(root_name) = assignment_root_name(&object.syntax().clone())
        {
          state.mutating_calls.push(root_name);
        }
      },
      TogiSyntaxKind::TOGI_IMPORT_DECLARATION => {
        collect_import(&node, state);
      },
      TogiSyntaxKind::TOGI_JSX_NAME => {
        if is_jsx_tag_name(&node)
          && let Some(jsx) = togi_syntax::TogiJsxName::cast(node.clone())
          && let Ok(token) = jsx.value_token()
        {
          state
            .references
            .push((token.text_trimmed().to_owned(), token.text_trimmed_range()));
        }
      },
      TogiSyntaxKind::TOGI_IDENTIFIER_PATTERN => {
        // A bare PascalCase pattern name refers to a variant/constant
        // rather than binding (ADR-0008), so it counts as a use.
        if let Some(pattern) = TogiIdentifierPattern::cast(node.clone())
          && let Ok(name_node) = pattern.name()
        {
          let (text, range) = name_info(&name_node);
          if text.chars().next().is_some_and(char::is_uppercase) {
            state.references.push((text, range));
          }
        }
      },
      TogiSyntaxKind::TOGI_VARIANT_PATTERN => {
        // `StoreError::InvalidInput(msg)` in a pattern refers to the enum
        // via its first path segment. Nested bindings are visited separately
        // as identifier patterns above, so a snake_case binding named like
        // an import still does not count as a use.
        if let Some(pattern) = togi_syntax::TogiVariantPattern::cast(node.clone()) {
          let segments = pattern.segments();
          if let Some(first) = (&segments).into_iter().next().and_then(Result::ok)
            && let Some(name_node) = first.as_togi_name()
          {
            state.references.push(name_info(name_node));
          }
        }
      },
      _ => {},
    }
  }
}

fn collect_import(node: &TogiSyntaxNode, state: &mut State) {
  let Some(import) = TogiImportDeclaration::cast(node.clone()) else {
    return;
  };
  if let Some(default) = import.default_specifier()
    && let Ok(name_node) = default.name()
  {
    state.imports.push(ImportBinding {
      local_name: name_info(&name_node).0,
      range: name_info(&name_node).1,
    });
  }
  if let Some(any) = import.specifiers() {
    match any {
      togi_syntax::AnyTogiImportSpecifiers::TogiNamedImports(named) => {
        for spec in &named.specifiers() {
          let Ok(spec) = spec else {
            continue;
          };
          let local = spec.alias().or_else(|| spec.name().ok());
          if let Some(name_node) = local {
            let (local_name, range) = name_info(&name_node);
            state.imports.push(ImportBinding { local_name, range });
          }
        }
      },
      togi_syntax::AnyTogiImportSpecifiers::TogiNamespaceSpecifier(ns) => {
        if let Ok(name_node) = ns.name() {
          let (local_name, range) = name_info(&name_node);
          state.imports.push(ImportBinding { local_name, range });
        }
      },
    }
  }
}

pub fn first_path_segment(
  path: &togi_syntax::TogiPathExpression,
) -> Option<togi_syntax::AnyTogiPathSegment> {
  let segments = path.segments();
  (&segments).into_iter().next().and_then(Result::ok)
}

fn first_type_name(
  ty: &togi_syntax::TogiReferenceType,
) -> Option<togi_syntax::SyntaxResult<TogiName>> {
  let names = ty.names();
  (&names).into_iter().next()
}

fn assignment_root_name(target: &TogiSyntaxNode) -> Option<(String, TextRange)> {
  match target.kind() {
    TogiSyntaxKind::TOGI_PATH_EXPRESSION => {
      let path = togi_syntax::TogiPathExpression::cast(target.clone())?;
      let first = first_path_segment(&path)?;
      let name_node = first.as_togi_name()?;
      Some(name_info(name_node))
    },
    TogiSyntaxKind::TOGI_MEMBER_EXPRESSION => {
      let member = togi_syntax::TogiMemberExpression::cast(target.clone())?;
      assignment_root_name(&member.object().ok()?.syntax().clone())
    },
    TogiSyntaxKind::TOGI_INDEX_EXPRESSION => {
      let index = togi_syntax::TogiIndexExpression::cast(target.clone())?;
      assignment_root_name(&index.object().ok()?.syntax().clone())
    },
    TogiSyntaxKind::TOGI_PARENTHESIZED_EXPRESSION => {
      let paren = togi_syntax::TogiParenthesizedExpression::cast(target.clone())?;
      assignment_root_name(&paren.expression().ok()?.syntax().clone())
    },
    _ => None,
  }
}

pub fn is_jsx_tag_name(node: &TogiSyntaxNode) -> bool {
  let mut in_tag = false;
  for ancestor in node.ancestors() {
    match ancestor.kind() {
      TogiSyntaxKind::TOGI_JSX_ATTRIBUTE
      | TogiSyntaxKind::TOGI_JSX_ATTRIBUTE_LIST
      | TogiSyntaxKind::TOGI_JSX_ATTRIBUTE_INITIALIZER_CLAUSE => return false,
      TogiSyntaxKind::TOGI_JSX_OPENING_ELEMENT
      | TogiSyntaxKind::TOGI_JSX_CLOSING_ELEMENT
      | TogiSyntaxKind::TOGI_JSX_SELF_CLOSING_ELEMENT_EXPRESSION => in_tag = true,
      TogiSyntaxKind::TOGI_JSX_MEMBER_NAME | TogiSyntaxKind::TOGI_JSX_NAME => {},
      _ =>
        if in_tag {
          return true;
        },
    }
  }
  in_tag
}

struct Binding {
  name: String,
  range: TextRange,
  is_mut: bool,
}

fn pattern_bindings(pattern: &AnyTogiPattern) -> Vec<Binding> {
  let mut bindings = Vec::new();
  for node in pattern.syntax().descendants() {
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
    bindings.push(Binding {
      name,
      range,
      is_mut: id.mut_token().is_some(),
    });
  }
  bindings
}

pub fn enclosing_scope_range(node: &TogiSyntaxNode) -> TextRange {
  for ancestor in node.ancestors() {
    if matches!(
      ancestor.kind(),
      TogiSyntaxKind::TOGI_BLOCK_EXPRESSION
        | TogiSyntaxKind::TOGI_FN_DECLARATION
        | TogiSyntaxKind::TOGI_MODULE
        | TogiSyntaxKind::TOGI_CLOSURE_EXPRESSION
        | TogiSyntaxKind::TOGI_MATCH_ARM
    ) {
      return ancestor.text_range_with_trivia();
    }
  }
  node.text_range_with_trivia()
}

pub fn check_unused_bindings(root: &TogiSyntaxNode, state: &mut State) {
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
    let let_range = node.text_range_with_trivia();
    let scope = enclosing_scope_range(&node);
    for binding in pattern_bindings(&pattern) {
      if ignored_name(&binding.name) {
        continue;
      }
      // A bare PascalCase pattern name is a variant reference, not a
      // binding (see the naming rule); nested snake_case names from a
      // destructuring still count.
      if binding.name.chars().next().is_some_and(char::is_uppercase) && !binding.name.contains('_')
      {
        continue;
      }
      let after_let = let_range.end();
      let (scope_start, scope_end) = (scope.start(), scope.end());
      let used = state.references.iter().any(|(name, range)| {
        *name == binding.name
          && range.start() >= after_let
          && range.start() >= scope_start
          && range.end() <= scope_end
      });
      if !used {
        state.push(
          LintDiagnostic::new(
            UNUSED_BINDING_CODE,
            Severity::Warning,
            format!("unused binding `{}`", binding.name),
            binding.range,
          )
          .with_hint(format!(
            "remove it, or prefix it with `_` (`_{}`) if it is intentional",
            binding.name
          )),
        );
      }
      if binding.is_mut {
        // `mut` is required both for rebinding and for in-place mutation
        // via a mutating collection method (ADR-0006/0024), so either use
        // makes the binding genuinely mutable.
        let in_scope = |range: &TextRange| {
          range.start() >= after_let && range.start() >= scope_start && range.end() <= scope_end
        };
        let mutated = state
          .assignments
          .iter()
          .chain(state.mutating_calls.iter())
          .any(|(name, range)| *name == binding.name && in_scope(range));
        if !mutated {
          state.push(
            LintDiagnostic::new(
              UNNECESSARY_MUT_CODE,
              Severity::Warning,
              format!(
                "binding `{}` is declared `mut` but never reassigned or mutated",
                binding.name
              ),
              binding.range,
            )
            .with_hint(
              "remove `mut`: it is only needed when the binding is reassigned or \
               mutated in place (e.g. `arr.push(...)`)",
            ),
          );
        }
      }
    }
  }
}

pub fn check_unused_imports(state: &mut State) {
  let imports = state.imports.clone();
  for import in &imports {
    if ignored_name(&import.local_name) {
      continue;
    }
    let used = state
      .references
      .iter()
      .any(|(name, _)| *name == import.local_name);
    if !used {
      state.push(
        LintDiagnostic::new(
          UNUSED_IMPORT_CODE,
          Severity::Warning,
          format!("unused import `{}`", import.local_name),
          import.range,
        )
        .with_hint("remove the import"),
      );
    }
  }
}
