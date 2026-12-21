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

use std::{
  path::{Path, PathBuf},
  time::SystemTime,
};

use tsrs_ast::{Node, SymbolFlags};
use tsrs_compiler::{Context, Program};
use tsrs_core::P;
use tsrs_vfs::bundled;

use super::{build_shadow_program, project::normalized_root};

/// One export's `JSDoc` lookup result plus the on-disk stamps that
/// validate it for reuse.
///
/// Building the tsrs program behind a lookup is the expensive part
/// (tens of milliseconds on a large `.d.ts`), so a session-long
/// caller (the LSP hover path) caches the whole lookup — a `None`
/// result included — and reuses it while [`JsdocLookup::is_fresh`]
/// holds. Invalidation rule: fresh means every stamped file still
/// has the same length and modification time it had when the
/// program was built. The stamps cover every real source file the
/// program loaded (the resolved `.d.ts` and anything it re-exports
/// from), excluding the virtual shadow file and the bundled
/// libraries, plus the `package.json` chain consulted for those
/// files (every ancestor directory's `package.json`, so an
/// `exports`/`types` retarget — or a nearer `package.json`
/// appearing — invalidates), plus the `tsconfig.json` candidate
/// chain (a candidate recorded absent must stay absent). A lookup
/// that resolved nothing stamps nothing and is never fresh, so an
/// uninstalled package is retried instead of caching its `None`
/// forever: the extra chains are only stamped once at least one
/// real source file resolved, since recording absences alone
/// would otherwise keep an unresolved lookup "fresh" while the
/// package it waits for is installed.
#[derive(Clone, Debug)]
pub struct JsdocLookup {
  /// The raw `/** ... */` comment text for the export, if any.
  pub text: Option<String>,
  stamps: Vec<FileStamp>,
}

impl JsdocLookup {
  const fn unresolved() -> Self {
    Self {
      text: None,
      stamps: Vec::new(),
    }
  }

  /// Whether the stamped files are unchanged since this lookup
  /// was built (see the type-level invalidation rule).
  #[must_use]
  pub fn is_fresh(&self) -> bool {
    !self.stamps.is_empty()
      && self
        .stamps
        .iter()
        .all(|stamp| FileStamp::new(stamp.path.clone()) == *stamp)
  }
}

/// One stamped file: its length and modification time when the
/// lookup was built (`None`/`None` when it did not exist).
#[derive(Clone, Debug, PartialEq, Eq)]
struct FileStamp {
  path: PathBuf,
  len: Option<u64>,
  modified: Option<SystemTime>,
}

impl FileStamp {
  fn new(path: PathBuf) -> Self {
    let metadata = std::fs::metadata(&path).ok();
    Self {
      len: metadata.as_ref().map(std::fs::Metadata::len),
      modified: metadata.and_then(|metadata| metadata.modified().ok()),
      path,
    }
  }
}

/// The `JSDoc` lookup for one export, stamped for session caching
/// (see [`JsdocLookup`]). Same resolution as [`export_jsdoc`].
#[must_use]
pub fn export_jsdoc_lookup(from_dir: &Path, specifier: &str, export_name: &str) -> JsdocLookup {
  if !(export_name == "default" || is_ident(export_name)) {
    return JsdocLookup::unresolved();
  }
  let Some(quoted) = serde_json::to_string(specifier).ok() else {
    return JsdocLookup::unresolved();
  };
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
  let Ok((program, file)) = build_shadow_program(&ctx, &root, &shadow_path, &source, &[]) else {
    return JsdocLookup::unresolved();
  };
  let stamps = file_stamps(program, &root, &shadow_path);
  program.bind_source_files();

  let text = (|| {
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
  })();
  JsdocLookup { text, stamps }
}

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
  export_jsdoc_lookup(from_dir, specifier, export_name).text
}

/// Stamps for every real source file in `program` (excluding the
/// virtual shadow file and the bundled libraries, which are not
/// on disk to change), plus the `package.json` chain consulted
/// for those files and the `tsconfig.json` candidate chain from
/// `root` upward (stopping at the found config or a
/// `node_modules` boundary, as `find_tsconfig` does), so a
/// package retarget, a config appearing, disappearing or
/// changing also invalidates. When no real source file loaded
/// the returned stamps are empty: an unresolved lookup must
/// never be fresh, however long its absent candidates stay
/// absent, or installing the waited-for package would never be
/// noticed.
fn file_stamps(program: &Program, root: &str, shadow_path: &str) -> Vec<FileStamp> {
  let libs = bundled::lib_path();
  let mut stamps: Vec<FileStamp> = Vec::new();
  let stamp = |path: &Path, stamps: &mut Vec<FileStamp>| {
    if !stamps.iter().any(|existing| existing.path == path) {
      stamps.push(FileStamp::new(path.to_path_buf()));
    }
  };
  let mut loaded: Vec<PathBuf> = Vec::new();
  for source_file in program.source_files() {
    // `file_name` is the path as the program's host sees it
    // (forward slashes); `SourceFile::path` is tsrs's own type.
    let text = source_file.get().file_name().replace('\\', "/");
    if text == shadow_path || text.starts_with(&libs) {
      continue;
    }
    let path = PathBuf::from(text);
    if !loaded.contains(&path) {
      loaded.push(path.clone());
    }
    stamp(&path, &mut stamps);
  }
  if loaded.is_empty() {
    return Vec::new();
  }
  // The `package.json` chain consulted to resolve the loaded
  // files: every ancestor directory's `package.json`, absent
  // ones recorded absent, so creating, editing or removing any
  // of them (an `exports`/`types` retarget above all) goes
  // stale and the next lookup re-resolves.
  for file in &loaded {
    let Some(parent) = file.parent() else {
      continue;
    };
    for dir in parent.ancestors() {
      stamp(&dir.join("package.json"), &mut stamps);
    }
  }
  let root_path = Path::new(root);
  for dir in root_path.ancestors() {
    if dir.file_name().is_some_and(|name| name == "node_modules") {
      break;
    }
    let candidate = dir.join("tsconfig.json");
    let found = candidate.is_file();
    stamp(&candidate, &mut stamps);
    if found {
      break;
    }
  }
  stamps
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
