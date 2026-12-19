//! Generates `togi_syntax`'s syntax kinds, typed AST nodes and node factories from
//! `crates/togi_syntax/togi.ungram`, using Biome's `biome_syntax_codegen`
//! (pinned by commit in the workspace `Cargo.toml`, ADR-0026).
//!
//! Biome's generator emits a few `unsafe` constructors; the workspace forbids
//! `unsafe`, so they are rewritten into safe functions here (the code they wrap
//! never relied on `unsafe` for soundness). Every generated file is formatted with
//! the workspace `rustfmt.toml`, so the output is the same on every machine.

use std::{
  fs,
  path::{Path, PathBuf},
  process::Command,
};

use anyhow::{Context, Result, bail, ensure};
use biome_string_case::Case;
use biome_syntax_codegen::{GrammarOptions, LanguageSrc, generate_grammar};
use biome_ungrammar::{Grammar, Rule};

/// What to do with the generated files.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
  /// Write the generated files into `togi_syntax`.
  Write,
  /// Fail if the committed files differ from what the grammar produces.
  Check,
}

/// Punctuation tokens: source text, syntax kind name, field name stem.
const PUNCT: &[(&str, &str, &str)] = &[
  ("(", "L_PAREN", "l_paren"),
  (")", "R_PAREN", "r_paren"),
  ("{", "L_CURLY", "l_curly"),
  ("}", "R_CURLY", "r_curly"),
  ("[", "L_BRACK", "l_brack"),
  ("]", "R_BRACK", "r_brack"),
  (",", "COMMA", "comma"),
  (";", "SEMICOLON", "semicolon"),
  (":", "COLON", "colon"),
  ("::", "COLON2", "colon2"),
  (".", "DOT", "dot"),
  ("..", "DOT2", "dot2"),
  ("=", "EQ", "eq"),
  ("==", "EQ2", "eq2"),
  ("===", "EQ3", "eq3"),
  ("!=", "NEQ", "neq"),
  ("!==", "NEQ2", "neq2"),
  ("<", "L_ANGLE", "l_angle"),
  (">", "R_ANGLE", "r_angle"),
  ("<=", "LTEQ", "lteq"),
  (">=", "GTEQ", "gteq"),
  ("+", "PLUS", "plus"),
  ("-", "MINUS", "minus"),
  ("*", "STAR", "star"),
  ("**", "STAR2", "star2"),
  ("/", "SLASH", "slash"),
  ("%", "PERCENT", "percent"),
  ("+=", "PLUS_EQ", "plus_eq"),
  ("-=", "MINUS_EQ", "minus_eq"),
  ("*=", "STAR_EQ", "star_eq"),
  ("/=", "SLASH_EQ", "slash_eq"),
  ("%=", "PERCENT_EQ", "percent_eq"),
  ("++", "PLUS2", "plus2"),
  ("--", "MINUS2", "minus2"),
  ("!", "BANG", "bang"),
  ("&&", "AMP2", "amp2"),
  ("|", "PIPE", "pipe"),
  ("||", "PIPE2", "pipe2"),
  ("|>", "PIPE_GT", "pipe_gt"),
  ("?", "QUESTION", "question"),
  ("=>", "FAT_ARROW", "fat_arrow"),
  ("->", "THIN_ARROW", "thin_arrow"),
  ("#", "HASH", "hash"),
  ("...", "DOT3", "dot3"),
  ("..=", "DOT2EQ", "dot2eq"),
  // `>>` composition (ADR-0008): never lexed as one token (see the
  // grammar); the parser remaps two adjacent `>` tokens to this kind in
  // expression position only, so nested generics keep their `>`s.
  (">>", "RANGLE2", "rangle2"),
];

/// Reserved words: the language's own (`where` for refinements, ADR-0029),
/// and words reserved only so that habits from other languages get a dedicated
/// diagnostic (ADR-0008, ADR-0018).
#[rustfmt::skip]
const KEYWORDS: &[&str] = &[
  "fn", "let", "mut", "if", "else", "match", "for", "while", "break", "continue", "in", "return",
  "struct", "enum", "type",
  "effect", "ctl", "handle", "with", "import", "from", "export", "default", "new", "unsafe",
  "self", "true", "false", "await", "try",
  "where",
  "pub", "class", "impl", "as",
];

