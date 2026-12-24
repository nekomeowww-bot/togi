//! `ast-grep-core` adapter over togi's lossless rowan CST.
//!
//! `TogiLang`/`TogiDoc` let ast-grep pattern matching and rewriting run
//! directly on the trees `togi_syntax::parse` produces — no tree-sitter
//! grammar involved. Patterns parse as the [`TogiLang`]'s file kind
//! (`.tgx` patterns may spell JSX); target documents keep the
//! [`FileKind`] they were created with, including across `do_edit`
//! reparses.

use std::{
  borrow::Cow,
  collections::BTreeMap,
  hash::{Hash, Hasher},
  marker::PhantomData,
  ops::Range,
  rc::Rc,
  sync::OnceLock,
};

use ast_grep_core::{
  Position,
  language::Language,
  matcher::{Pattern, PatternBuilder, PatternError},
  source::{Doc, Edit, SgNode},
};
use togi_syntax::{FileKind, TogiSyntaxElement, TogiSyntaxKind, TogiSyntaxNode, TogiSyntaxToken};

/// The togi language for ast-grep: kinds come from [`TogiSyntaxKind`],
/// metavariables use the `λ` expando because the togi lexer is happiest
/// with it in identifier position after `$` is rewritten away.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TogiLang {
  kind: FileKind,
}

impl Default for TogiLang {
  fn default() -> Self {
    Self { kind: FileKind::Tg }
  }
}

impl TogiLang {
  /// The language whose patterns parse as `kind` sources (`.tg`
  /// patterns cannot spell JSX; `.tgx` patterns can).
  #[must_use]
  pub const fn new(kind: FileKind) -> Self {
    Self { kind }
  }

  /// The file kind patterns for this language parse as.
  #[must_use]
  pub const fn file_kind(&self) -> FileKind {
    self.kind
  }
}

/// Any `language:` value deserializes to [`TogiLang`]: togi is the
/// only language this adapter serves, so the ast-grep rule format's
/// language tag carries no information here (rule parsing also
/// injects it when absent — see `crate::astgrep_rule`).
impl<'de> serde::Deserialize<'de> for TogiLang {
  fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
  where
    D: serde::Deserializer<'de>,
  {
    struct AnyLanguage;
    impl serde::de::Visitor<'_> for AnyLanguage {
      type Value = TogiLang;

      fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("a language name")
      }

      fn visit_str<E>(self, _value: &str) -> Result<TogiLang, E> {
        Ok(TogiLang::default())
      }

      fn visit_string<E>(self, _value: String) -> Result<TogiLang, E> {
        Ok(TogiLang::default())
      }
    }
    deserializer.deserialize_any(AnyLanguage)
  }
}

/// An ast-grep document over one togi parse tree.
#[derive(Debug, Clone)]
pub struct TogiDoc {
  src: String,
  text: Rc<str>,
  kind: FileKind,
  lang: TogiLang,
  root: TogiSyntaxNode,
}

impl TogiDoc {
  /// Parses `src` as the given file kind (`.tg` or `.tgx`).
  #[must_use]
  pub fn new(src: String, kind: FileKind) -> Self {
    let root = togi_syntax::parse(&src, kind).syntax();
    Self {
      text: Rc::from(src.as_str()),
      src,
      kind,
      lang: TogiLang::new(kind),
      root,
    }
  }

  /// The current source text (updated by `do_edit`).
  #[must_use]
  pub fn source(&self) -> &str {
    &self.src
  }

  /// The file kind this document parses as.
  #[must_use]
  pub const fn file_kind(&self) -> FileKind {
    self.kind
  }
}

/// Metavariable expando: `$X` in a pattern becomes `λX` before parsing.
const EXPANDO: char = '\u{3bb}';

/// Display name for a kind: the token text for punctuation/keywords,
/// otherwise the variant name (unique per kind).
fn kind_name(kind: TogiSyntaxKind) -> String {
  kind
    .to_string()
    .map_or_else(|| format!("{kind:?}"), str::to_owned)
}

fn kind_table() -> &'static BTreeMap<String, u16> {
  static TABLE: OnceLock<BTreeMap<String, u16>> = OnceLock::new();
  TABLE.get_or_init(|| {
    let mut map = BTreeMap::new();
    for raw in 0_u16 .. u16::from(TogiSyntaxKind::__LAST) {
      let kind = TogiSyntaxKind::from(raw);
      map.insert(kind_name(kind), raw);
    }
    map
  })
}

