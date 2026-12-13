//! The syntax reference (`docs/syntax.md`) is checked against the
//! compiler, so the doc cannot drift: every fenced `togi` block must
//! parse without diagnostics, every `togi build` block must also
//! compile with `emit_js` without diagnostics, and every `togi error`
//! block must produce at least one diagnostic.

use std::{fs, path::Path};

use togi_db::{Database, Package, SourceFile};
use togi_syntax::{FileKind, parse};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BlockKind {
  Parse,
  Build,
  Error,
}

struct Block {
  kind: BlockKind,
  source: String,
  start_line: usize,
}

/// Extracts the `togi` fenced blocks from the reference, in order.
/// Any other fence is skipped; an unknown `togi` tag or an unclosed
/// fence is a test failure, so a typo cannot silently drop a block.
fn blocks(markdown: &str) -> Vec<Block> {
  let mut found = Vec::new();
  let mut current: Option<Block> = None;
  let mut in_other_fence = false;
  for (index, line) in markdown.lines().enumerate() {
    let trimmed = line.trim();
    if let Some(block) = &mut current {
      if trimmed == "```" {
        let done = current.take().expect("current block taken once");
        found.push(done);
      } else {
        block.source.push_str(line);
        block.source.push('\n');
      }
      continue;
    }
    if in_other_fence {
      if trimmed == "```" {
        in_other_fence = false;
      }
      continue;
    }
    let Some(info) = trimmed.strip_prefix("```") else {
      continue;
    };
    let info = info.trim();
    if info == "togi" || info.starts_with("togi ") {
      let kind = match info {
        "togi" => BlockKind::Parse,
        "togi build" => BlockKind::Build,
        "togi error" => BlockKind::Error,
        other => panic!(
          "docs/syntax.md:{}: unknown togi fence tag {other:?}",
          index + 1
        ),
      };
      current = Some(Block {
        kind,
        source: String::new(),
        start_line: index + 1,
      });
    } else {
      in_other_fence = true;
    }
  }
  assert!(
    current.is_none(),
    "docs/syntax.md: unclosed togi fence at end of file"
  );
  found
}

fn rendered(diagnostics: &[togi_db::Diagnostic], source: &str) -> String {
  diagnostics
    .iter()
    .map(|diagnostic| diagnostic.render("syntax.md", source))
    .collect()
}

fn module(source: &str) -> (Database, Package, SourceFile) {
  let db = Database::default();
  let file = SourceFile::new(&db, "syntax.md".to_owned(), source.to_owned(), FileKind::Tg);
  let package = Package::new(&db, String::new(), vec![file]);
  (db, package, file)
}

#[test]
fn syntax_doc_blocks_match_the_compiler() {
  let path = Path::new(env!("CARGO_MANIFEST_DIR"))
    .join("../..")
    .join("docs/syntax.md");
  let markdown =
    fs::read_to_string(&path).unwrap_or_else(|error| panic!("{}: {error}", path.display()));
  let found = blocks(&markdown);
  assert!(!found.is_empty(), "docs/syntax.md has no togi blocks");
  let mut builds = 0_usize;
  let mut errors = 0_usize;
  for (number, block) in found.iter().enumerate() {
    let label = format!(
      "docs/syntax.md block {} (line {})",
      number + 1,
      block.start_line
    );
    let parsed = parse(&block.source, FileKind::Tg);
    let (db, package, file) = module(&block.source);
    let diagnostics = togi_types::module_diagnostics(&db, package, file);
    match block.kind {
      BlockKind::Error => {
        errors += 1;
        assert!(
          parsed.has_errors() || !diagnostics.is_empty(),
          "{label} is marked `togi error` but produces no diagnostic:\n{}",
          block.source
        );
      },
      BlockKind::Parse | BlockKind::Build => {
        assert!(
          !parsed.has_errors(),
          "{label} must parse without diagnostics, got:\n{}",
          parsed
            .diagnostics()
            .iter()
            .map(|diagnostic| diagnostic.render("syntax.md", &block.source))
            .collect::<String>()
        );
        if block.kind == BlockKind::Build {
          builds += 1;
          assert!(
            diagnostics.is_empty(),
            "{label} is marked `togi build` but does not compile cleanly, got:\n{}\nblock:\n{}",
            rendered(&diagnostics, &block.source),
            block.source
          );
          assert!(
            togi_codegen::emit_js(&db, package, file).code.is_some(),
            "{label} is marked `togi build` but emits no code:\n{}",
            block.source
          );
        }
      },
    }
  }
  assert!(builds > 0, "docs/syntax.md has no `togi build` blocks");
  assert!(errors > 0, "docs/syntax.md has no `togi error` blocks");
}
