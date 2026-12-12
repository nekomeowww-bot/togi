//! Documentation comments (ADR-0010) as trivia.
//!
//! `/** ... */` is trivia, like Biome's `JSDoc`, so it can appear anywhere: before
//! an item, inside a block, between tokens. The lexer keeps a distinct
//! `DOC_COMMENT` token kind and the token source classifies it as a multi-line
//! comment trivia piece, which is how the lossless tree stores it; the accessors
//! here tell doc comments apart from plain `/* ... */` comments by their `/**`
//! prefix.
//!
//! A node's doc comments are the doc-comment pieces in the leading trivia of
//! its first token. A doc comment written after code on the same line is the
//! trailing trivia of that code's last token instead, so it does not document
//! the following item.

use biome_rowan::{AstNode, SyntaxTriviaPiece};

use crate::{
  TogiEffectAliasDeclaration,
  TogiEffectCtlOperation,
  TogiEffectDeclaration,
  TogiEffectFnOperation,
  TogiEnumDeclaration,
  TogiEnumVariant,
  TogiFnDeclaration,
  TogiStructDeclaration,
  TogiSyntaxNode,
  TogiTypeAliasDeclaration,
  language::TogiLanguage,
};

/// The doc comments in the leading trivia of `node`'s first token: the comment
/// trivia pieces whose text starts with `/**`.
fn doc_comments_of(node: &TogiSyntaxNode) -> Vec<SyntaxTriviaPiece<TogiLanguage>> {
  let Some(first) = node.first_token() else {
    return Vec::new();
  };
  first
    .leading_trivia()
    .pieces()
    .filter(|piece| piece.kind().is_comment() && piece.text().starts_with("/**"))
    .collect()
}

macro_rules! doc_comments_accessor {
  ($($node:ty),+ $(,)?) => {
    $(
      impl $node {
        /// The doc comments (`/** ... */`) that precede this node, from the
        /// leading trivia of its first token (ADR-0010).
        #[must_use]
        pub fn doc_comments(&self) -> Vec<SyntaxTriviaPiece<TogiLanguage>> {
          doc_comments_of(self.syntax())
        }
      }
    )+
  };
}

doc_comments_accessor!(
  TogiFnDeclaration,
  TogiStructDeclaration,
  TogiEnumDeclaration,
  TogiTypeAliasDeclaration,
  TogiEffectDeclaration,
  TogiEffectAliasDeclaration,
  TogiEffectFnOperation,
  TogiEffectCtlOperation,
  TogiEnumVariant
);