#[derive(Clone)]
enum El {
  Node(TogiSyntaxNode),
  Token(TogiSyntaxToken),
}

/// `SgNode` wrapper over a rowan element, used as `TogiDoc`'s node type.
/// Carries the document text so positions can be computed without
/// re-borrowing the owning `TogiDoc`.
#[derive(Clone)]
pub struct TogiNode<'r> {
  el: El,
  src: Rc<str>,
  _marker: PhantomData<&'r ()>,
}

impl TogiNode<'_> {
  fn node(node: TogiSyntaxNode, src: &Rc<str>) -> Self {
    Self {
      el: El::Node(node),
      src: src.clone(),
      _marker: PhantomData,
    }
  }

  fn elem(src: &Rc<str>, element: TogiSyntaxElement) -> Self {
    match element {
      TogiSyntaxElement::Node(node) => Self::node(node, src),
      TogiSyntaxElement::Token(token) => Self {
        el: El::Token(token),
        src: src.clone(),
        _marker: PhantomData,
      },
    }
  }

  fn kind(&self) -> TogiSyntaxKind {
    match &self.el {
      El::Node(node) => node.kind(),
      El::Token(token) => token.kind(),
    }
  }

  /// Trimmed range: leading/trailing trivia excluded. Untrimmed token
  /// text would include that trivia and break terminal comparison.
  fn offset_range(&self) -> Range<usize> {
    let range = match &self.el {
      El::Node(node) => node.text_trimmed_range(),
      El::Token(token) => token.text_trimmed_range(),
    };
    usize::try_from(u32::from(range.start())).unwrap_or(0)
      .. usize::try_from(u32::from(range.end())).unwrap_or(0)
  }

  fn pos(&self, offset: usize) -> Position {
    let offset = offset.min(self.src.len());
    let offset = floor_char_boundary(&self.src, offset);
    let upto = &self.src[.. offset];
    let line = upto.matches('\n').count();
    let line_start = upto.rfind('\n').map_or(0, |i| i + 1);
    Position::new(line, offset - line_start, offset)
  }
}

/// Largest char boundary at or below `offset` (offsets from the parser
/// are boundaries already; this only guards against slicing panics).
const fn floor_char_boundary(src: &str, mut offset: usize) -> usize {
  if offset >= src.len() {
    return src.len();
  }
  while offset > 0 && !src.is_char_boundary(offset) {
    offset -= 1;
  }
  offset
}

impl<'r> SgNode<'r> for TogiNode<'r> {
  fn parent(&self) -> Option<Self> {
    match &self.el {
      El::Node(node) => node.parent().map(|p| Self::node(p, &self.src)),
      El::Token(token) => token.parent().map(|p| Self::node(p, &self.src)),
    }
  }

  fn children(&self) -> impl ExactSizeIterator<Item = Self> {
    match &self.el {
      El::Node(node) => {
        // EOF filtered: PatternBuilder::single rejects a pattern root
        // with two children, and the EOF token is always present. The
        // Vec is needed for the ExactSizeIterator bound (Filter is not
        // ExactSizeIterator).
        #[allow(clippy::needless_collect, reason = "ExactSizeIterator bound")]
        let children: Vec<Self> = node
          .children_with_tokens()
          .map(|element| Self::elem(&self.src, element))
          .filter(|child| child.kind() != TogiSyntaxKind::EOF)
          .collect();
        children.into_iter()
      },
      El::Token(_) => Vec::new().into_iter(),
    }
  }

  fn kind(&self) -> Cow<'_, str> {
    Cow::Owned(kind_name(self.kind()))
  }

  fn kind_id(&self) -> u16 {
    u16::from(self.kind())
  }

  fn node_id(&self) -> usize {
    // biome_rowan exposes no green-node pointer, but its `Hash`/`Eq`
    // for nodes and tokens are defined on the identity key (green
    // pointer + offset), so hashing the element gives sound identity:
    // the same element reached twice hashes equal, distinct zero-width
    // siblings hash differently.
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    match &self.el {
      El::Node(node) => {
        false.hash(&mut hasher);
        node.hash(&mut hasher);
      },
      El::Token(token) => {
        true.hash(&mut hasher);
        token.hash(&mut hasher);
      },
    }
    usize::try_from(hasher.finish()).unwrap_or(usize::MAX)
  }

  fn range(&self) -> Range<usize> {
    self.offset_range()
  }

  fn start_pos(&self) -> Position {
    self.pos(self.offset_range().start)
  }

  fn end_pos(&self) -> Position {
    self.pos(self.offset_range().end)
  }

  fn is_named(&self) -> bool {
    let kind = self.kind();
    !kind.is_punct()
      && !kind.is_comment()
      && !matches!(
        kind,
        TogiSyntaxKind::NEWLINE | TogiSyntaxKind::WHITESPACE | TogiSyntaxKind::EOF
      )
  }

  fn is_error(&self) -> bool {
    matches!(
      self.kind(),
      TogiSyntaxKind::TOGI_BOGUS
        | TogiSyntaxKind::TOGI_BOGUS_EXPRESSION
        | TogiSyntaxKind::TOGI_BOGUS_ITEM
        | TogiSyntaxKind::TOGI_BOGUS_MATCH_ARM
        | TogiSyntaxKind::TOGI_BOGUS_PATTERN
        | TogiSyntaxKind::TOGI_BOGUS_STATEMENT
        | TogiSyntaxKind::TOGI_BOGUS_TYPE
    )
  }

  fn field(&self, _name: &str) -> Option<Self> {
    None
  }

  fn field_children(&self, _field_id: Option<u16>) -> impl Iterator<Item = Self> {
    std::iter::empty()
  }

  fn child_by_field_id(&self, _field_id: u16) -> Option<Self> {
    None
  }
}

