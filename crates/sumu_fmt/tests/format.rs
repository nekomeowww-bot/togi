//! Formatter tests: canonical style snapshots plus round-trip and
//! idempotency over every parse-ok and runnable compiler fixture.

use std::path::{Path, PathBuf};

use sumu_fmt::format_source;
use togi_syntax::{FileKind, parse};

fn fmt(source: &str) -> String {
  format_source(source, FileKind::Tg).expect("fixture should format")
}

fn fmt_tgx(source: &str) -> String {
  format_source(source, FileKind::Tgx).expect("fixture should format")
}

#[test]
fn fn_decl_no_space_before_paren_and_indent() {
  let source = "fn   double( x:Int )->Int=x*2\nfn label(x: Int) {\nlet doubled = double(x)\n'result {doubled}'\n}\n";
  let expected = "fn double(x: Int) -> Int = x * 2\nfn label(x: Int) {\n  let doubled = double(x)\n  'result {doubled}'\n}\n";
  assert_eq!(fmt(source), expected);
}

#[test]
fn else_joins_closing_brace() {
  let source = "fn sign(x: Int) {\n  if x > 0 {\n    'p'\n  }\n  else if x == 0 {\n    'z'\n  }\n  else {\n    'n'\n  }\n}\n";
  let expected = "fn sign(x: Int) {\n  if x > 0 {\n    'p'\n  } else if x == 0 {\n    'z'\n  } else {\n    'n'\n  }\n}\n";
  assert_eq!(fmt(source), expected);
}

#[test]
fn multiline_list_gets_trailing_comma_single_line_does_not() {
  let multi = fmt("let xs = [\n1,\n2\n]\nlet ys = [1, 2,]\n");
  assert_eq!(multi, "let xs = [\n  1,\n  2,\n]\nlet ys = [1, 2]\n");
}

#[test]
fn struct_fields_multiline_trailing_comma() {
  let source = "struct Point {\n  x: Number,\n  y: Number\n}\n";
  let expected = "struct Point {\n  x: Number,\n  y: Number,\n}\n";
  assert_eq!(fmt(source), expected);
}

#[test]
fn match_arms_newline_separated_without_commas_when_multiline() {
  let source = "fn sign(x: Int) = match x {\n  0 => 'zero',\n  _ => 'other',\n}\n";
  let expected = "fn sign(x: Int) = match x {\n  0 => 'zero'\n  _ => 'other'\n}\n";
  assert_eq!(fmt(source), expected);
}

#[test]
fn match_arms_single_line_keep_commas() {
  let source = "console.log(match 2 { 1 => 'one', _ => 'many' })\n";
  assert_eq!(fmt(source), source);
}

#[test]
fn handle_arms_multiline_without_commas() {
  let source = "fn run() =\n  handle go() {\n    abort(reason) => Err(reason),\n    return(value) => Ok(value),\n  }\n";
  let out = fmt(source);
  assert!(out.contains("abort(reason) => Err(reason)\n"), "{out}");
  assert!(out.contains("return(value) => Ok(value)\n"), "{out}");
}

#[test]
fn chains_and_pipes_continuation_indent() {
  let source = "fn f(users) {\n  users\n.filter(u => u.active)\n.map(u => u.name)\n}\n";
  let out = fmt(source);
  assert!(out.contains("\n    .filter(u => u.active)\n"), "{out}");
  assert!(out.contains("\n    .map(u => u.name)\n"), "{out}");
  let piped = fmt("fn g(xs) {\n  xs\n|> map(f)\n|> fold(0, add)\n}\n");
  assert!(piped.contains("\n    |> map(f)\n"), "{piped}");
  assert!(piped.contains("\n    |> fold(0, add)\n"), "{piped}");
}

#[test]
fn comments_and_blank_lines_preserved_collapsed() {
  let source = "// head\n\n\n\nfn f() = 1 // tail\n\n\nlet x = 2\n";
  let out = fmt(source);
  assert!(out.starts_with("// head\n\nfn f() = 1 // tail\n"), "{out}");
  assert!(out.contains("\n\nlet x = 2\n"), "{out}");
  assert!(!out.contains("\n\n\n"), "{out}");
}

#[test]
fn tsdoc_preserved() {
  let source = "/** Says hello.\n *\n * @example\n * ```\n * greet('Ada')\n * ```\n */\nfn greet(name: String) = 'hi {name}'\n";
  assert_eq!(fmt(source), source);
}