const LITERALS: &[&str] = &[
  "DOC_COMMENT",
  "TOGI_NUMBER_LITERAL",
  "TOGI_STRING_LITERAL",
  "TOGI_STRING_HEAD",
  "TOGI_STRING_MIDDLE",
  "TOGI_STRING_TAIL",
  "TOGI_RAW_STRING_LITERAL",
  "TOGI_MULTILINE_STRING_LITERAL",
  "TOGI_MULTILINE_STRING_HEAD",
  "TOGI_MULTILINE_STRING_MIDDLE",
  "TOGI_MULTILINE_STRING_TAIL",
  "TOGI_RAW_MULTILINE_STRING_LITERAL",
  "JSX_TEXT_LITERAL",
  "JSX_STRING_LITERAL",
  "JSX_IDENT",
];

const TOKENS: &[&str] = &[
  "ERROR_TOKEN",
  "NEWLINE",
  "WHITESPACE",
  "IDENT",
  "COMMENT",
  "MULTILINE_COMMENT",
];

struct TogiSrc {
  punct: Vec<(&'static str, &'static str)>,
  nodes: Vec<&'static str>,
}

impl TogiSrc {
  fn new(grammar: &Grammar) -> Self {
    Self {
      punct: PUNCT.iter().map(|(text, kind, _)| (*text, *kind)).collect(),
      nodes: node_kinds(grammar)
        .into_iter()
        .map(|kind| &*Box::leak(kind.into_boxed_str()))
        .collect(),
    }
  }
}

impl LanguageSrc for TogiSrc {
  fn punct(&self) -> &[(&str, &str)] {
    &self.punct
  }

  fn keywords(&self) -> &[&str] {
    KEYWORDS
  }

  fn literals(&self) -> &[&str] {
    LITERALS
  }

  fn tokens(&self) -> &[&str] {
    TOKENS
  }

  fn nodes(&self) -> &[&str] {
    &self.nodes
  }

  fn prefixes(&self) -> &[&str] {
    &["togi"]
  }

  fn language_prefix(&self) -> &'static str {
    "togi"
  }

  fn to_method_name<'a>(&self, token_name: &'a str) -> &'a str {
    let text = token_name
      .strip_prefix('\'')
      .and_then(|it| it.strip_suffix('\''))
      .unwrap_or(token_name);
    PUNCT
      .iter()
      .find(|(punct, ..)| *punct == text)
      .map_or(token_name, |(.., method)| method)
  }
}

/// Syntax kinds of every node in the grammar: all rules except unions (`AnyTogi*`)
/// and the `SyntaxElement` placeholder.
fn node_kinds(grammar: &Grammar) -> Vec<String> {
  let mut kinds: Vec<String> = grammar
    .iter()
    .map(|node| &grammar[node])
    .filter(|data| data.name != "SyntaxElement")
    .filter(|data| !(data.name.starts_with("Any") && matches!(data.rule, Rule::Alt(_))))
    .map(|data| Case::Constant.convert(&data.name))
    .collect();
  kinds.sort();
  kinds.dedup();
  kinds
}

/// Root of the workspace.
///
/// # Panics
///
/// Never in practice: the crate always lives at `<root>/crates/<name>`.
#[must_use]
pub fn workspace_root() -> PathBuf {
  Path::new(env!("CARGO_MANIFEST_DIR"))
    .ancestors()
    .nth(2)
    .expect("crate lives in <root>/crates/<name>")
    .to_path_buf()
}

