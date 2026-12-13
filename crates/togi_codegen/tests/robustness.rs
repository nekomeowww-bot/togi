//! The whole pipeline (`parse` → HIR → resolution → type inference
//! → `emit_js`) never panics, whatever the input. The strategies
//! mirror `togi_syntax`'s property test
//! (`crates/togi_syntax/tests/robustness.rs`), which lives in the
//! syntax crate because only parsing is its concern; the same
//! generated inputs are run through emission here, where the
//! downstream crates are reachable without a dependency cycle. A
//! diagnostic (or no code) is a fine outcome — a panic is not.

use std::fs;

use proptest::prelude::*;
use togi_db::{Database, Package, SourceFile};
use togi_syntax::FileKind;

/// Runs one source text through inference (`dump_types`, which
/// drives the signature and body queries) and `emit_js` as both a
/// `.tg` and a `.tgx` file, discarding the output: only the
/// absence of a panic is asserted.
fn emit_no_panic(source: &str) {
  for kind in [FileKind::Tg, FileKind::Tgx] {
    let db = Database::default();
    let name = match kind {
      FileKind::Tg => "input.tg",
      FileKind::Tgx => "input.tgx",
    };
    let file = SourceFile::new(&db, name.to_owned(), source.to_owned(), kind);
    let package = Package::new(&db, String::new(), vec![file]);
    let _dumped = togi_types::dump_types(&db, package, file);
    let _emitted = togi_codegen::emit_js(&db, package, file);
  }
}

/// Every `.tg` source under `dir`, recursively.
fn collect_tg(dir: &std::path::Path, out: &mut Vec<String>) {
  for entry in fs::read_dir(dir).unwrap() {
    let path = entry.unwrap().path();
    if path.is_dir() {
      collect_tg(&path, out);
    } else if path.extension().is_some_and(|ext| ext == "tg") {
      out.push(fs::read_to_string(path).unwrap());
    }
  }
}

/// Mutation seeds: every `togi_syntax` fixture, plus the codegen
/// run/err fixtures and the `togi_types` dump fixtures, whose
/// shapes (generics, matches, methods, nested patterns) mutated
/// inputs drive through inference paths the syntax fixtures alone
/// never reach.
fn fixtures() -> Vec<String> {
  let manifest = env!("CARGO_MANIFEST_DIR");
  let mut sources = Vec::new();
  for dir in ["ok", "err"] {
    collect_tg(
      &std::path::Path::new(manifest).join(format!("../togi_syntax/tests/fixtures/{dir}")),
      &mut sources,
    );
  }
  for dir in ["run", "err"] {
    collect_tg(
      &std::path::Path::new(manifest).join(format!("tests/fixtures/{dir}")),
      &mut sources,
    );
  }
  collect_tg(
    &std::path::Path::new(manifest).join("../togi_types/tests/fixtures/types"),
    &mut sources,
  );
  sources
}

/// Byte offsets that are char boundaries of `source`, including its end.
fn boundaries(source: &str) -> Vec<usize> {
  source
    .char_indices()
    .map(|(index, _)| index)
    .chain([source.len()])
    .collect()
}

#[derive(Debug, Clone)]
enum Mutation {
  Truncate,
  Delete,
  Duplicate,
}

fn mutate(source: &str, mutation: &Mutation, a: usize, b: usize) -> String {
  let boundaries = boundaries(source);
  let mut cut = [
    boundaries[a % boundaries.len()],
    boundaries[b % boundaries.len()],
  ];
  cut.sort_unstable();
  let [start, end] = cut;
  match mutation {
    Mutation::Truncate => source[.. start].to_owned(),
    Mutation::Delete => format!("{}{}", &source[.. start], &source[end ..]),
    Mutation::Duplicate => format!(
      "{}{}{}",
      &source[.. end],
      &source[start .. end],
      &source[end ..]
    ),
  }
}

proptest! {
  #[test]
  fn arbitrary_text(source in any::<String>()) {
    emit_no_panic(&source);
  }

  #[test]
  fn togi_flavoured_text(source in r#"[fnletmuxyz_0-9 ()=:{}<>|.,'"/*#@\n\t-]{0,80}"#) {
    emit_no_panic(&source);
  }

  #[test]
  fn mutated_fixtures(
    seed in any::<prop::sample::Index>(),
    mutation in prop_oneof![Just(Mutation::Truncate), Just(Mutation::Delete), Just(Mutation::Duplicate)],
    a in any::<usize>(),
    b in any::<usize>(),
  ) {
    let fixtures = fixtures();
    let source = seed.get(&fixtures);
    emit_no_panic(&mutate(source, &mutation, a, b));
  }
}
