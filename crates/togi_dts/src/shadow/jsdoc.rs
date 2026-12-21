//! Reading one export's `JSDoc` comment out of a `.d.ts` declaration
//! (ADR-0010 row 10.3) through the same in-process tsrs program the
//! shadow checker builds: a one-import shadow file resolves the
//! specifier exactly as a type check would, the checker resolves
//! the imported name through any alias/re-export chain to its
//! declaration, and the declaration's `JSDoc` node (found via tsrs's
//! typed `Node::jsdoc` accessor, following tsrs's own
//! next-JSDoc-location walk for statements that own the comment)
//! supplies the exact source range. The returned text is that
//! range sliced from the declaration file's text as parsed by tsrs
//! — never a search over file text.

use std::path::Path;

use tsrs_ast::{Node, SymbolFlags};
use tsrs_compiler::Context;
use tsrs_core::P;

use super::{build_shadow_program, project::normalized_root};

/// The raw `/** ... */` comment text for one export, if any.
///
/// `export_name` is as exported by the module `specifier`
/// resolves to from `from_dir` (the directory of the importing
/// source file); `None` when the export does not resolve or its
/// declaration carries no `JSDoc` comment.
///
/// `export_name` is the exported name (the name before any `as`
/// alias at the import site); `default` is accepted. Specifiers
/// that are not TypeScript-resolvable from `from_dir` (a togi
/// module, an uninstalled package) simply yield `None`.
#[must_use]
pub fn export_jsdoc(from_dir: &Path, specifier: &str, export_name: &str) -> Option<String> {
  if !(export_name == "default" || is_ident(export_name)) {
    return None;
  }
  let quoted = serde_json::to_string(specifier).ok()?;
  let target = if export_name == "default" {
    "__togi_jsdoc_target".to_owned()
  } else {
    export_name.to_owned()
  };
  let import_line = if export_name == "default" {
    format!("import {target} from {quoted};")
  } else {
    format!("import {{ {export_name} as {target} }} from {quoted};")
  };
  let source = format!(
    "{import_line}\nconst __togi_jsdoc_probe = {target};\nexport {{ __togi_jsdoc_probe }};\n"
  );

  let root = normalized_root(from_dir);
  let shadow_path = super::project::join_virtual(&root, "__togi_jsdoc_shadow__.ts");
  let ctx = Context::default();
  let (program, file) = build_shadow_program(&ctx, &root, &shadow_path, &source, &[]).ok()?;
  program.bind_source_files();

  let mut probe_use: Option<P<Node>> = None;
  find_probe_use(file.as_node(), &mut probe_use);
  let probe_use = probe_use?;

  let mut checker = program.get_type_checker(&ctx);
  let mut symbol = checker.get_symbol_at_location_exported(probe_use)?;
  // Chase alias/re-export declarations (import specifier, export
  // specifier) to the declaration that owns the comment, bounded
  // so a cycle cannot spin.
  for _ in 0 .. 8 {
    for &declaration in symbol.declarations() {
      if let Some(text) = jsdoc_text_of(declaration) {
        return Some(text);
      }
    }
    let mut next = None;
    for &declaration in symbol.declarations() {
      let Some(name) = declaration.name() else {
        continue;
      };
      let Some(found) = checker.get_symbol_at_location_exported(name) else {
        continue;
      };
      // `get_aliased_symbol` panics on a non-alias symbol, so only
      // ask it to resolve actual aliases.
      let aliased = if found.flags().intersects(SymbolFlags::Alias) {
        checker.get_aliased_symbol(found)
      } else {
        found
      };
      if aliased != symbol {
        next = Some(aliased);
        break;
      }
    }
    symbol = next?;
  }
  None
}

/// Whether `name` is a plain (ASCII) identifier usable as a TS
/// import/export name in the generated shadow source.
fn is_ident(name: &str) -> bool {
  let mut chars = name.chars();
  chars.next().is_some_and(|first| {
    (first.is_ascii_alphabetic() || first == '_' || first == '$')
      && chars.all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '$')
  })
}

/// Finds the initializer identifier of `const __togi_jsdoc_probe`.
fn find_probe_use(node: P<Node>, out: &mut Option<P<Node>>) {
  if out.is_some() {
    return;
  }
  if tsrs_ast::generated::is_variable_declaration(node) {
    let declaration = node.as_variable_declaration();
    if tsrs_scanner::get_text_of_node(declaration.name) == "__togi_jsdoc_probe"
      && let Some(initializer) = declaration.initializer()
    {
      *out = Some(initializer);
      return;
    }
  }
  node.for_each_child(&mut |child| {
    find_probe_use(child, out);
    false
  });
}

/// The `JSDoc` text owning `declaration`: its own `JSDoc` if it has
/// one, else the `JSDoc` of the statement the declaration's comment
/// attaches to (tsrs's `get_next_jsdoc_comment_location` chain,
/// as in tsrs's `getAllJsDocTags`).
fn jsdoc_text_of(declaration: P<Node>) -> Option<String> {
  let mut current = Some(declaration);
  while let Some(node) = current {
    let jsdocs = node.jsdoc(None);
    if let Some(jsdoc) = jsdocs.last()
      && let Some(text) = slice_jsdoc(*jsdoc)
    {
      return Some(text);
    }
    current = tsrs_ast::get_next_jsdoc_comment_location(node);
  }
  None
}

/// Slices the `JSDoc` node's exact source range out of its own
/// source file's text (as parsed by tsrs).
fn slice_jsdoc(jsdoc: P<Node>) -> Option<String> {
  let file = tsrs_ast::get_source_file_of_node(Some(jsdoc))?.get();
  let start = jsdoc.pos().source_offset()? as usize;
  let end = jsdoc.end().source_offset()? as usize;
  let text = file.text().get(start .. end)?.trim();
  if text.is_empty() {
    None
  } else {
    Some(text.to_owned())
  }
}