impl Doc for TogiDoc {
  type Lang = TogiLang;
  type Node<'r> = TogiNode<'r>;
  type Source = String;

  fn get_lang(&self) -> &TogiLang {
    &self.lang
  }

  fn get_source(&self) -> &String {
    &self.src
  }

  fn do_edit(&mut self, edit: &Edit<String>) -> Result<(), String> {
    let end = edit
      .position
      .checked_add(edit.deleted_length)
      .filter(|end| {
        *end <= self.src.len()
          && self.src.is_char_boundary(edit.position)
          && self.src.is_char_boundary(*end)
      })
      .ok_or_else(|| {
        format!(
          "edit out of bounds: position {} deleted {} in {} bytes",
          edit.position,
          edit.deleted_length,
          self.src.len()
        )
      })?;
    let text = String::from_utf8_lossy(&edit.inserted_text).into_owned();
    self.src.replace_range(edit.position .. end, &text);
    self.text = Rc::from(self.src.as_str());
    // `parse` never fails: broken input yields bogus nodes, and the
    // tree always holds every byte. Diagnostics are not needed here.
    self.root = togi_syntax::parse(&self.src, self.kind).syntax();
    Ok(())
  }

  fn root_node(&self) -> TogiNode<'_> {
    TogiNode::node(self.root.clone(), &self.text)
  }

  fn get_node_text<'a>(&'a self, node: &TogiNode<'a>) -> Cow<'a, str> {
    self
      .src
      .get(node.range())
      .map_or(Cow::Borrowed(""), Cow::Borrowed)
  }
}

impl Language for TogiLang {
  fn kind_to_id(&self, kind: &str) -> u16 {
    kind_table().get(kind).copied().unwrap_or(u16::MAX)
  }

  fn field_to_id(&self, _field: &str) -> Option<u16> {
    None
  }

  fn build_pattern(&self, builder: &PatternBuilder) -> Result<Pattern, PatternError> {
    builder.build(|src| {
      // A pattern that does not parse in this kind is a rule error,
      // not a pattern that silently matches nothing: togi's parser
      // is error-recovering, so without this check bogus fragments
      // compile into useless patterns. Habit diagnostics
      // (`togi/habit-…`, JS-isms the grammar still trees) do not
      // invalidate the fragment's tree and are ignored.
      let parsed = togi_syntax::parse(src, self.kind);
      if let Some(diagnostic) = parsed
        .diagnostics()
        .iter()
        .find(|diagnostic| !diagnostic.code().starts_with("togi/habit-"))
      {
        let shown = src.replace(EXPANDO, "$");
        let ext = match self.kind {
          FileKind::Tg => ".tg",
          FileKind::Tgx => ".tgx",
        };
        return Err(format!(
          "pattern `{shown}` does not parse as {ext}: {}: {}",
          diagnostic.code(),
          diagnostic.message()
        ));
      }
      Ok(TogiDoc::new(src.to_owned(), self.kind))
    })
  }

  fn expando_char(&self) -> char {
    EXPANDO
  }