/// Runs the codegen in the given mode.
///
/// # Errors
///
/// Fails if the grammar is invalid, `rustfmt` cannot run, or (in [`Mode::Check`])
/// the committed files are out of date.
pub fn run(mode: Mode) -> Result<()> {
  let root = workspace_root();
  let grammar_path = root.join("crates/togi_syntax/togi.ungram");
  let target_dir = root.join("crates/togi_syntax/src/generated");
  let grammar: Grammar = fs::read_to_string(&grammar_path)
    .with_context(|| format!("reading {}", grammar_path.display()))?
    .parse()
    .map_err(|error| anyhow::anyhow!("{error}"))?;
  let src = TogiSrc::new(&grammar);

  // Inside the workspace so that rustfmt applies the workspace `rustfmt.toml`.
  let scratch = root
    .join("target/togi_syntax_codegen")
    .join(std::process::id().to_string());
  if scratch.exists() {
    fs::remove_dir_all(&scratch)?;
  }
  fs::create_dir_all(&scratch)?;
  let kind_table = kind_table(&src);
  generate_grammar(src, GrammarOptions {
    syntax_dir_path: scratch.clone(),
    factory_dir_path: scratch.clone(),
    syntax_crate_name: "crate".to_owned(),
    ungrammar_file_path: grammar_path,
    check_unions: true,
  })?;
  fs::write(scratch.join("kind_table.rs"), kind_table)?;

  let mut stale = Vec::new();
  let mut names: Vec<_> = fs::read_dir(&scratch)?
    .map(|entry| entry.map(|it| it.file_name()))
    .collect::<Result<_, _>>()?;
  names.sort();
  for name in names {
    let path = scratch.join(&name);
    let contents = make_safe(&fs::read_to_string(&path)?);
    fs::write(&path, contents)?;
    format(&root, &path)?;
    let contents = fs::read_to_string(&path)?;
    ensure!(
      !["unsafe fn", "unsafe {", "unsafe impl"]
        .iter()
        .any(|it| contents.contains(it)),
      "{} still contains `unsafe` after rewriting",
      name.to_string_lossy()
    );
    let target = target_dir.join(&name);
    match mode {
      Mode::Write => {
        fs::create_dir_all(&target_dir)?;
        fs::write(&target, contents)?;
      },
      Mode::Check =>
        if fs::read_to_string(&target).ok().as_deref() != Some(contents.as_str()) {
          stale.push(name.to_string_lossy().into_owned());
        },
    }
  }
  fs::remove_dir_all(&scratch)?;
  if !stale.is_empty() {
    bail!(
      "generated files are out of date: {}; run `just codegen`",
      stale.join(", ")
    );
  }
  Ok(())
}

/// `TogiSyntaxKind::from_raw` without `transmute`: a table in declaration order.
fn kind_table(src: &TogiSrc) -> String {
  let keywords = KEYWORDS
    .iter()
    .map(|kw| format!("{}_KW", Case::Constant.convert(kw)));
  let kinds: Vec<String> = ["TOMBSTONE", "EOF", "UNICODE_BOM"]
    .into_iter()
    .map(str::to_owned)
    .chain(PUNCT.iter().map(|(_, kind, _)| (*kind).to_owned()))
    .chain(keywords)
    .chain(LITERALS.iter().map(|it| (*it).to_owned()))
    .chain(TOKENS.iter().map(|it| (*it).to_owned()))
    .chain(src.nodes.iter().map(|it| (*it).to_owned()))
    .collect();
  let entries = kinds.iter().fold(String::new(), |mut out, kind| {
    out.push_str("  ");
    out.push_str(kind);
    out.push_str(",\n");
    out
  });
  format!(
    "//! Generated file, do not edit by hand, see `crates/togi_syntax_codegen`\n\nuse \
     crate::TogiSyntaxKind::{{self, *}};\n\n/// Every syntax kind except `__LAST`, in \
     declaration order, so that `KINDS[k as usize] == k`.\npub const KINDS: &[TogiSyntaxKind] = \
     &[\n{entries}];\n"
  )
}

/// Turns Biome's `unsafe` constructors into safe ones, and drops the absolute
/// import of the `T!` macro, which Rust rejects when the factory lives in the same
/// crate as the macro (`#[macro_use]` already makes it visible there).
fn make_safe(contents: &str) -> String {
  let contents = contents
    .replace("use crate::{T, ", "use crate::{")
    .replace(
      "pub const unsafe fn new_unchecked",
      "pub const fn new_unchecked",
    )
    .replace("pub unsafe fn new_unchecked", "pub fn new_unchecked");
  let mut out = String::with_capacity(contents.len());
  let mut rest = contents.as_str();
  // `unsafe { $crate::Node::new_unchecked(node) }` in `map_syntax_node!`
  while let Some(start) = rest.find("unsafe {") {
    out.push_str(&rest[.. start]);
    let after = &rest[start + "unsafe {".len() ..];
    let end = after.find('}').unwrap_or(after.len());
    out.push_str(after[.. end].trim());
    rest = after.get(end + 1 ..).unwrap_or_default();
  }
  out.push_str(rest);
  out
}

fn format(root: &Path, path: &Path) -> Result<()> {
  let status = Command::new("rustfmt")
    .arg("--edition=2024")
    .arg("--config-path")
    .arg(root.join("rustfmt.toml"))
    .arg(path)
    .status()
    .context("running rustfmt")?;
  ensure!(status.success(), "rustfmt failed on {}", path.display());
  Ok(())
}

#[cfg(test)]
mod tests {
  use super::{Mode, run};

  #[test]
  fn generated_code_is_fresh() {
    if let Err(error) = run(Mode::Check) {
      panic!("{error:#}");
    }
  }
}
