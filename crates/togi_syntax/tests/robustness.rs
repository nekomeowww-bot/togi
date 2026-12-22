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

/// Parses on a thread with a large stack: libtest's default 2 MiB test
/// threads are smaller than the stack 2000 nested parentheses need in a
/// debug-profile build, which is a harness limit, not the parser's (the
/// CLI and LSP parse on the 8 MiB main thread). Returns whether the parse
/// had errors, its diagnostic messages, and whether the tree is lossless.
fn parse_deep(source: &str) -> (bool, Vec<String>, bool) {
  let source = source.to_owned();
  std::thread::Builder::new()
    .stack_size(64 << 20)
    .spawn(move || {
      let parse = parse(&source, FileKind::Tg);
      (
        parse.has_errors(),
        parse
          .diagnostics()
          .iter()
          .map(|d| d.message().to_owned())
          .collect(),
        parse.syntax().to_string() == source,
      )
    })
    .unwrap()
    .join()
    .unwrap()
}

/// The nesting diagnostic every guarded descent bails with.
fn has_nesting_diagnostic(source: &str) -> bool {
  let (_, messages, _) = parse_deep(source);
  messages
    .iter()
    .any(|m| m.contains("nesting exceeds maximum depth"))
}

/// `s::::` reached `parse_type_arguments` at EOF through the turbofish
/// `bump(T![<])`, which panicked. It is a diagnostic now.
#[test]
fn truncated_turbofish_at_eof_is_a_diagnostic_not_a_panic() {
  let parse = parse("s::::", FileKind::Tg);
  assert!(parse.has_errors());
  assert_lossless("s::::");
}

/// Moderate nesting still parses cleanly.
#[test]
fn two_thousand_parentheses_still_parse() {
  let source = format!("let x = {}1{}\n", "(".repeat(2000), ")".repeat(2000));
  let (has_errors, messages, lossless) = parse_deep(&source);
  assert!(!has_errors, "{messages:?}");
  assert!(lossless);
}

/// Deep nesting on every recursive-descent path bails with the nesting
/// diagnostic instead of overflowing the stack.
#[test]
fn excessive_nesting_bails_cleanly_on_each_path() {
  let cases = [
    format!("let x = {}1{}\n", "(".repeat(20_000), ")".repeat(20_000)),
    format!("let x = {}1{}\n", "[".repeat(20_000), "]".repeat(20_000)),
    format!("let x = {}x\n", "- ".repeat(20_000)),
    format!("let x = {}1{}\n", "f(".repeat(20_000), ")".repeat(20_000)),
    format!(
      "type T = {}Int{}\n",
      "Array<".repeat(20_000),
      ">".repeat(20_000)
    ),
    format!("let {}x{} = 1\n", "(".repeat(20_000), ")".repeat(20_000)),
  ];
  for source in &cases {
    assert!(
      has_nesting_diagnostic(source),
      "no nesting diagnostic for {}…",
      &source[.. source.len().min(40)]
    );
  }
}
