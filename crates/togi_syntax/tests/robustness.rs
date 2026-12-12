//! Parsing never panics and always keeps every byte, whatever the input.

use std::fs;

use proptest::prelude::*;
use togi_syntax::{FileKind, parse};

fn assert_lossless(source: &str) {
  for file_kind in [FileKind::Tg, FileKind::Tgx] {
    let parse = parse(source, file_kind);
    assert_eq!(parse.syntax().to_string(), source);
  }
}

/// Every fixture, as mutation seeds.
fn fixtures() -> Vec<String> {
  let root = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures");
  let mut sources = Vec::new();
  for dir in ["ok", "err"] {
    for entry in fs::read_dir(format!("{root}/{dir}")).unwrap() {
      sources.push(fs::read_to_string(entry.unwrap().path()).unwrap());
    }
  }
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
    assert_lossless(&source);
  }

  #[test]
  fn togi_flavoured_text(source in r#"[fnletmuxyz_0-9 ()=:{}<>|.,'"/*#@\n\t-]{0,80}"#) {
    assert_lossless(&source);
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
    assert_lossless(&mutate(source, &mutation, a, b));
  }
}