  fn pre_process_pattern<'q>(&self, query: &'q str) -> Cow<'q, str> {
    if query.contains('$') {
      Cow::Owned(query.replace('$', &EXPANDO.to_string()))
    } else {
      Cow::Borrowed(query)
    }
  }
}

#[cfg(test)]
#[allow(
  clippy::disallowed_types,
  reason = "ast-grep's MetaVarEnv converts only into HashMap"
)]
mod tests {
  use std::collections::HashMap;

  use ast_grep_core::{AstGrep, matcher::MatcherExt, replacer::TemplateFix};

  use super::*;

  fn find_env(pattern_src: &str, target: &str, kind: FileKind) -> Option<HashMap<String, String>> {
    let pattern = Pattern::try_new(pattern_src, TogiLang::default()).ok()?;
    let doc = AstGrep::doc(TogiDoc::new(target.to_owned(), kind));
    let matched = pattern.find_node(doc.root())?;
    Some(matched.get_env().clone().into())
  }

  fn find_tg(pattern_src: &str, target: &str) -> Option<HashMap<String, String>> {
    find_env(pattern_src, target, FileKind::Tg)
  }

  #[test]
  fn literal_match_and_mismatch() {
    let target = "fn main() {\n  foo(42)\n}\n";
    assert!(find_tg("foo(42)", target).is_some());
    assert!(find_tg("foo(43)", target).is_none());
  }

  #[test]
  fn meta_var_capture() {
    let env = find_tg("foo($X)", "fn main() {\n  foo(42)\n}\n").expect("must match");
    assert_eq!(env.get("X"), Some(&"42".to_owned()));
  }

  #[test]
  fn nested_capture() {
    let env = find_tg("foo(bar($X))", "fn main() {\n  foo(bar('hi'))\n}\n").expect("must match");
    assert_eq!(env.get("X"), Some(&"'hi'".to_owned()));
  }

  #[test]
  fn s19_capture_does_not_cross_return() {
    let env = find_tg("$X.unwrap()", "fn f() {\n  return foo.unwrap()\n}\n").expect("must match");
    assert_eq!(env.get("X"), Some(&"foo".to_owned()));
  }

  #[test]
  fn multi_capture_matches_argument_list() {
    let env = find_tg("foo($$$ARGS)", "fn main() {\n  foo(1, 2, 3)\n}\n").expect("must match");
    assert_eq!(env.get("ARGS"), Some(&"[1, 2, 3]".to_owned()));
  }

  #[test]
  fn rewrite_bar_to_baz_through_do_edit() {
    let pattern = Pattern::try_new("bar($X)", TogiLang::default()).expect("valid pattern");
    let fix = TemplateFix::try_new("baz($X)", &TogiLang::default()).expect("valid template");
    let mut doc = AstGrep::doc(TogiDoc::new(
      "fn main() {\n  bar(42)\n}\n".to_owned(),
      FileKind::Tg,
    ));
    let replaced = doc.replace(pattern, fix).expect("replace must succeed");
    assert!(replaced);
    assert_eq!(doc.root().get_doc().source(), "fn main() {\n  baz(42)\n}\n");
  }

  #[test]
  fn invalid_pattern_fragment_errors_instead_of_matching_nothing() {
    // `if (( (` is not togi in either kind: pattern compilation must
    // fail (PatternError::Parse), not build a bogus pattern.
    for kind in [FileKind::Tg, FileKind::Tgx] {
      let lang = TogiLang::new(kind);
      let err = Pattern::try_new("if (((", lang).expect_err("invalid pattern must error");
      assert!(err.to_string().contains("does not parse"), "{err}");
    }
    assert!(Pattern::try_new("foo($X)", TogiLang::default()).is_ok());
  }

  #[test]
  fn invalid_pattern_source_errors() {
    // A bare multi-capture cannot be a whole pattern (ast-grep rejects
    // it as RootMultiMetaVar); the error must surface, not panic.
    assert!(Pattern::try_new("$$$ARGS", TogiLang::default()).is_err());
    assert!(Pattern::try_new("$$$", TogiLang::default()).is_err());
  }

  #[test]
  fn tgx_kind_smoke() {
    let target = "fn main() {\n  let el = <div>{foo(42)}</div>\n}\n";
    let env = find_env("foo($X)", target, FileKind::Tgx).expect("must match in tgx");
    assert_eq!(env.get("X"), Some(&"42".to_owned()));
    let doc = TogiDoc::new(target.to_owned(), FileKind::Tgx);
    assert_eq!(doc.file_kind(), FileKind::Tgx);
  }
}