#[test]
fn strings_verbatim() {
  let source = "let a = 'it\\'s {fine}'\nlet b = r#'raw {x} \\n'#\nlet c = \"not togi\"\n";
  // double-quoted is not togi syntax; only the togi lines are checked here
  let _ = source;
  let src = "let a = 'it\\'s'\nlet b = r#'raw {x}'#\nlet c = '''\n  multi\n  '''\n";
  let out = fmt(src);
  assert!(out.contains("let a = 'it\\'s'\n"), "{out}");
  assert!(out.contains("let b = r#'raw {x}'#\n"), "{out}");
  assert!(out.contains("'''\n  multi\n  '''"), "{out}");
}

#[test]
fn long_call_arguments_break_with_trailing_comma() {
  let source = "fn f() = someFunction(argumentNumberOne, argumentNumberTwo, argumentNumberThree, argumentNumberFourX)\n";
  let out = fmt(source);
  assert!(out.contains("someFunction(\n"), "{out}");
  assert!(out.contains("argumentNumberFourX,\n)"), "{out}");
}

#[test]
fn parse_errors_refused() {
  let err = format_source("fn broken( {\n", FileKind::Tg);
  assert!(err.is_err());
  let err = format_source("let x = 'unterminated\n", FileKind::Tg);
  assert!(err.is_err());
}

#[test]
fn empty_and_comment_only() {
  assert_eq!(fmt(""), "");
  assert_eq!(fmt("// just a comment\n"), "// just a comment\n");
}

#[test]
fn jsx_basics() {
  let source = "fn view(name) = <div>Hello, {name}!</div>\n";
  let out = fmt_tgx(source);
  assert_eq!(out, source);
  let source2 = "fn page() {\n  <section>\n    <h1>Title</h1>\n  </section>\n}\n";
  let out2 = fmt_tgx(source2);
  assert_eq!(format_tgx_twice(&out2), out2);
}

fn format_tgx_twice(source: &str) -> String {
  fmt_tgx(source)
}

fn fixture_files(dir: &Path) -> Vec<PathBuf> {
  let mut files = Vec::new();
  let mut stack = vec![dir.to_path_buf()];
  while let Some(current) = stack.pop() {
    let Ok(entries) = std::fs::read_dir(&current) else {
      continue;
    };
    for entry in entries.flatten() {
      let path = entry.path();
      if path.is_dir() {
        stack.push(path);
      } else if matches!(
        path.extension().and_then(|e| e.to_str()),
        Some("tg" | "tgx")
      ) {
        files.push(path);
      }
    }
  }
  files.sort();
  files
}

fn check_fixture(path: &Path) {
  let source = std::fs::read_to_string(path).expect("read fixture");
  let kind = if path.extension().is_some_and(|ext| ext == "tgx") {
    FileKind::Tgx
  } else {
    FileKind::Tg
  };
  let original = parse(&source, kind);
  assert!(
    !original.has_errors(),
    "{} does not parse cleanly (test precondition): {:?}",
    path.display(),
    original
      .diagnostics()
      .iter()
      .map(togi_syntax::SyntaxDiagnostic::message)
      .collect::<Vec<_>>()
  );
  let once = format_source(&source, kind)
    .unwrap_or_else(|err| panic!("{} failed to format: {err}", path.display()));
  let reparsed = parse(&once, kind);
  assert!(
    !reparsed.has_errors(),
    "{} formatted output has parse errors: {:?}\n--- formatted ---\n{once}",
    path.display(),
    reparsed
      .diagnostics()
      .iter()
      .map(togi_syntax::SyntaxDiagnostic::message)
      .collect::<Vec<_>>()
  );
  let twice = format_source(&once, kind)
    .unwrap_or_else(|err| panic!("{} failed to reformat: {err}", path.display()));
  assert_eq!(
    once,
    twice,
    "{} is not idempotent\n--- once ---\n{once}\n--- twice ---\n{twice}",
    path.display()
  );
}

#[test]
fn syntax_ok_fixtures_round_trip_and_idempotent() {
  let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../togi_syntax/tests/fixtures/ok");
  let files = fixture_files(&root);
  assert_ne!(files.len(), 0);
  for file in &files {
    check_fixture(file);
  }
}

#[test]
fn codegen_run_fixtures_round_trip_and_idempotent() {
  let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../togi_codegen/tests/fixtures/run");
  let files = fixture_files(&root);
  assert_ne!(files.len(), 0);
  for file in &files {
    check_fixture(file);
  }
}

#[test]
fn attributes_stay_at_item_level() {
  let source =
    "#[derive(Eq, Inspect)]\nexport enum Shape {\n  Circle { radius: Number },\n  Empty,\n}\n";
  assert_eq!(fmt(source), source);
}

#[test]
fn namespace_import_spacing() {
  let source = "import * as THREE from 'three'\nexport * as shapes from './shapes.tg'\n";
  assert_eq!(fmt(source), source);
}
