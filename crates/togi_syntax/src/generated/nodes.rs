#![allow(clippy::enum_variant_names)]
#![allow(clippy::match_like_matches_macro)]
#![allow(clippy::explicit_counter_loop)]
#![allow(dead_code)]
#![allow(unused)]
use std::fmt::{Debug, Formatter};

use biome_rowan::{
  AstNode,
  AstNodeList,
  AstNodeListIterator,
  AstNodeSlotMap,
  AstSeparatedList,
  AstSeparatedListNodesIterator,
  RawSyntaxKind,
  SyntaxKindSet,
  SyntaxResult,
  support,
};
use serde::{Serialize, Serializer, ser::SerializeSeq};

use crate::{
  TogiLanguage as Language,
  TogiSyntaxElement as SyntaxElement,
  TogiSyntaxElementChildren as SyntaxElementChildren,
  TogiSyntaxKind::{self as SyntaxKind, *},
  TogiSyntaxList as SyntaxList,
  TogiSyntaxNode as SyntaxNode,
  TogiSyntaxToken as SyntaxToken,
  macros::map_syntax_node,
};
/// Sentinel value indicating a missing element in a dynamic node, where
/// the slots are not statically known.
pub(crate) const SLOT_MAP_EMPTY_VALUE: u8 = u8::MAX;
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct TogiArrayExpression {
  pub(crate) syntax: SyntaxNode,
}
impl TogiArrayExpression {
  /// Create an AstNode from a SyntaxNode without checking its kind
  ///
  /// # Safety
  /// This function must be guarded with a call to [AstNode::can_cast]
  /// or a match on [SyntaxNode::kind]
  #[inline]
  pub const fn new_unchecked(syntax: SyntaxNode) -> Self {
    Self { syntax }
  }

  pub fn as_fields(&self) -> TogiArrayExpressionFields {
    TogiArrayExpressionFields {
      l_brack_token: self.l_brack_token(),
      elements: self.elements(),
      r_brack_token: self.r_brack_token(),
    }
  }

  pub fn l_brack_token(&self) -> SyntaxResult<SyntaxToken> {
    support::required_token(&self.syntax, 0usize)
  }

  pub fn elements(&self) -> TogiArrayElementList {
    support::list(&self.syntax, 1usize)
  }

  pub fn r_brack_token(&self) -> SyntaxResult<SyntaxToken> {
    support::required_token(&self.syntax, 2usize)
  }
}
impl Serialize for TogiArrayExpression {
  fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
  where
    S: Serializer,
  {
    self.as_fields().serialize(serializer)
  }
}
#[derive(Serialize)]
pub struct TogiArrayExpressionFields {
  pub l_brack_token: SyntaxResult<SyntaxToken>,
  pub elements: TogiArrayElementList,
  pub r_brack_token: SyntaxResult<SyntaxToken>,
}
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct TogiAssignmentStatement {
  pub(crate) syntax: SyntaxNode,
}
impl TogiAssignmentStatement {
  /// Create an AstNode from a SyntaxNode without checking its kind
  ///
  /// # Safety
  /// This function must be guarded with a call to [AstNode::can_cast]
  /// or a match on [SyntaxNode::kind]
  #[inline]
  pub const fn new_unchecked(syntax: SyntaxNode) -> Self {
    Self { syntax }
  }

  pub fn as_fields(&self) -> TogiAssignmentStatementFields {
    TogiAssignmentStatementFields {
      target: self.target(),
      eq_token: self.eq_token(),
      value: self.value(),
    }
  }

  pub fn target(&self) -> SyntaxResult<AnyTogiExpression> {
    support::required_node(&self.syntax, 0usize)
  }

  pub fn eq_token(&self) -> SyntaxResult<SyntaxToken> {
    support::required_token(&self.syntax, 1usize)
  }

  pub fn value(&self) -> SyntaxResult<AnyTogiExpression> {
    support::required_node(&self.syntax, 2usize)
  }
}
impl Serialize for TogiAssignmentStatement {
  fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
  where
    S: Serializer,
  {
    self.as_fields().serialize(serializer)
  }
}
#[derive(Serialize)]
pub struct TogiAssignmentStatementFields {
  pub target: SyntaxResult<AnyTogiExpression>,
  pub eq_token: SyntaxResult<SyntaxToken>,
  pub value: SyntaxResult<AnyTogiExpression>,
}
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct TogiAwaitExpression {
  pub(crate) syntax: SyntaxNode,
}
impl TogiAwaitExpression {
  /// Create an AstNode from a SyntaxNode without checking its kind
  ///
  /// # Safety
  /// This function must be guarded with a call to [AstNode::can_cast]
  /// or a match on [SyntaxNode::kind]
  #[inline]
  pub const fn new_unchecked(syntax: SyntaxNode) -> Self {
    Self { syntax }
  }

  pub fn as_fields(&self) -> TogiAwaitExpressionFields {
    TogiAwaitExpressionFields {
      argument: self.argument(),
      dot_token: self.dot_token(),
      await_token: self.await_token(),
    }
  }

  pub fn argument(&self) -> SyntaxResult<AnyTogiExpression> {
    support::required_node(&self.syntax, 0usize)
  }

  pub fn dot_token(&self) -> SyntaxResult<SyntaxToken> {
    support::required_token(&self.syntax, 1usize)
  }

  pub fn await_token(&self) -> SyntaxResult<SyntaxToken> {
    support::required_token(&self.syntax, 2usize)
  }
}
impl Serialize for TogiAwaitExpression {
  fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
  where
    S: Serializer,
  {
    self.as_fields().serialize(serializer)
  }
}
#[derive(Serialize)]
pub struct TogiAwaitExpressionFields {
  pub argument: SyntaxResult<AnyTogiExpression>,
  pub dot_token: SyntaxResult<SyntaxToken>,
  pub await_token: SyntaxResult<SyntaxToken>,
}
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct TogiBinaryExpression {
  pub(crate) syntax: SyntaxNode,
}
impl TogiBinaryExpression {
  /// Create an AstNode from a SyntaxNode without checking its kind
  ///
  /// # Safety
  /// This function must be guarded with a call to [AstNode::can_cast]
  /// or a match on [SyntaxNode::kind]
  #[inline]
  pub const fn new_unchecked(syntax: SyntaxNode) -> Self {
    Self { syntax }
  }

  pub fn as_fields(&self) -> TogiBinaryExpressionFields {
    TogiBinaryExpressionFields {
      left: self.left(),
      operator: self.operator(),
      right: self.right(),
    }
  }

  pub fn left(&self) -> SyntaxResult<AnyTogiExpression> {
    support::required_node(&self.syntax, 0usize)
  }

  pub fn operator(&self) -> SyntaxResult<SyntaxToken> {
    support::required_token(&self.syntax, 1usize)
  }

  pub fn right(&self) -> SyntaxResult<AnyTogiExpression> {
    support::required_node(&self.syntax, 2usize)
  }
}
impl Serialize for TogiBinaryExpression {
  fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
  where
    S: Serializer,
  {
    self.as_fields().serialize(serializer)
  }
}
#[derive(Serialize)]
pub struct TogiBinaryExpressionFields {
  pub left: SyntaxResult<AnyTogiExpression>,
  pub operator: SyntaxResult<SyntaxToken>,
  pub right: SyntaxResult<AnyTogiExpression>,
}
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct TogiBlockExpression {
  pub(crate) syntax: SyntaxNode,
}
impl TogiBlockExpression {
  /// Create an AstNode from a SyntaxNode without checking its kind
  ///
  /// # Safety
  /// This function must be guarded with a call to [AstNode::can_cast]
  /// or a match on [SyntaxNode::kind]
  #[inline]
  pub const fn new_unchecked(syntax: SyntaxNode) -> Self {
    Self { syntax }
  }

  pub fn as_fields(&self) -> TogiBlockExpressionFields {
    TogiBlockExpressionFields {
      l_curly_token: self.l_curly_token(),
      statements: self.statements(),
      r_curly_token: self.r_curly_token(),
    }
  }

  pub fn l_curly_token(&self) -> SyntaxResult<SyntaxToken> {
    support::required_token(&self.syntax, 0usize)
  }

  pub fn statements(&self) -> TogiStatementList {
    support::list(&self.syntax, 1usize)
  }

  pub fn r_curly_token(&self) -> SyntaxResult<SyntaxToken> {
    support::required_token(&self.syntax, 2usize)
  }
}
impl Serialize for TogiBlockExpression {
  fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
  where
    S: Serializer,
  {
    self.as_fields().serialize(serializer)
  }
}
#[derive(Serialize)]
pub struct TogiBlockExpressionFields {
  pub l_curly_token: SyntaxResult<SyntaxToken>,
  pub statements: TogiStatementList,
  pub r_curly_token: SyntaxResult<SyntaxToken>,
}
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct TogiBooleanLiteralExpression {
  pub(crate) syntax: SyntaxNode,
}
impl TogiBooleanLiteralExpression {
  /// Create an AstNode from a SyntaxNode without checking its kind
  ///
  /// # Safety
  /// This function must be guarded with a call to [AstNode::can_cast]
  /// or a match on [SyntaxNode::kind]
  #[inline]
  pub const fn new_unchecked(syntax: SyntaxNode) -> Self {
    Self { syntax }
  }

  pub fn as_fields(&self) -> TogiBooleanLiteralExpressionFields {
    TogiBooleanLiteralExpressionFields {
      value: self.value(),
    }
  }

  pub fn value(&self) -> SyntaxResult<SyntaxToken> {
    support::required_token(&self.syntax, 0usize)
  }
}
impl Serialize for TogiBooleanLiteralExpression {
  fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
  where
    S: Serializer,
  {
    self.as_fields().serialize(serializer)
  }
}
#[derive(Serialize)]
pub struct TogiBooleanLiteralExpressionFields {
  pub value: SyntaxResult<SyntaxToken>,
}
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct TogiCallArguments {
  pub(crate) syntax: SyntaxNode,
}
impl TogiCallArguments {
  /// Create an AstNode from a SyntaxNode without checking its kind
  ///
  /// # Safety
  /// This function must be guarded with a call to [AstNode::can_cast]
  /// or a match on [SyntaxNode::kind]
  #[inline]
  pub const fn new_unchecked(syntax: SyntaxNode) -> Self {
    Self { syntax }
  }

  pub fn as_fields(&self) -> TogiCallArgumentsFields {
    TogiCallArgumentsFields {
      l_paren_token: self.l_paren_token(),
      items: self.items(),
      r_paren_token: self.r_paren_token(),
    }
  }

  pub fn l_paren_token(&self) -> SyntaxResult<SyntaxToken> {
    support::required_token(&self.syntax, 0usize)
  }

  pub fn items(&self) -> TogiArgumentList {
    support::list(&self.syntax, 1usize)
  }

  pub fn r_paren_token(&self) -> SyntaxResult<SyntaxToken> {
    support::required_token(&self.syntax, 2usize)
  }
}
impl Serialize for TogiCallArguments {
  fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
  where
    S: Serializer,
  {
    self.as_fields().serialize(serializer)
  }
}
#[derive(Serialize)]
pub struct TogiCallArgumentsFields {
  pub l_paren_token: SyntaxResult<SyntaxToken>,
  pub items: TogiArgumentList,
  pub r_paren_token: SyntaxResult<SyntaxToken>,
}
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct TogiCallExpression {
  pub(crate) syntax: SyntaxNode,
}
impl TogiCallExpression {
  /// Create an AstNode from a SyntaxNode without checking its kind
  ///
  /// # Safety
  /// This function must be guarded with a call to [AstNode::can_cast]
  /// or a match on [SyntaxNode::kind]
  #[inline]
  pub const fn new_unchecked(syntax: SyntaxNode) -> Self {
    Self { syntax }
  }

  pub fn as_fields(&self) -> TogiCallExpressionFields {
    TogiCallExpressionFields {
      callee: self.callee(),
      arguments: self.arguments(),
    }
  }

  pub fn callee(&self) -> SyntaxResult<AnyTogiExpression> {
    support::required_node(&self.syntax, 0usize)
  }

  pub fn arguments(&self) -> SyntaxResult<TogiCallArguments> {
    support::required_node(&self.syntax, 1usize)
  }
}
impl Serialize for TogiCallExpression {
  fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
  where
    S: Serializer,
  {
    self.as_fields().serialize(serializer)
  }
}
#[derive(Serialize)]
pub struct TogiCallExpressionFields {
  pub callee: SyntaxResult<AnyTogiExpression>,
  pub arguments: SyntaxResult<TogiCallArguments>,
}
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct TogiClosureExpression {
  pub(crate) syntax: SyntaxNode,
}
impl TogiClosureExpression {
  /// Create an AstNode from a SyntaxNode without checking its kind
  ///
  /// # Safety
  /// This function must be guarded with a call to [AstNode::can_cast]
  /// or a match on [SyntaxNode::kind]
  #[inline]
  pub const fn new_unchecked(syntax: SyntaxNode) -> Self {
    Self { syntax }
  }

  pub fn as_fields(&self) -> TogiClosureExpressionFields {
    TogiClosureExpressionFields {
      fn_token: self.fn_token(),
      parameters: self.parameters(),
      body: self.body(),
    }
  }

  pub fn fn_token(&self) -> SyntaxResult<SyntaxToken> {
    support::required_token(&self.syntax, 0usize)
  }

  pub fn parameters(&self) -> SyntaxResult<TogiParameters> {
    support::required_node(&self.syntax, 1usize)
  }

  pub fn body(&self) -> SyntaxResult<AnyTogiFunctionBody> {
    support::required_node(&self.syntax, 2usize)
  }
}
impl Serialize for TogiClosureExpression {
  fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
  where
    S: Serializer,
  {
    self.as_fields().serialize(serializer)
  }
}
#[derive(Serialize)]
pub struct TogiClosureExpressionFields {
  pub fn_token: SyntaxResult<SyntaxToken>,
  pub parameters: SyntaxResult<TogiParameters>,
  pub body: SyntaxResult<AnyTogiFunctionBody>,
}
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct TogiElseClause {
  pub(crate) syntax: SyntaxNode,
}
impl TogiElseClause {
  /// Create an AstNode from a SyntaxNode without checking its kind
  ///
  /// # Safety
  /// This function must be guarded with a call to [AstNode::can_cast]
  /// or a match on [SyntaxNode::kind]
  #[inline]
  pub const fn new_unchecked(syntax: SyntaxNode) -> Self {
    Self { syntax }
  }

  pub fn as_fields(&self) -> TogiElseClauseFields {
    TogiElseClauseFields {
      else_token: self.else_token(),
      body: self.body(),
    }
  }

  pub fn else_token(&self) -> SyntaxResult<SyntaxToken> {
    support::required_token(&self.syntax, 0usize)
  }

  pub fn body(&self) -> SyntaxResult<AnyTogiElseBody> {
    support::required_node(&self.syntax, 1usize)
  }
}
impl Serialize for TogiElseClause {
  fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
  where
    S: Serializer,
  {
    self.as_fields().serialize(serializer)
  }
}
#[derive(Serialize)]
pub struct TogiElseClauseFields {
  pub else_token: SyntaxResult<SyntaxToken>,
  pub body: SyntaxResult<AnyTogiElseBody>,
}
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct TogiExpressionBody {
  pub(crate) syntax: SyntaxNode,
}
impl TogiExpressionBody {
  /// Create an AstNode from a SyntaxNode without checking its kind
  ///
  /// # Safety
  /// This function must be guarded with a call to [AstNode::can_cast]
  /// or a match on [SyntaxNode::kind]
  #[inline]
  pub const fn new_unchecked(syntax: SyntaxNode) -> Self {
    Self { syntax }
  }

  pub fn as_fields(&self) -> TogiExpressionBodyFields {
    TogiExpressionBodyFields {
      eq_token: self.eq_token(),
      expression: self.expression(),
    }
  }

  pub fn eq_token(&self) -> SyntaxResult<SyntaxToken> {
    support::required_token(&self.syntax, 0usize)
  }

  pub fn expression(&self) -> SyntaxResult<AnyTogiExpression> {
    support::required_node(&self.syntax, 1usize)
  }
}
impl Serialize for TogiExpressionBody {
  fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
  where
    S: Serializer,
  {
    self.as_fields().serialize(serializer)
  }
}
#[derive(Serialize)]
pub struct TogiExpressionBodyFields {
  pub eq_token: SyntaxResult<SyntaxToken>,
  pub expression: SyntaxResult<AnyTogiExpression>,
}
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct TogiExpressionCondition {
  pub(crate) syntax: SyntaxNode,
}
impl TogiExpressionCondition {
  /// Create an AstNode from a SyntaxNode without checking its kind
  ///
  /// # Safety
  /// This function must be guarded with a call to [AstNode::can_cast]
  /// or a match on [SyntaxNode::kind]
  #[inline]
  pub const fn new_unchecked(syntax: SyntaxNode) -> Self {
    Self { syntax }
  }

  pub fn as_fields(&self) -> TogiExpressionConditionFields {
    TogiExpressionConditionFields {
      expression: self.expression(),
    }
  }

  pub fn expression(&self) -> SyntaxResult<AnyTogiExpression> {
    support::required_node(&self.syntax, 0usize)
  }
}
impl Serialize for TogiExpressionCondition {
  fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
  where
    S: Serializer,
  {
    self.as_fields().serialize(serializer)
  }
}
#[derive(Serialize)]
pub struct TogiExpressionConditionFields {
  pub expression: SyntaxResult<AnyTogiExpression>,
}
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct TogiExpressionStatement {
  pub(crate) syntax: SyntaxNode,
}
impl TogiExpressionStatement {
  /// Create an AstNode from a SyntaxNode without checking its kind
  ///
  /// # Safety
  /// This function must be guarded with a call to [AstNode::can_cast]
  /// or a match on [SyntaxNode::kind]
  #[inline]
  pub const fn new_unchecked(syntax: SyntaxNode) -> Self {
    Self { syntax }
  }

  pub fn as_fields(&self) -> TogiExpressionStatementFields {
    TogiExpressionStatementFields {
      expression: self.expression(),
    }
  }

  pub fn expression(&self) -> SyntaxResult<AnyTogiExpression> {
    support::required_node(&self.syntax, 0usize)
  }
}
impl Serialize for TogiExpressionStatement {
  fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
  where
    S: Serializer,
  {
    self.as_fields().serialize(serializer)
  }
}
#[derive(Serialize)]
pub struct TogiExpressionStatementFields {
  pub expression: SyntaxResult<AnyTogiExpression>,
}
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct TogiFnDeclaration {
  pub(crate) syntax: SyntaxNode,
}
impl TogiFnDeclaration {
  /// Create an AstNode from a SyntaxNode without checking its kind
  ///
  /// # Safety
  /// This function must be guarded with a call to [AstNode::can_cast]
  /// or a match on [SyntaxNode::kind]
  #[inline]
  pub const fn new_unchecked(syntax: SyntaxNode) -> Self {
    Self { syntax }
  }

  pub fn as_fields(&self) -> TogiFnDeclarationFields {
    TogiFnDeclarationFields {
      fn_token: self.fn_token(),
      name: self.name(),
      parameters: self.parameters(),
      body: self.body(),
    }
  }

  pub fn fn_token(&self) -> SyntaxResult<SyntaxToken> {
    support::required_token(&self.syntax, 0usize)
  }

  pub fn name(&self) -> SyntaxResult<TogiName> {
    support::required_node(&self.syntax, 1usize)
  }

  pub fn parameters(&self) -> SyntaxResult<TogiParameters> {
    support::required_node(&self.syntax, 2usize)
  }

  pub fn body(&self) -> SyntaxResult<AnyTogiFunctionBody> {
    support::required_node(&self.syntax, 3usize)
  }
}
impl Serialize for TogiFnDeclaration {
  fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
  where
    S: Serializer,
  {
    self.as_fields().serialize(serializer)
  }
}
#[derive(Serialize)]
pub struct TogiFnDeclarationFields {
  pub fn_token: SyntaxResult<SyntaxToken>,
  pub name: SyntaxResult<TogiName>,
  pub parameters: SyntaxResult<TogiParameters>,
  pub body: SyntaxResult<AnyTogiFunctionBody>,
}
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct TogiForStatement {
  pub(crate) syntax: SyntaxNode,
}
impl TogiForStatement {
  /// Create an AstNode from a SyntaxNode without checking its kind
  ///
  /// # Safety
  /// This function must be guarded with a call to [AstNode::can_cast]
  /// or a match on [SyntaxNode::kind]
  #[inline]
  pub const fn new_unchecked(syntax: SyntaxNode) -> Self {
    Self { syntax }
  }

  pub fn as_fields(&self) -> TogiForStatementFields {
    TogiForStatementFields {
      for_token: self.for_token(),
      pattern: self.pattern(),
      in_token: self.in_token(),
      iterable: self.iterable(),
      body: self.body(),
    }
  }

  pub fn for_token(&self) -> SyntaxResult<SyntaxToken> {
    support::required_token(&self.syntax, 0usize)
  }

  pub fn pattern(&self) -> SyntaxResult<AnyTogiPattern> {
    support::required_node(&self.syntax, 1usize)
  }

  pub fn in_token(&self) -> SyntaxResult<SyntaxToken> {
    support::required_token(&self.syntax, 2usize)
  }

  pub fn iterable(&self) -> SyntaxResult<AnyTogiExpression> {
    support::required_node(&self.syntax, 3usize)
  }

  pub fn body(&self) -> SyntaxResult<TogiBlockExpression> {
    support::required_node(&self.syntax, 4usize)
  }
}
impl Serialize for TogiForStatement {
  fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
  where
    S: Serializer,
  {
    self.as_fields().serialize(serializer)
  }
}
#[derive(Serialize)]
pub struct TogiForStatementFields {
  pub for_token: SyntaxResult<SyntaxToken>,
  pub pattern: SyntaxResult<AnyTogiPattern>,
  pub in_token: SyntaxResult<SyntaxToken>,
  pub iterable: SyntaxResult<AnyTogiExpression>,
  pub body: SyntaxResult<TogiBlockExpression>,
}
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct TogiIdentifierPattern {
  pub(crate) syntax: SyntaxNode,
}
impl TogiIdentifierPattern {
  /// Create an AstNode from a SyntaxNode without checking its kind
  ///
  /// # Safety
  /// This function must be guarded with a call to [AstNode::can_cast]
  /// or a match on [SyntaxNode::kind]
  #[inline]
  pub const fn new_unchecked(syntax: SyntaxNode) -> Self {
    Self { syntax }
  }

  pub fn as_fields(&self) -> TogiIdentifierPatternFields {
    TogiIdentifierPatternFields {
      mut_token: self.mut_token(),
      name: self.name(),
    }
  }

  pub fn mut_token(&self) -> Option<SyntaxToken> {
    support::token(&self.syntax, 0usize)
  }

  pub fn name(&self) -> SyntaxResult<TogiName> {
    support::required_node(&self.syntax, 1usize)
  }
}
impl Serialize for TogiIdentifierPattern {
  fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
  where
    S: Serializer,
  {
    self.as_fields().serialize(serializer)
  }
}
#[derive(Serialize)]
pub struct TogiIdentifierPatternFields {
  pub mut_token: Option<SyntaxToken>,
  pub name: SyntaxResult<TogiName>,
}
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct TogiIfExpression {
  pub(crate) syntax: SyntaxNode,
}
impl TogiIfExpression {
  /// Create an AstNode from a SyntaxNode without checking its kind
  ///
  /// # Safety
  /// This function must be guarded with a call to [AstNode::can_cast]
  /// or a match on [SyntaxNode::kind]
  #[inline]
  pub const fn new_unchecked(syntax: SyntaxNode) -> Self {
    Self { syntax }
  }

  pub fn as_fields(&self) -> TogiIfExpressionFields {
    TogiIfExpressionFields {
      if_token: self.if_token(),
      condition: self.condition(),
      then_branch: self.then_branch(),
      else_branch: self.else_branch(),
    }
  }

  pub fn if_token(&self) -> SyntaxResult<SyntaxToken> {
    support::required_token(&self.syntax, 0usize)
  }

  pub fn condition(&self) -> SyntaxResult<AnyTogiIfCondition> {
    support::required_node(&self.syntax, 1usize)
  }

  pub fn then_branch(&self) -> SyntaxResult<TogiBlockExpression> {
    support::required_node(&self.syntax, 2usize)
  }

  pub fn else_branch(&self) -> Option<TogiElseClause> {
    support::node(&self.syntax, 3usize)
  }
}
impl Serialize for TogiIfExpression {
  fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
  where
    S: Serializer,
  {
    self.as_fields().serialize(serializer)
  }
}
#[derive(Serialize)]
pub struct TogiIfExpressionFields {
  pub if_token: SyntaxResult<SyntaxToken>,
  pub condition: SyntaxResult<AnyTogiIfCondition>,
  pub then_branch: SyntaxResult<TogiBlockExpression>,
  pub else_branch: Option<TogiElseClause>,
}
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct TogiIndexExpression {
  pub(crate) syntax: SyntaxNode,
}
impl TogiIndexExpression {
  /// Create an AstNode from a SyntaxNode without checking its kind
  ///
  /// # Safety
  /// This function must be guarded with a call to [AstNode::can_cast]
  /// or a match on [SyntaxNode::kind]
  #[inline]
  pub const fn new_unchecked(syntax: SyntaxNode) -> Self {
    Self { syntax }
  }

  pub fn as_fields(&self) -> TogiIndexExpressionFields {
    TogiIndexExpressionFields {
      object: self.object(),
      l_brack_token: self.l_brack_token(),
      index: self.index(),
      r_brack_token: self.r_brack_token(),
    }
  }

  pub fn object(&self) -> SyntaxResult<AnyTogiExpression> {
    support::required_node(&self.syntax, 0usize)
  }

  pub fn l_brack_token(&self) -> SyntaxResult<SyntaxToken> {
    support::required_token(&self.syntax, 1usize)
  }

  pub fn index(&self) -> SyntaxResult<AnyTogiExpression> {
    support::required_node(&self.syntax, 2usize)
  }

  pub fn r_brack_token(&self) -> SyntaxResult<SyntaxToken> {
    support::required_token(&self.syntax, 3usize)
  }
}
impl Serialize for TogiIndexExpression {
  fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
  where
    S: Serializer,
  {
    self.as_fields().serialize(serializer)
  }
}
#[derive(Serialize)]
pub struct TogiIndexExpressionFields {
  pub object: SyntaxResult<AnyTogiExpression>,
  pub l_brack_token: SyntaxResult<SyntaxToken>,
  pub index: SyntaxResult<AnyTogiExpression>,
  pub r_brack_token: SyntaxResult<SyntaxToken>,
}
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct TogiJsxAttribute {
  pub(crate) syntax: SyntaxNode,
}
impl TogiJsxAttribute {
  /// Create an AstNode from a SyntaxNode without checking its kind
  ///
  /// # Safety
  /// This function must be guarded with a call to [AstNode::can_cast]
  /// or a match on [SyntaxNode::kind]
  #[inline]
  pub const fn new_unchecked(syntax: SyntaxNode) -> Self {
    Self { syntax }
  }

  pub fn as_fields(&self) -> TogiJsxAttributeFields {
    TogiJsxAttributeFields {
      name: self.name(),
      initializer: self.initializer(),
    }
  }

  pub fn name(&self) -> SyntaxResult<AnyTogiJsxTagName> {
    support::required_node(&self.syntax, 0usize)
  }

  pub fn initializer(&self) -> Option<TogiJsxAttributeInitializerClause> {
    support::node(&self.syntax, 1usize)
  }
}
impl Serialize for TogiJsxAttribute {
  fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
  where
    S: Serializer,
  {
    self.as_fields().serialize(serializer)
  }
}
#[derive(Serialize)]
pub struct TogiJsxAttributeFields {
  pub name: SyntaxResult<AnyTogiJsxTagName>,
  pub initializer: Option<TogiJsxAttributeInitializerClause>,
}
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct TogiJsxAttributeInitializerClause {
  pub(crate) syntax: SyntaxNode,
}
impl TogiJsxAttributeInitializerClause {
  /// Create an AstNode from a SyntaxNode without checking its kind
  ///
  /// # Safety
  /// This function must be guarded with a call to [AstNode::can_cast]
  /// or a match on [SyntaxNode::kind]
  #[inline]
  pub const fn new_unchecked(syntax: SyntaxNode) -> Self {
    Self { syntax }
  }

  pub fn as_fields(&self) -> TogiJsxAttributeInitializerClauseFields {
    TogiJsxAttributeInitializerClauseFields {
      eq_token: self.eq_token(),
      value: self.value(),
    }
  }

  pub fn eq_token(&self) -> SyntaxResult<SyntaxToken> {
    support::required_token(&self.syntax, 0usize)
  }

  pub fn value(&self) -> SyntaxResult<AnyTogiJsxAttributeValue> {
    support::required_node(&self.syntax, 1usize)
  }
}
impl Serialize for TogiJsxAttributeInitializerClause {
  fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
  where
    S: Serializer,
  {
    self.as_fields().serialize(serializer)
  }
}
#[derive(Serialize)]
pub struct TogiJsxAttributeInitializerClauseFields {
  pub eq_token: SyntaxResult<SyntaxToken>,
  pub value: SyntaxResult<AnyTogiJsxAttributeValue>,
}
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct TogiJsxClosingElement {
  pub(crate) syntax: SyntaxNode,
}
impl TogiJsxClosingElement {
  /// Create an AstNode from a SyntaxNode without checking its kind
  ///
  /// # Safety
  /// This function must be guarded with a call to [AstNode::can_cast]
  /// or a match on [SyntaxNode::kind]
  #[inline]
  pub const fn new_unchecked(syntax: SyntaxNode) -> Self {
    Self { syntax }
  }

  pub fn as_fields(&self) -> TogiJsxClosingElementFields {
    TogiJsxClosingElementFields {
      l_angle_token: self.l_angle_token(),
      slash_token: self.slash_token(),
      name: self.name(),
      r_angle_token: self.r_angle_token(),
    }
  }

  pub fn l_angle_token(&self) -> SyntaxResult<SyntaxToken> {
    support::required_token(&self.syntax, 0usize)
  }

  pub fn slash_token(&self) -> SyntaxResult<SyntaxToken> {
    support::required_token(&self.syntax, 1usize)
  }

  pub fn name(&self) -> Option<AnyTogiJsxTagName> {
    support::node(&self.syntax, 2usize)
  }

  pub fn r_angle_token(&self) -> SyntaxResult<SyntaxToken> {
    support::required_token(&self.syntax, 3usize)
  }
}
impl Serialize for TogiJsxClosingElement {
  fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
  where
    S: Serializer,
  {
    self.as_fields().serialize(serializer)
  }
}
#[derive(Serialize)]
pub struct TogiJsxClosingElementFields {
  pub l_angle_token: SyntaxResult<SyntaxToken>,
  pub slash_token: SyntaxResult<SyntaxToken>,
  pub name: Option<AnyTogiJsxTagName>,
  pub r_angle_token: SyntaxResult<SyntaxToken>,
}
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct TogiJsxClosingFragment {
  pub(crate) syntax: SyntaxNode,
}
impl TogiJsxClosingFragment {
  /// Create an AstNode from a SyntaxNode without checking its kind
  ///
  /// # Safety
  /// This function must be guarded with a call to [AstNode::can_cast]
  /// or a match on [SyntaxNode::kind]
  #[inline]
  pub const fn new_unchecked(syntax: SyntaxNode) -> Self {
    Self { syntax }
  }

  pub fn as_fields(&self) -> TogiJsxClosingFragmentFields {
    TogiJsxClosingFragmentFields {
      l_angle_token: self.l_angle_token(),
      slash_token: self.slash_token(),
      r_angle_token: self.r_angle_token(),
    }
  }

  pub fn l_angle_token(&self) -> SyntaxResult<SyntaxToken> {
    support::required_token(&self.syntax, 0usize)
  }

  pub fn slash_token(&self) -> SyntaxResult<SyntaxToken> {
    support::required_token(&self.syntax, 1usize)
  }

  pub fn r_angle_token(&self) -> SyntaxResult<SyntaxToken> {
    support::required_token(&self.syntax, 2usize)
  }
}
impl Serialize for TogiJsxClosingFragment {
  fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
  where
    S: Serializer,
  {
    self.as_fields().serialize(serializer)
  }
}
#[derive(Serialize)]
pub struct TogiJsxClosingFragmentFields {
  pub l_angle_token: SyntaxResult<SyntaxToken>,
  pub slash_token: SyntaxResult<SyntaxToken>,
  pub r_angle_token: SyntaxResult<SyntaxToken>,
}
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct TogiJsxElementExpression {
  pub(crate) syntax: SyntaxNode,
}
impl TogiJsxElementExpression {
  /// Create an AstNode from a SyntaxNode without checking its kind
  ///
  /// # Safety
  /// This function must be guarded with a call to [AstNode::can_cast]
  /// or a match on [SyntaxNode::kind]
  #[inline]
  pub const fn new_unchecked(syntax: SyntaxNode) -> Self {
    Self { syntax }
  }

  pub fn as_fields(&self) -> TogiJsxElementExpressionFields {
    TogiJsxElementExpressionFields {
      opening_tag: self.opening_tag(),
      children: self.children(),
      closing_tag: self.closing_tag(),
    }
  }

  pub fn opening_tag(&self) -> SyntaxResult<TogiJsxOpeningElement> {
    support::required_node(&self.syntax, 0usize)
  }

  pub fn children(&self) -> TogiJsxChildList {
    support::list(&self.syntax, 1usize)
  }

  pub fn closing_tag(&self) -> SyntaxResult<TogiJsxClosingElement> {
    support::required_node(&self.syntax, 2usize)
  }
}
impl Serialize for TogiJsxElementExpression {
  fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
  where
    S: Serializer,
  {
    self.as_fields().serialize(serializer)
  }
}
#[derive(Serialize)]
pub struct TogiJsxElementExpressionFields {
  pub opening_tag: SyntaxResult<TogiJsxOpeningElement>,
  pub children: TogiJsxChildList,
  pub closing_tag: SyntaxResult<TogiJsxClosingElement>,
}
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct TogiJsxExpressionAttributeValue {
  pub(crate) syntax: SyntaxNode,
}
impl TogiJsxExpressionAttributeValue {
  /// Create an AstNode from a SyntaxNode without checking its kind
  ///
  /// # Safety
  /// This function must be guarded with a call to [AstNode::can_cast]
  /// or a match on [SyntaxNode::kind]
  #[inline]
  pub const fn new_unchecked(syntax: SyntaxNode) -> Self {
    Self { syntax }
  }

  pub fn as_fields(&self) -> TogiJsxExpressionAttributeValueFields {
    TogiJsxExpressionAttributeValueFields {
      l_curly_token: self.l_curly_token(),
      expression: self.expression(),
      r_curly_token: self.r_curly_token(),
    }
  }

  pub fn l_curly_token(&self) -> SyntaxResult<SyntaxToken> {
    support::required_token(&self.syntax, 0usize)
  }

  pub fn expression(&self) -> SyntaxResult<AnyTogiExpression> {
    support::required_node(&self.syntax, 1usize)
  }

  pub fn r_curly_token(&self) -> SyntaxResult<SyntaxToken> {
    support::required_token(&self.syntax, 2usize)
  }
}
impl Serialize for TogiJsxExpressionAttributeValue {
  fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
  where
    S: Serializer,
  {
    self.as_fields().serialize(serializer)
  }
}
#[derive(Serialize)]
pub struct TogiJsxExpressionAttributeValueFields {
  pub l_curly_token: SyntaxResult<SyntaxToken>,
  pub expression: SyntaxResult<AnyTogiExpression>,
  pub r_curly_token: SyntaxResult<SyntaxToken>,
}
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct TogiJsxExpressionChild {
  pub(crate) syntax: SyntaxNode,
}
impl TogiJsxExpressionChild {
  /// Create an AstNode from a SyntaxNode without checking its kind
  ///
  /// # Safety
  /// This function must be guarded with a call to [AstNode::can_cast]
  /// or a match on [SyntaxNode::kind]
  #[inline]
  pub const fn new_unchecked(syntax: SyntaxNode) -> Self {
    Self { syntax }
  }

  pub fn as_fields(&self) -> TogiJsxExpressionChildFields {
    TogiJsxExpressionChildFields {
      l_curly_token: self.l_curly_token(),
      expression: self.expression(),
      r_curly_token: self.r_curly_token(),
    }
  }

  pub fn l_curly_token(&self) -> SyntaxResult<SyntaxToken> {
    support::required_token(&self.syntax, 0usize)
  }

  pub fn expression(&self) -> Option<AnyTogiExpression> {
    support::node(&self.syntax, 1usize)
  }

  pub fn r_curly_token(&self) -> SyntaxResult<SyntaxToken> {
    support::required_token(&self.syntax, 2usize)
  }
}
impl Serialize for TogiJsxExpressionChild {
  fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
  where
    S: Serializer,
  {
    self.as_fields().serialize(serializer)
  }
}
#[derive(Serialize)]
pub struct TogiJsxExpressionChildFields {
  pub l_curly_token: SyntaxResult<SyntaxToken>,
  pub expression: Option<AnyTogiExpression>,
  pub r_curly_token: SyntaxResult<SyntaxToken>,
}
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct TogiJsxFragmentExpression {
  pub(crate) syntax: SyntaxNode,
}
impl TogiJsxFragmentExpression {
  /// Create an AstNode from a SyntaxNode without checking its kind
  ///
  /// # Safety
  /// This function must be guarded with a call to [AstNode::can_cast]
  /// or a match on [SyntaxNode::kind]
  #[inline]
  pub const fn new_unchecked(syntax: SyntaxNode) -> Self {
    Self { syntax }
  }

  pub fn as_fields(&self) -> TogiJsxFragmentExpressionFields {
    TogiJsxFragmentExpressionFields {
      opening_tag: self.opening_tag(),
      children: self.children(),
      closing_tag: self.closing_tag(),
    }
  }

  pub fn opening_tag(&self) -> SyntaxResult<TogiJsxOpeningFragment> {
    support::required_node(&self.syntax, 0usize)
  }

  pub fn children(&self) -> TogiJsxChildList {
    support::list(&self.syntax, 1usize)
  }

  pub fn closing_tag(&self) -> SyntaxResult<TogiJsxClosingFragment> {
    support::required_node(&self.syntax, 2usize)
  }
}
impl Serialize for TogiJsxFragmentExpression {
  fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
  where
    S: Serializer,
  {
    self.as_fields().serialize(serializer)
  }
}
#[derive(Serialize)]
pub struct TogiJsxFragmentExpressionFields {
  pub opening_tag: SyntaxResult<TogiJsxOpeningFragment>,
  pub children: TogiJsxChildList,
  pub closing_tag: SyntaxResult<TogiJsxClosingFragment>,
}
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct TogiJsxMemberName {
  pub(crate) syntax: SyntaxNode,
}
impl TogiJsxMemberName {
  /// Create an AstNode from a SyntaxNode without checking its kind
  ///
  /// # Safety
  /// This function must be guarded with a call to [AstNode::can_cast]
  /// or a match on [SyntaxNode::kind]
  #[inline]
  pub const fn new_unchecked(syntax: SyntaxNode) -> Self {
    Self { syntax }
  }

  pub fn as_fields(&self) -> TogiJsxMemberNameFields {
    TogiJsxMemberNameFields {
      object: self.object(),
      dot_token: self.dot_token(),
      member: self.member(),
    }
  }

  pub fn object(&self) -> SyntaxResult<AnyTogiJsxTagName> {
    support::required_node(&self.syntax, 0usize)
  }

  pub fn dot_token(&self) -> SyntaxResult<SyntaxToken> {
    support::required_token(&self.syntax, 1usize)
  }

  pub fn member(&self) -> SyntaxResult<TogiJsxName> {
    support::required_node(&self.syntax, 2usize)
  }
}
impl Serialize for TogiJsxMemberName {
  fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
  where
    S: Serializer,
  {
    self.as_fields().serialize(serializer)
  }
}
#[derive(Serialize)]
pub struct TogiJsxMemberNameFields {
  pub object: SyntaxResult<AnyTogiJsxTagName>,
  pub dot_token: SyntaxResult<SyntaxToken>,
  pub member: SyntaxResult<TogiJsxName>,
}
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct TogiJsxName {
  pub(crate) syntax: SyntaxNode,
}
impl TogiJsxName {
  /// Create an AstNode from a SyntaxNode without checking its kind
  ///
  /// # Safety
  /// This function must be guarded with a call to [AstNode::can_cast]
  /// or a match on [SyntaxNode::kind]
  #[inline]
  pub const fn new_unchecked(syntax: SyntaxNode) -> Self {
    Self { syntax }
  }

  pub fn as_fields(&self) -> TogiJsxNameFields {
    TogiJsxNameFields {
      value_token: self.value_token(),
    }
  }

  pub fn value_token(&self) -> SyntaxResult<SyntaxToken> {
    support::required_token(&self.syntax, 0usize)
  }
}
impl Serialize for TogiJsxName {
  fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
  where
    S: Serializer,
  {
    self.as_fields().serialize(serializer)
  }
}
#[derive(Serialize)]
pub struct TogiJsxNameFields {
  pub value_token: SyntaxResult<SyntaxToken>,
}
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct TogiJsxNamespaceName {
  pub(crate) syntax: SyntaxNode,
}
impl TogiJsxNamespaceName {
  /// Create an AstNode from a SyntaxNode without checking its kind
  ///
  /// # Safety
  /// This function must be guarded with a call to [AstNode::can_cast]
  /// or a match on [SyntaxNode::kind]
  #[inline]
  pub const fn new_unchecked(syntax: SyntaxNode) -> Self {
    Self { syntax }
  }

  pub fn as_fields(&self) -> TogiJsxNamespaceNameFields {
    TogiJsxNamespaceNameFields {
      namespace: self.namespace(),
      colon_token: self.colon_token(),
      name: self.name(),
    }
  }

  pub fn namespace(&self) -> SyntaxResult<TogiJsxName> {
    support::required_node(&self.syntax, 0usize)
  }

  pub fn colon_token(&self) -> SyntaxResult<SyntaxToken> {
    support::required_token(&self.syntax, 1usize)
  }

  pub fn name(&self) -> SyntaxResult<TogiJsxName> {
    support::required_node(&self.syntax, 2usize)
  }
}
impl Serialize for TogiJsxNamespaceName {
  fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
  where
    S: Serializer,
  {
    self.as_fields().serialize(serializer)
  }
}
#[derive(Serialize)]
pub struct TogiJsxNamespaceNameFields {
  pub namespace: SyntaxResult<TogiJsxName>,
  pub colon_token: SyntaxResult<SyntaxToken>,
  pub name: SyntaxResult<TogiJsxName>,
}
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct TogiJsxOpeningElement {
  pub(crate) syntax: SyntaxNode,
}
impl TogiJsxOpeningElement {
  /// Create an AstNode from a SyntaxNode without checking its kind
  ///
  /// # Safety
  /// This function must be guarded with a call to [AstNode::can_cast]
  /// or a match on [SyntaxNode::kind]
  #[inline]
  pub const fn new_unchecked(syntax: SyntaxNode) -> Self {
    Self { syntax }
  }

  pub fn as_fields(&self) -> TogiJsxOpeningElementFields {
    TogiJsxOpeningElementFields {
      l_angle_token: self.l_angle_token(),
      name: self.name(),
      attributes: self.attributes(),
      r_angle_token: self.r_angle_token(),
    }
  }

  pub fn l_angle_token(&self) -> SyntaxResult<SyntaxToken> {
    support::required_token(&self.syntax, 0usize)
  }

  pub fn name(&self) -> SyntaxResult<AnyTogiJsxTagName> {
    support::required_node(&self.syntax, 1usize)
  }

  pub fn attributes(&self) -> TogiJsxAttributeList {
    support::list(&self.syntax, 2usize)
  }

  pub fn r_angle_token(&self) -> SyntaxResult<SyntaxToken> {
    support::required_token(&self.syntax, 3usize)
  }
}
impl Serialize for TogiJsxOpeningElement {
  fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
  where
    S: Serializer,
  {
    self.as_fields().serialize(serializer)
  }
}
#[derive(Serialize)]
pub struct TogiJsxOpeningElementFields {
  pub l_angle_token: SyntaxResult<SyntaxToken>,
  pub name: SyntaxResult<AnyTogiJsxTagName>,
  pub attributes: TogiJsxAttributeList,
  pub r_angle_token: SyntaxResult<SyntaxToken>,
}
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct TogiJsxOpeningFragment {
  pub(crate) syntax: SyntaxNode,
}
impl TogiJsxOpeningFragment {
  /// Create an AstNode from a SyntaxNode without checking its kind
  ///
  /// # Safety
  /// This function must be guarded with a call to [AstNode::can_cast]
  /// or a match on [SyntaxNode::kind]
  #[inline]
  pub const fn new_unchecked(syntax: SyntaxNode) -> Self {
    Self { syntax }
  }

  pub fn as_fields(&self) -> TogiJsxOpeningFragmentFields {
    TogiJsxOpeningFragmentFields {
      l_angle_token: self.l_angle_token(),
      r_angle_token: self.r_angle_token(),
    }
  }

  pub fn l_angle_token(&self) -> SyntaxResult<SyntaxToken> {
    support::required_token(&self.syntax, 0usize)
  }

  pub fn r_angle_token(&self) -> SyntaxResult<SyntaxToken> {
    support::required_token(&self.syntax, 1usize)
  }
}
impl Serialize for TogiJsxOpeningFragment {
  fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
  where
    S: Serializer,
  {
    self.as_fields().serialize(serializer)
  }
}
#[derive(Serialize)]
pub struct TogiJsxOpeningFragmentFields {
  pub l_angle_token: SyntaxResult<SyntaxToken>,
  pub r_angle_token: SyntaxResult<SyntaxToken>,
}
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct TogiJsxSelfClosingElementExpression {
  pub(crate) syntax: SyntaxNode,
}
impl TogiJsxSelfClosingElementExpression {
  /// Create an AstNode from a SyntaxNode without checking its kind
  ///
  /// # Safety
  /// This function must be guarded with a call to [AstNode::can_cast]
  /// or a match on [SyntaxNode::kind]
  #[inline]
  pub const fn new_unchecked(syntax: SyntaxNode) -> Self {
    Self { syntax }
  }

  pub fn as_fields(&self) -> TogiJsxSelfClosingElementExpressionFields {
    TogiJsxSelfClosingElementExpressionFields {
      l_angle_token: self.l_angle_token(),
      name: self.name(),
      attributes: self.attributes(),
      slash_token: self.slash_token(),
      r_angle_token: self.r_angle_token(),
    }
  }

  pub fn l_angle_token(&self) -> SyntaxResult<SyntaxToken> {
    support::required_token(&self.syntax, 0usize)
  }

  pub fn name(&self) -> SyntaxResult<AnyTogiJsxTagName> {
    support::required_node(&self.syntax, 1usize)
  }

  pub fn attributes(&self) -> TogiJsxAttributeList {
    support::list(&self.syntax, 2usize)
  }

  pub fn slash_token(&self) -> SyntaxResult<SyntaxToken> {
    support::required_token(&self.syntax, 3usize)
  }

  pub fn r_angle_token(&self) -> SyntaxResult<SyntaxToken> {
    support::required_token(&self.syntax, 4usize)
  }
}
impl Serialize for TogiJsxSelfClosingElementExpression {
  fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
  where
    S: Serializer,
  {
    self.as_fields().serialize(serializer)
  }
}
#[derive(Serialize)]
pub struct TogiJsxSelfClosingElementExpressionFields {
  pub l_angle_token: SyntaxResult<SyntaxToken>,
  pub name: SyntaxResult<AnyTogiJsxTagName>,
  pub attributes: TogiJsxAttributeList,
  pub slash_token: SyntaxResult<SyntaxToken>,
  pub r_angle_token: SyntaxResult<SyntaxToken>,
}
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct TogiJsxSpreadAttribute {
  pub(crate) syntax: SyntaxNode,
}
impl TogiJsxSpreadAttribute {
  /// Create an AstNode from a SyntaxNode without checking its kind
  ///
  /// # Safety
  /// This function must be guarded with a call to [AstNode::can_cast]
  /// or a match on [SyntaxNode::kind]
  #[inline]
  pub const fn new_unchecked(syntax: SyntaxNode) -> Self {
    Self { syntax }
  }

  pub fn as_fields(&self) -> TogiJsxSpreadAttributeFields {
    TogiJsxSpreadAttributeFields {
      l_curly_token: self.l_curly_token(),
      dot3_token: self.dot3_token(),
      argument: self.argument(),
      r_curly_token: self.r_curly_token(),
    }
  }

  pub fn l_curly_token(&self) -> SyntaxResult<SyntaxToken> {
    support::required_token(&self.syntax, 0usize)
  }

  pub fn dot3_token(&self) -> SyntaxResult<SyntaxToken> {
    support::required_token(&self.syntax, 1usize)
  }

  pub fn argument(&self) -> Option<AnyTogiExpression> {
    support::node(&self.syntax, 2usize)
  }

  pub fn r_curly_token(&self) -> SyntaxResult<SyntaxToken> {
    support::required_token(&self.syntax, 3usize)
  }
}
impl Serialize for TogiJsxSpreadAttribute {
  fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
  where
    S: Serializer,
  {
    self.as_fields().serialize(serializer)
  }
}
#[derive(Serialize)]
pub struct TogiJsxSpreadAttributeFields {
  pub l_curly_token: SyntaxResult<SyntaxToken>,
  pub dot3_token: SyntaxResult<SyntaxToken>,
  pub argument: Option<AnyTogiExpression>,
  pub r_curly_token: SyntaxResult<SyntaxToken>,
}
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct TogiJsxString {
  pub(crate) syntax: SyntaxNode,
}
impl TogiJsxString {
  /// Create an AstNode from a SyntaxNode without checking its kind
  ///
  /// # Safety
  /// This function must be guarded with a call to [AstNode::can_cast]
  /// or a match on [SyntaxNode::kind]
  #[inline]
  pub const fn new_unchecked(syntax: SyntaxNode) -> Self {
    Self { syntax }
  }

  pub fn as_fields(&self) -> TogiJsxStringFields {
    TogiJsxStringFields {
      value_token: self.value_token(),
    }
  }

  pub fn value_token(&self) -> SyntaxResult<SyntaxToken> {
    support::required_token(&self.syntax, 0usize)
  }
}
impl Serialize for TogiJsxString {
  fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
  where
    S: Serializer,
  {
    self.as_fields().serialize(serializer)
  }
}
#[derive(Serialize)]
pub struct TogiJsxStringFields {
  pub value_token: SyntaxResult<SyntaxToken>,
}
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct TogiJsxText {
  pub(crate) syntax: SyntaxNode,
}
impl TogiJsxText {
  /// Create an AstNode from a SyntaxNode without checking its kind
  ///
  /// # Safety
  /// This function must be guarded with a call to [AstNode::can_cast]
  /// or a match on [SyntaxNode::kind]
  #[inline]
  pub const fn new_unchecked(syntax: SyntaxNode) -> Self {
    Self { syntax }
  }

  pub fn as_fields(&self) -> TogiJsxTextFields {
    TogiJsxTextFields {
      value_token: self.value_token(),
    }
  }

  pub fn value_token(&self) -> SyntaxResult<SyntaxToken> {
    support::required_token(&self.syntax, 0usize)
  }
}
impl Serialize for TogiJsxText {
  fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
  where
    S: Serializer,
  {
    self.as_fields().serialize(serializer)
  }
}
#[derive(Serialize)]
pub struct TogiJsxTextFields {
  pub value_token: SyntaxResult<SyntaxToken>,
}
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct TogiLetCondition {
  pub(crate) syntax: SyntaxNode,
}
impl TogiLetCondition {
  /// Create an AstNode from a SyntaxNode without checking its kind
  ///
  /// # Safety
  /// This function must be guarded with a call to [AstNode::can_cast]
  /// or a match on [SyntaxNode::kind]
  #[inline]
  pub const fn new_unchecked(syntax: SyntaxNode) -> Self {
    Self { syntax }
  }

  pub fn as_fields(&self) -> TogiLetConditionFields {
    TogiLetConditionFields {
      let_token: self.let_token(),
      pattern: self.pattern(),
      eq_token: self.eq_token(),
      expression: self.expression(),
    }
  }

  pub fn let_token(&self) -> SyntaxResult<SyntaxToken> {
    support::required_token(&self.syntax, 0usize)
  }

  pub fn pattern(&self) -> SyntaxResult<AnyTogiPattern> {
    support::required_node(&self.syntax, 1usize)
  }

  pub fn eq_token(&self) -> SyntaxResult<SyntaxToken> {
    support::required_token(&self.syntax, 2usize)
  }

  pub fn expression(&self) -> SyntaxResult<AnyTogiExpression> {
    support::required_node(&self.syntax, 3usize)
  }
}
impl Serialize for TogiLetCondition {
  fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
  where
    S: Serializer,
  {
    self.as_fields().serialize(serializer)
  }
}
#[derive(Serialize)]
pub struct TogiLetConditionFields {
  pub let_token: SyntaxResult<SyntaxToken>,
  pub pattern: SyntaxResult<AnyTogiPattern>,
  pub eq_token: SyntaxResult<SyntaxToken>,
  pub expression: SyntaxResult<AnyTogiExpression>,
}
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct TogiLetElseClause {
  pub(crate) syntax: SyntaxNode,
}
impl TogiLetElseClause {
  /// Create an AstNode from a SyntaxNode without checking its kind
  ///
  /// # Safety
  /// This function must be guarded with a call to [AstNode::can_cast]
  /// or a match on [SyntaxNode::kind]
  #[inline]
  pub const fn new_unchecked(syntax: SyntaxNode) -> Self {
    Self { syntax }
  }

  pub fn as_fields(&self) -> TogiLetElseClauseFields {
    TogiLetElseClauseFields {
      else_token: self.else_token(),
      body: self.body(),
    }
  }

  pub fn else_token(&self) -> SyntaxResult<SyntaxToken> {
    support::required_token(&self.syntax, 0usize)
  }

  pub fn body(&self) -> SyntaxResult<TogiBlockExpression> {
    support::required_node(&self.syntax, 1usize)
  }
}
impl Serialize for TogiLetElseClause {
  fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
  where
    S: Serializer,
  {
    self.as_fields().serialize(serializer)
  }
}
#[derive(Serialize)]
pub struct TogiLetElseClauseFields {
  pub else_token: SyntaxResult<SyntaxToken>,
  pub body: SyntaxResult<TogiBlockExpression>,
}
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct TogiLetStatement {
  pub(crate) syntax: SyntaxNode,
}
impl TogiLetStatement {
  /// Create an AstNode from a SyntaxNode without checking its kind
  ///
  /// # Safety
  /// This function must be guarded with a call to [AstNode::can_cast]
  /// or a match on [SyntaxNode::kind]
  #[inline]
  pub const fn new_unchecked(syntax: SyntaxNode) -> Self {
    Self { syntax }
  }

  pub fn as_fields(&self) -> TogiLetStatementFields {
    TogiLetStatementFields {
      let_token: self.let_token(),
      pattern: self.pattern(),
      type_annotation: self.type_annotation(),
      eq_token: self.eq_token(),
      initializer: self.initializer(),
      else_clause: self.else_clause(),
    }
  }

  pub fn let_token(&self) -> SyntaxResult<SyntaxToken> {
    support::required_token(&self.syntax, 0usize)
  }

  pub fn pattern(&self) -> SyntaxResult<AnyTogiPattern> {
    support::required_node(&self.syntax, 1usize)
  }

  pub fn type_annotation(&self) -> Option<TogiTypeAnnotation> {
    support::node(&self.syntax, 2usize)
  }

  pub fn eq_token(&self) -> SyntaxResult<SyntaxToken> {
    support::required_token(&self.syntax, 3usize)
  }

  pub fn initializer(&self) -> SyntaxResult<AnyTogiExpression> {
    support::required_node(&self.syntax, 4usize)
  }

  pub fn else_clause(&self) -> Option<TogiLetElseClause> {
    support::node(&self.syntax, 5usize)
  }
}
impl Serialize for TogiLetStatement {
  fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
  where
    S: Serializer,
  {
    self.as_fields().serialize(serializer)
  }
}
#[derive(Serialize)]
pub struct TogiLetStatementFields {
  pub let_token: SyntaxResult<SyntaxToken>,
  pub pattern: SyntaxResult<AnyTogiPattern>,
  pub type_annotation: Option<TogiTypeAnnotation>,
  pub eq_token: SyntaxResult<SyntaxToken>,
  pub initializer: SyntaxResult<AnyTogiExpression>,
  pub else_clause: Option<TogiLetElseClause>,
}
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct TogiMemberExpression {
  pub(crate) syntax: SyntaxNode,
}
impl TogiMemberExpression {
  /// Create an AstNode from a SyntaxNode without checking its kind
  ///
  /// # Safety
  /// This function must be guarded with a call to [AstNode::can_cast]
  /// or a match on [SyntaxNode::kind]
  #[inline]
  pub const fn new_unchecked(syntax: SyntaxNode) -> Self {
    Self { syntax }
  }

  pub fn as_fields(&self) -> TogiMemberExpressionFields {
    TogiMemberExpressionFields {
      object: self.object(),
      dot_token: self.dot_token(),
      member: self.member(),
      type_arguments: self.type_arguments(),
    }
  }

  pub fn object(&self) -> SyntaxResult<AnyTogiExpression> {
    support::required_node(&self.syntax, 0usize)
  }

  pub fn dot_token(&self) -> SyntaxResult<SyntaxToken> {
    support::required_token(&self.syntax, 1usize)
  }

  pub fn member(&self) -> SyntaxResult<TogiName> {
    support::required_node(&self.syntax, 2usize)
  }

  pub fn type_arguments(&self) -> Option<TogiTurbofish> {
    support::node(&self.syntax, 3usize)
  }
}
impl Serialize for TogiMemberExpression {
  fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
  where
    S: Serializer,
  {
    self.as_fields().serialize(serializer)
  }
}
#[derive(Serialize)]
pub struct TogiMemberExpressionFields {
  pub object: SyntaxResult<AnyTogiExpression>,
  pub dot_token: SyntaxResult<SyntaxToken>,
  pub member: SyntaxResult<TogiName>,
  pub type_arguments: Option<TogiTurbofish>,
}
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct TogiModule {
  pub(crate) syntax: SyntaxNode,
}
impl TogiModule {
  /// Create an AstNode from a SyntaxNode without checking its kind
  ///
  /// # Safety
  /// This function must be guarded with a call to [AstNode::can_cast]
  /// or a match on [SyntaxNode::kind]
  #[inline]
  pub const fn new_unchecked(syntax: SyntaxNode) -> Self {
    Self { syntax }
  }

  pub fn as_fields(&self) -> TogiModuleFields {
    TogiModuleFields {
      items: self.items(),
      eof_token: self.eof_token(),
    }
  }

  pub fn items(&self) -> TogiItemList {
    support::list(&self.syntax, 0usize)
  }

  pub fn eof_token(&self) -> SyntaxResult<SyntaxToken> {
    support::required_token(&self.syntax, 1usize)
  }
}
impl Serialize for TogiModule {
  fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
  where
    S: Serializer,
  {
    self.as_fields().serialize(serializer)
  }
}
#[derive(Serialize)]
pub struct TogiModuleFields {
  pub items: TogiItemList,
  pub eof_token: SyntaxResult<SyntaxToken>,
}
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct TogiName {
  pub(crate) syntax: SyntaxNode,
}
impl TogiName {
  /// Create an AstNode from a SyntaxNode without checking its kind
  ///
  /// # Safety
  /// This function must be guarded with a call to [AstNode::can_cast]
  /// or a match on [SyntaxNode::kind]
  #[inline]
  pub const fn new_unchecked(syntax: SyntaxNode) -> Self {
    Self { syntax }
  }

  pub fn as_fields(&self) -> TogiNameFields {
    TogiNameFields {
      value_token: self.value_token(),
    }
  }

  pub fn value_token(&self) -> SyntaxResult<SyntaxToken> {
    support::required_token(&self.syntax, 0usize)
  }
}
impl Serialize for TogiName {
  fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
  where
    S: Serializer,
  {
    self.as_fields().serialize(serializer)
  }
}
#[derive(Serialize)]
pub struct TogiNameFields {
  pub value_token: SyntaxResult<SyntaxToken>,
}
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct TogiNamedArgument {
  pub(crate) syntax: SyntaxNode,
}
impl TogiNamedArgument {
  /// Create an AstNode from a SyntaxNode without checking its kind
  ///
  /// # Safety
  /// This function must be guarded with a call to [AstNode::can_cast]
  /// or a match on [SyntaxNode::kind]
  #[inline]
  pub const fn new_unchecked(syntax: SyntaxNode) -> Self {
    Self { syntax }
  }

  pub fn as_fields(&self) -> TogiNamedArgumentFields {
    TogiNamedArgumentFields {
      name: self.name(),
      colon_token: self.colon_token(),
      value: self.value(),
    }
  }

  pub fn name(&self) -> SyntaxResult<TogiName> {
    support::required_node(&self.syntax, 0usize)
  }

  pub fn colon_token(&self) -> SyntaxResult<SyntaxToken> {
    support::required_token(&self.syntax, 1usize)
  }

  pub fn value(&self) -> SyntaxResult<AnyTogiExpression> {
    support::required_node(&self.syntax, 2usize)
  }
}
impl Serialize for TogiNamedArgument {
  fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
  where
    S: Serializer,
  {
    self.as_fields().serialize(serializer)
  }
}
#[derive(Serialize)]
pub struct TogiNamedArgumentFields {
  pub name: SyntaxResult<TogiName>,
  pub colon_token: SyntaxResult<SyntaxToken>,
  pub value: SyntaxResult<AnyTogiExpression>,
}
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct TogiNewExpression {
  pub(crate) syntax: SyntaxNode,
}
impl TogiNewExpression {
  /// Create an AstNode from a SyntaxNode without checking its kind
  ///
  /// # Safety
  /// This function must be guarded with a call to [AstNode::can_cast]
  /// or a match on [SyntaxNode::kind]
  #[inline]
  pub const fn new_unchecked(syntax: SyntaxNode) -> Self {
    Self { syntax }
  }

  pub fn as_fields(&self) -> TogiNewExpressionFields {
    TogiNewExpressionFields {
      new_token: self.new_token(),
      callee: self.callee(),
      arguments: self.arguments(),
    }
  }

  pub fn new_token(&self) -> SyntaxResult<SyntaxToken> {
    support::required_token(&self.syntax, 0usize)
  }

  pub fn callee(&self) -> SyntaxResult<AnyTogiExpression> {
    support::required_node(&self.syntax, 1usize)
  }

  pub fn arguments(&self) -> SyntaxResult<TogiCallArguments> {
    support::required_node(&self.syntax, 2usize)
  }
}
impl Serialize for TogiNewExpression {
  fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
  where
    S: Serializer,
  {
    self.as_fields().serialize(serializer)
  }
}
#[derive(Serialize)]
pub struct TogiNewExpressionFields {
  pub new_token: SyntaxResult<SyntaxToken>,
  pub callee: SyntaxResult<AnyTogiExpression>,
  pub arguments: SyntaxResult<TogiCallArguments>,
}
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct TogiNumberLiteralExpression {
  pub(crate) syntax: SyntaxNode,
}
impl TogiNumberLiteralExpression {
  /// Create an AstNode from a SyntaxNode without checking its kind
  ///
  /// # Safety
  /// This function must be guarded with a call to [AstNode::can_cast]
  /// or a match on [SyntaxNode::kind]
  #[inline]
  pub const fn new_unchecked(syntax: SyntaxNode) -> Self {
    Self { syntax }
  }

  pub fn as_fields(&self) -> TogiNumberLiteralExpressionFields {
    TogiNumberLiteralExpressionFields {
      value_token: self.value_token(),
    }
  }

  pub fn value_token(&self) -> SyntaxResult<SyntaxToken> {
    support::required_token(&self.syntax, 0usize)
  }
}
impl Serialize for TogiNumberLiteralExpression {
  fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
  where
    S: Serializer,
  {
    self.as_fields().serialize(serializer)
  }
}
#[derive(Serialize)]
pub struct TogiNumberLiteralExpressionFields {
  pub value_token: SyntaxResult<SyntaxToken>,
}
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct TogiParameter {
  pub(crate) syntax: SyntaxNode,
}
impl TogiParameter {
  /// Create an AstNode from a SyntaxNode without checking its kind
  ///
  /// # Safety
  /// This function must be guarded with a call to [AstNode::can_cast]
  /// or a match on [SyntaxNode::kind]
  #[inline]
  pub const fn new_unchecked(syntax: SyntaxNode) -> Self {
    Self { syntax }
  }

  pub fn as_fields(&self) -> TogiParameterFields {
    TogiParameterFields {
      name: self.name(),
      type_annotation: self.type_annotation(),
    }
  }

  pub fn name(&self) -> SyntaxResult<TogiName> {
    support::required_node(&self.syntax, 0usize)
  }

  pub fn type_annotation(&self) -> Option<TogiTypeAnnotation> {
    support::node(&self.syntax, 1usize)
  }
}
impl Serialize for TogiParameter {
  fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
  where
    S: Serializer,
  {
    self.as_fields().serialize(serializer)
  }
}
#[derive(Serialize)]
pub struct TogiParameterFields {
  pub name: SyntaxResult<TogiName>,
  pub type_annotation: Option<TogiTypeAnnotation>,
}
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct TogiParameters {
  pub(crate) syntax: SyntaxNode,
}
impl TogiParameters {
  /// Create an AstNode from a SyntaxNode without checking its kind
  ///
  /// # Safety
  /// This function must be guarded with a call to [AstNode::can_cast]
  /// or a match on [SyntaxNode::kind]
  #[inline]
  pub const fn new_unchecked(syntax: SyntaxNode) -> Self {
    Self { syntax }
  }

  pub fn as_fields(&self) -> TogiParametersFields {
    TogiParametersFields {
      l_paren_token: self.l_paren_token(),
      items: self.items(),
      r_paren_token: self.r_paren_token(),
    }
  }

  pub fn l_paren_token(&self) -> SyntaxResult<SyntaxToken> {
    support::required_token(&self.syntax, 0usize)
  }

  pub fn items(&self) -> TogiParameterList {
    support::list(&self.syntax, 1usize)
  }

  pub fn r_paren_token(&self) -> SyntaxResult<SyntaxToken> {
    support::required_token(&self.syntax, 2usize)
  }
}
impl Serialize for TogiParameters {
  fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
  where
    S: Serializer,
  {
    self.as_fields().serialize(serializer)
  }
}
#[derive(Serialize)]
pub struct TogiParametersFields {
  pub l_paren_token: SyntaxResult<SyntaxToken>,
  pub items: TogiParameterList,
  pub r_paren_token: SyntaxResult<SyntaxToken>,
}
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct TogiParenthesizedExpression {
  pub(crate) syntax: SyntaxNode,
}
impl TogiParenthesizedExpression {
  /// Create an AstNode from a SyntaxNode without checking its kind
  ///
  /// # Safety
  /// This function must be guarded with a call to [AstNode::can_cast]
  /// or a match on [SyntaxNode::kind]
  #[inline]
  pub const fn new_unchecked(syntax: SyntaxNode) -> Self {
    Self { syntax }
  }

  pub fn as_fields(&self) -> TogiParenthesizedExpressionFields {
    TogiParenthesizedExpressionFields {
      l_paren_token: self.l_paren_token(),
      expression: self.expression(),
      r_paren_token: self.r_paren_token(),
    }
  }

  pub fn l_paren_token(&self) -> SyntaxResult<SyntaxToken> {
    support::required_token(&self.syntax, 0usize)
  }

  pub fn expression(&self) -> SyntaxResult<AnyTogiExpression> {
    support::required_node(&self.syntax, 1usize)
  }

  pub fn r_paren_token(&self) -> SyntaxResult<SyntaxToken> {
    support::required_token(&self.syntax, 2usize)
  }
}
impl Serialize for TogiParenthesizedExpression {
  fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
  where
    S: Serializer,
  {
    self.as_fields().serialize(serializer)
  }
}
#[derive(Serialize)]
pub struct TogiParenthesizedExpressionFields {
  pub l_paren_token: SyntaxResult<SyntaxToken>,
  pub expression: SyntaxResult<AnyTogiExpression>,
  pub r_paren_token: SyntaxResult<SyntaxToken>,
}
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct TogiPathExpression {
  pub(crate) syntax: SyntaxNode,
}
impl TogiPathExpression {
  /// Create an AstNode from a SyntaxNode without checking its kind
  ///
  /// # Safety
  /// This function must be guarded with a call to [AstNode::can_cast]
  /// or a match on [SyntaxNode::kind]
  #[inline]
  pub const fn new_unchecked(syntax: SyntaxNode) -> Self {
    Self { syntax }
  }

  pub fn as_fields(&self) -> TogiPathExpressionFields {
    TogiPathExpressionFields {
      segments: self.segments(),
      type_arguments: self.type_arguments(),
    }
  }

  pub fn segments(&self) -> TogiPathSegmentList {
    support::list(&self.syntax, 0usize)
  }

  pub fn type_arguments(&self) -> Option<TogiTurbofish> {
    support::node(&self.syntax, 1usize)
  }
}
impl Serialize for TogiPathExpression {
  fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
  where
    S: Serializer,
  {
    self.as_fields().serialize(serializer)
  }
}
#[derive(Serialize)]
pub struct TogiPathExpressionFields {
  pub segments: TogiPathSegmentList,
  pub type_arguments: Option<TogiTurbofish>,
}
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct TogiPipeExpression {
  pub(crate) syntax: SyntaxNode,
}
impl TogiPipeExpression {
  /// Create an AstNode from a SyntaxNode without checking its kind
  ///
  /// # Safety
  /// This function must be guarded with a call to [AstNode::can_cast]
  /// or a match on [SyntaxNode::kind]
  #[inline]
  pub const fn new_unchecked(syntax: SyntaxNode) -> Self {
    Self { syntax }
  }

  pub fn as_fields(&self) -> TogiPipeExpressionFields {
    TogiPipeExpressionFields {
      left: self.left(),
      pipe_gt_token: self.pipe_gt_token(),
      right: self.right(),
    }
  }

  pub fn left(&self) -> SyntaxResult<AnyTogiExpression> {
    support::required_node(&self.syntax, 0usize)
  }

  pub fn pipe_gt_token(&self) -> SyntaxResult<SyntaxToken> {
    support::required_token(&self.syntax, 1usize)
  }

  pub fn right(&self) -> SyntaxResult<AnyTogiExpression> {
    support::required_node(&self.syntax, 2usize)
  }
}
impl Serialize for TogiPipeExpression {
  fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
  where
    S: Serializer,
  {
    self.as_fields().serialize(serializer)
  }
}
#[derive(Serialize)]
pub struct TogiPipeExpressionFields {
  pub left: SyntaxResult<AnyTogiExpression>,
  pub pipe_gt_token: SyntaxResult<SyntaxToken>,
  pub right: SyntaxResult<AnyTogiExpression>,
}
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct TogiPropagateExpression {
  pub(crate) syntax: SyntaxNode,
}
impl TogiPropagateExpression {
  /// Create an AstNode from a SyntaxNode without checking its kind
  ///
  /// # Safety
  /// This function must be guarded with a call to [AstNode::can_cast]
  /// or a match on [SyntaxNode::kind]
  #[inline]
  pub const fn new_unchecked(syntax: SyntaxNode) -> Self {
    Self { syntax }
  }

  pub fn as_fields(&self) -> TogiPropagateExpressionFields {
    TogiPropagateExpressionFields {
      argument: self.argument(),
      question_token: self.question_token(),
    }
  }

  pub fn argument(&self) -> SyntaxResult<AnyTogiExpression> {
    support::required_node(&self.syntax, 0usize)
  }

  pub fn question_token(&self) -> SyntaxResult<SyntaxToken> {
    support::required_token(&self.syntax, 1usize)
  }
}
impl Serialize for TogiPropagateExpression {
  fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
  where
    S: Serializer,
  {
    self.as_fields().serialize(serializer)
  }
}
#[derive(Serialize)]
pub struct TogiPropagateExpressionFields {
  pub argument: SyntaxResult<AnyTogiExpression>,
  pub question_token: SyntaxResult<SyntaxToken>,
}
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct TogiRangeExpression {
  pub(crate) syntax: SyntaxNode,
}
impl TogiRangeExpression {
  /// Create an AstNode from a SyntaxNode without checking its kind
  ///
  /// # Safety
  /// This function must be guarded with a call to [AstNode::can_cast]
  /// or a match on [SyntaxNode::kind]
  #[inline]
  pub const fn new_unchecked(syntax: SyntaxNode) -> Self {
    Self { syntax }
  }

  pub fn as_fields(&self) -> TogiRangeExpressionFields {
    TogiRangeExpressionFields {
      start: self.start(),
      dot2_token: self.dot2_token(),
      end: self.end(),
    }
  }

  pub fn start(&self) -> SyntaxResult<AnyTogiExpression> {
    support::required_node(&self.syntax, 0usize)
  }

  pub fn dot2_token(&self) -> SyntaxResult<SyntaxToken> {
    support::required_token(&self.syntax, 1usize)
  }

  pub fn end(&self) -> SyntaxResult<AnyTogiExpression> {
    support::required_node(&self.syntax, 2usize)
  }
}
impl Serialize for TogiRangeExpression {
  fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
  where
    S: Serializer,
  {
    self.as_fields().serialize(serializer)
  }
}
#[derive(Serialize)]
pub struct TogiRangeExpressionFields {
  pub start: SyntaxResult<AnyTogiExpression>,
  pub dot2_token: SyntaxResult<SyntaxToken>,
  pub end: SyntaxResult<AnyTogiExpression>,
}
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct TogiRecordExpression {
  pub(crate) syntax: SyntaxNode,
}
impl TogiRecordExpression {
  /// Create an AstNode from a SyntaxNode without checking its kind
  ///
  /// # Safety
  /// This function must be guarded with a call to [AstNode::can_cast]
  /// or a match on [SyntaxNode::kind]
  #[inline]
  pub const fn new_unchecked(syntax: SyntaxNode) -> Self {
    Self { syntax }
  }

  pub fn as_fields(&self) -> TogiRecordExpressionFields {
    TogiRecordExpressionFields {
      l_curly_token: self.l_curly_token(),
      members: self.members(),
      r_curly_token: self.r_curly_token(),
    }
  }

  pub fn l_curly_token(&self) -> SyntaxResult<SyntaxToken> {
    support::required_token(&self.syntax, 0usize)
  }

  pub fn members(&self) -> TogiRecordMemberList {
    support::list(&self.syntax, 1usize)
  }

  pub fn r_curly_token(&self) -> SyntaxResult<SyntaxToken> {
    support::required_token(&self.syntax, 2usize)
  }
}
impl Serialize for TogiRecordExpression {
  fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
  where
    S: Serializer,
  {
    self.as_fields().serialize(serializer)
  }
}
#[derive(Serialize)]
pub struct TogiRecordExpressionFields {
  pub l_curly_token: SyntaxResult<SyntaxToken>,
  pub members: TogiRecordMemberList,
  pub r_curly_token: SyntaxResult<SyntaxToken>,
}
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct TogiRecordField {
  pub(crate) syntax: SyntaxNode,
}
impl TogiRecordField {
  /// Create an AstNode from a SyntaxNode without checking its kind
  ///
  /// # Safety
  /// This function must be guarded with a call to [AstNode::can_cast]
  /// or a match on [SyntaxNode::kind]
  #[inline]
  pub const fn new_unchecked(syntax: SyntaxNode) -> Self {
    Self { syntax }
  }

  pub fn as_fields(&self) -> TogiRecordFieldFields {
    TogiRecordFieldFields {
      key: self.key(),
      colon_token: self.colon_token(),
      value: self.value(),
    }
  }

  pub fn key(&self) -> SyntaxResult<AnyTogiRecordKey> {
    support::required_node(&self.syntax, 0usize)
  }

  pub fn colon_token(&self) -> SyntaxResult<SyntaxToken> {
    support::required_token(&self.syntax, 1usize)
  }

  pub fn value(&self) -> SyntaxResult<AnyTogiExpression> {
    support::required_node(&self.syntax, 2usize)
  }
}
impl Serialize for TogiRecordField {
  fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
  where
    S: Serializer,
  {
    self.as_fields().serialize(serializer)
  }
}
#[derive(Serialize)]
pub struct TogiRecordFieldFields {
  pub key: SyntaxResult<AnyTogiRecordKey>,
  pub colon_token: SyntaxResult<SyntaxToken>,
  pub value: SyntaxResult<AnyTogiExpression>,
}
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct TogiReferenceType {
  pub(crate) syntax: SyntaxNode,
}
impl TogiReferenceType {
  /// Create an AstNode from a SyntaxNode without checking its kind
  ///
  /// # Safety
  /// This function must be guarded with a call to [AstNode::can_cast]
  /// or a match on [SyntaxNode::kind]
  #[inline]
  pub const fn new_unchecked(syntax: SyntaxNode) -> Self {
    Self { syntax }
  }

  pub fn as_fields(&self) -> TogiReferenceTypeFields {
    TogiReferenceTypeFields {
      names: self.names(),
      type_arguments: self.type_arguments(),
    }
  }

  pub fn names(&self) -> TogiTypeNameList {
    support::list(&self.syntax, 0usize)
  }

  pub fn type_arguments(&self) -> Option<TogiTypeArguments> {
    support::node(&self.syntax, 1usize)
  }
}
impl Serialize for TogiReferenceType {
  fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
  where
    S: Serializer,
  {
    self.as_fields().serialize(serializer)
  }
}
#[derive(Serialize)]
pub struct TogiReferenceTypeFields {
  pub names: TogiTypeNameList,
  pub type_arguments: Option<TogiTypeArguments>,
}
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct TogiReturnStatement {
  pub(crate) syntax: SyntaxNode,
}
impl TogiReturnStatement {
  /// Create an AstNode from a SyntaxNode without checking its kind
  ///
  /// # Safety
  /// This function must be guarded with a call to [AstNode::can_cast]
  /// or a match on [SyntaxNode::kind]
  #[inline]
  pub const fn new_unchecked(syntax: SyntaxNode) -> Self {
    Self { syntax }
  }

  pub fn as_fields(&self) -> TogiReturnStatementFields {
    TogiReturnStatementFields {
      return_token: self.return_token(),
      value: self.value(),
    }
  }

  pub fn return_token(&self) -> SyntaxResult<SyntaxToken> {
    support::required_token(&self.syntax, 0usize)
  }

  pub fn value(&self) -> Option<AnyTogiExpression> {
    support::node(&self.syntax, 1usize)
  }
}
impl Serialize for TogiReturnStatement {
  fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
  where
    S: Serializer,
  {
    self.as_fields().serialize(serializer)
  }
}
#[derive(Serialize)]
pub struct TogiReturnStatementFields {
  pub return_token: SyntaxResult<SyntaxToken>,
  pub value: Option<AnyTogiExpression>,
}
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct TogiSelf {
  pub(crate) syntax: SyntaxNode,
}
impl TogiSelf {
  /// Create an AstNode from a SyntaxNode without checking its kind
  ///
  /// # Safety
  /// This function must be guarded with a call to [AstNode::can_cast]
  /// or a match on [SyntaxNode::kind]
  #[inline]
  pub const fn new_unchecked(syntax: SyntaxNode) -> Self {
    Self { syntax }
  }

  pub fn as_fields(&self) -> TogiSelfFields {
    TogiSelfFields {
      self_token: self.self_token(),
    }
  }

  pub fn self_token(&self) -> SyntaxResult<SyntaxToken> {
    support::required_token(&self.syntax, 0usize)
  }
}
impl Serialize for TogiSelf {
  fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
  where
    S: Serializer,
  {
    self.as_fields().serialize(serializer)
  }
}
#[derive(Serialize)]
pub struct TogiSelfFields {
  pub self_token: SyntaxResult<SyntaxToken>,
}
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct TogiShorthandRecordField {
  pub(crate) syntax: SyntaxNode,
}
impl TogiShorthandRecordField {
  /// Create an AstNode from a SyntaxNode without checking its kind
  ///
  /// # Safety
  /// This function must be guarded with a call to [AstNode::can_cast]
  /// or a match on [SyntaxNode::kind]
  #[inline]
  pub const fn new_unchecked(syntax: SyntaxNode) -> Self {
    Self { syntax }
  }

  pub fn as_fields(&self) -> TogiShorthandRecordFieldFields {
    TogiShorthandRecordFieldFields { name: self.name() }
  }

  pub fn name(&self) -> SyntaxResult<TogiName> {
    support::required_node(&self.syntax, 0usize)
  }
}
impl Serialize for TogiShorthandRecordField {
  fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
  where
    S: Serializer,
  {
    self.as_fields().serialize(serializer)
  }
}
#[derive(Serialize)]
pub struct TogiShorthandRecordFieldFields {
  pub name: SyntaxResult<TogiName>,
}
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct TogiStringLiteralExpression {
  pub(crate) syntax: SyntaxNode,
}
impl TogiStringLiteralExpression {
  /// Create an AstNode from a SyntaxNode without checking its kind
  ///
  /// # Safety
  /// This function must be guarded with a call to [AstNode::can_cast]
  /// or a match on [SyntaxNode::kind]
  #[inline]
  pub const fn new_unchecked(syntax: SyntaxNode) -> Self {
    Self { syntax }
  }

  pub fn as_fields(&self) -> TogiStringLiteralExpressionFields {
    TogiStringLiteralExpressionFields {
      value_token: self.value_token(),
    }
  }

  pub fn value_token(&self) -> SyntaxResult<SyntaxToken> {
    support::required_token(&self.syntax, 0usize)
  }
}
impl Serialize for TogiStringLiteralExpression {
  fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
  where
    S: Serializer,
  {
    self.as_fields().serialize(serializer)
  }
}
#[derive(Serialize)]
pub struct TogiStringLiteralExpressionFields {
  pub value_token: SyntaxResult<SyntaxToken>,
}
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct TogiTemplateElement {
  pub(crate) syntax: SyntaxNode,
}
impl TogiTemplateElement {
  /// Create an AstNode from a SyntaxNode without checking its kind
  ///
  /// # Safety
  /// This function must be guarded with a call to [AstNode::can_cast]
  /// or a match on [SyntaxNode::kind]
  #[inline]
  pub const fn new_unchecked(syntax: SyntaxNode) -> Self {
    Self { syntax }
  }

  pub fn as_fields(&self) -> TogiTemplateElementFields {
    TogiTemplateElementFields {
      expression: self.expression(),
      chunk: self.chunk(),
    }
  }

  pub fn expression(&self) -> SyntaxResult<AnyTogiExpression> {
    support::required_node(&self.syntax, 0usize)
  }

  pub fn chunk(&self) -> SyntaxResult<SyntaxToken> {
    support::required_token(&self.syntax, 1usize)
  }
}
impl Serialize for TogiTemplateElement {
  fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
  where
    S: Serializer,
  {
    self.as_fields().serialize(serializer)
  }
}
#[derive(Serialize)]
pub struct TogiTemplateElementFields {
  pub expression: SyntaxResult<AnyTogiExpression>,
  pub chunk: SyntaxResult<SyntaxToken>,
}
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct TogiTemplateExpression {
  pub(crate) syntax: SyntaxNode,
}
impl TogiTemplateExpression {
  /// Create an AstNode from a SyntaxNode without checking its kind
  ///
  /// # Safety
  /// This function must be guarded with a call to [AstNode::can_cast]
  /// or a match on [SyntaxNode::kind]
  #[inline]
  pub const fn new_unchecked(syntax: SyntaxNode) -> Self {
    Self { syntax }
  }

  pub fn as_fields(&self) -> TogiTemplateExpressionFields {
    TogiTemplateExpressionFields {
      head_token: self.head_token(),
      elements: self.elements(),
    }
  }

  pub fn head_token(&self) -> SyntaxResult<SyntaxToken> {
    support::required_token(&self.syntax, 0usize)
  }

  pub fn elements(&self) -> TogiTemplateElementList {
    support::list(&self.syntax, 1usize)
  }
}
impl Serialize for TogiTemplateExpression {
  fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
  where
    S: Serializer,
  {
    self.as_fields().serialize(serializer)
  }
}
#[derive(Serialize)]
pub struct TogiTemplateExpressionFields {
  pub head_token: SyntaxResult<SyntaxToken>,
  pub elements: TogiTemplateElementList,
}
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct TogiTryExpression {
  pub(crate) syntax: SyntaxNode,
}
impl TogiTryExpression {
  /// Create an AstNode from a SyntaxNode without checking its kind
  ///
  /// # Safety
  /// This function must be guarded with a call to [AstNode::can_cast]
  /// or a match on [SyntaxNode::kind]
  #[inline]
  pub const fn new_unchecked(syntax: SyntaxNode) -> Self {
    Self { syntax }
  }

  pub fn as_fields(&self) -> TogiTryExpressionFields {
    TogiTryExpressionFields {
      argument: self.argument(),
      dot_token: self.dot_token(),
      try_token: self.try_token(),
    }
  }

  pub fn argument(&self) -> SyntaxResult<AnyTogiExpression> {
    support::required_node(&self.syntax, 0usize)
  }

  pub fn dot_token(&self) -> SyntaxResult<SyntaxToken> {
    support::required_token(&self.syntax, 1usize)
  }

  pub fn try_token(&self) -> SyntaxResult<SyntaxToken> {
    support::required_token(&self.syntax, 2usize)
  }
}
impl Serialize for TogiTryExpression {
  fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
  where
    S: Serializer,
  {
    self.as_fields().serialize(serializer)
  }
}
#[derive(Serialize)]
pub struct TogiTryExpressionFields {
  pub argument: SyntaxResult<AnyTogiExpression>,
  pub dot_token: SyntaxResult<SyntaxToken>,
  pub try_token: SyntaxResult<SyntaxToken>,
}
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct TogiTupleExpression {
  pub(crate) syntax: SyntaxNode,
}
impl TogiTupleExpression {
  /// Create an AstNode from a SyntaxNode without checking its kind
  ///
  /// # Safety
  /// This function must be guarded with a call to [AstNode::can_cast]
  /// or a match on [SyntaxNode::kind]
  #[inline]
  pub const fn new_unchecked(syntax: SyntaxNode) -> Self {
    Self { syntax }
  }

  pub fn as_fields(&self) -> TogiTupleExpressionFields {
    TogiTupleExpressionFields {
      l_paren_token: self.l_paren_token(),
      elements: self.elements(),
      r_paren_token: self.r_paren_token(),
    }
  }

  pub fn l_paren_token(&self) -> SyntaxResult<SyntaxToken> {
    support::required_token(&self.syntax, 0usize)
  }

  pub fn elements(&self) -> TogiTupleElementList {
    support::list(&self.syntax, 1usize)
  }

  pub fn r_paren_token(&self) -> SyntaxResult<SyntaxToken> {
    support::required_token(&self.syntax, 2usize)
  }
}
impl Serialize for TogiTupleExpression {
  fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
  where
    S: Serializer,
  {
    self.as_fields().serialize(serializer)
  }
}
#[derive(Serialize)]
pub struct TogiTupleExpressionFields {
  pub l_paren_token: SyntaxResult<SyntaxToken>,
  pub elements: TogiTupleElementList,
  pub r_paren_token: SyntaxResult<SyntaxToken>,
}
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct TogiTuplePattern {
  pub(crate) syntax: SyntaxNode,
}
impl TogiTuplePattern {
  /// Create an AstNode from a SyntaxNode without checking its kind
  ///
  /// # Safety
  /// This function must be guarded with a call to [AstNode::can_cast]
  /// or a match on [SyntaxNode::kind]
  #[inline]
  pub const fn new_unchecked(syntax: SyntaxNode) -> Self {
    Self { syntax }
  }

  pub fn as_fields(&self) -> TogiTuplePatternFields {
    TogiTuplePatternFields {
      l_paren_token: self.l_paren_token(),
      elements: self.elements(),
      r_paren_token: self.r_paren_token(),
    }
  }

  pub fn l_paren_token(&self) -> SyntaxResult<SyntaxToken> {
    support::required_token(&self.syntax, 0usize)
  }

  pub fn elements(&self) -> TogiPatternList {
    support::list(&self.syntax, 1usize)
  }

  pub fn r_paren_token(&self) -> SyntaxResult<SyntaxToken> {
    support::required_token(&self.syntax, 2usize)
  }
}
impl Serialize for TogiTuplePattern {
  fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
  where
    S: Serializer,
  {
    self.as_fields().serialize(serializer)
  }
}
#[derive(Serialize)]
pub struct TogiTuplePatternFields {
  pub l_paren_token: SyntaxResult<SyntaxToken>,
  pub elements: TogiPatternList,
  pub r_paren_token: SyntaxResult<SyntaxToken>,
}
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct TogiTurbofish {
  pub(crate) syntax: SyntaxNode,
}
impl TogiTurbofish {
  /// Create an AstNode from a SyntaxNode without checking its kind
  ///
  /// # Safety
  /// This function must be guarded with a call to [AstNode::can_cast]
  /// or a match on [SyntaxNode::kind]
  #[inline]
  pub const fn new_unchecked(syntax: SyntaxNode) -> Self {
    Self { syntax }
  }

  pub fn as_fields(&self) -> TogiTurbofishFields {
    TogiTurbofishFields {
      colon2_token: self.colon2_token(),
      arguments: self.arguments(),
    }
  }

  pub fn colon2_token(&self) -> SyntaxResult<SyntaxToken> {
    support::required_token(&self.syntax, 0usize)
  }

  pub fn arguments(&self) -> SyntaxResult<TogiTypeArguments> {
    support::required_node(&self.syntax, 1usize)
  }
}
impl Serialize for TogiTurbofish {
  fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
  where
    S: Serializer,
  {
    self.as_fields().serialize(serializer)
  }
}
#[derive(Serialize)]
pub struct TogiTurbofishFields {
  pub colon2_token: SyntaxResult<SyntaxToken>,
  pub arguments: SyntaxResult<TogiTypeArguments>,
}
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct TogiTypeAnnotation {
  pub(crate) syntax: SyntaxNode,
}
impl TogiTypeAnnotation {
  /// Create an AstNode from a SyntaxNode without checking its kind
  ///
  /// # Safety
  /// This function must be guarded with a call to [AstNode::can_cast]
  /// or a match on [SyntaxNode::kind]
  #[inline]
  pub const fn new_unchecked(syntax: SyntaxNode) -> Self {
    Self { syntax }
  }

  pub fn as_fields(&self) -> TogiTypeAnnotationFields {
    TogiTypeAnnotationFields {
      colon_token: self.colon_token(),
      ty: self.ty(),
    }
  }

  pub fn colon_token(&self) -> SyntaxResult<SyntaxToken> {
    support::required_token(&self.syntax, 0usize)
  }

  pub fn ty(&self) -> SyntaxResult<AnyTogiType> {
    support::required_node(&self.syntax, 1usize)
  }
}
impl Serialize for TogiTypeAnnotation {
  fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
  where
    S: Serializer,
  {
    self.as_fields().serialize(serializer)
  }
}
#[derive(Serialize)]
pub struct TogiTypeAnnotationFields {
  pub colon_token: SyntaxResult<SyntaxToken>,
  pub ty: SyntaxResult<AnyTogiType>,
}
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct TogiTypeArguments {
  pub(crate) syntax: SyntaxNode,
}
impl TogiTypeArguments {
  /// Create an AstNode from a SyntaxNode without checking its kind
  ///
  /// # Safety
  /// This function must be guarded with a call to [AstNode::can_cast]
  /// or a match on [SyntaxNode::kind]
  #[inline]
  pub const fn new_unchecked(syntax: SyntaxNode) -> Self {
    Self { syntax }
  }

  pub fn as_fields(&self) -> TogiTypeArgumentsFields {
    TogiTypeArgumentsFields {
      l_angle_token: self.l_angle_token(),
      items: self.items(),
      r_angle_token: self.r_angle_token(),
    }
  }

  pub fn l_angle_token(&self) -> SyntaxResult<SyntaxToken> {
    support::required_token(&self.syntax, 0usize)
  }

  pub fn items(&self) -> TogiTypeArgumentList {
    support::list(&self.syntax, 1usize)
  }

  pub fn r_angle_token(&self) -> SyntaxResult<SyntaxToken> {
    support::required_token(&self.syntax, 2usize)
  }
}
impl Serialize for TogiTypeArguments {
  fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
  where
    S: Serializer,
  {
    self.as_fields().serialize(serializer)
  }
}
#[derive(Serialize)]
pub struct TogiTypeArgumentsFields {
  pub l_angle_token: SyntaxResult<SyntaxToken>,
  pub items: TogiTypeArgumentList,
  pub r_angle_token: SyntaxResult<SyntaxToken>,
}
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct TogiUnaryExpression {
  pub(crate) syntax: SyntaxNode,
}
impl TogiUnaryExpression {
  /// Create an AstNode from a SyntaxNode without checking its kind
  ///
  /// # Safety
  /// This function must be guarded with a call to [AstNode::can_cast]
  /// or a match on [SyntaxNode::kind]
  #[inline]
  pub const fn new_unchecked(syntax: SyntaxNode) -> Self {
    Self { syntax }
  }

  pub fn as_fields(&self) -> TogiUnaryExpressionFields {
    TogiUnaryExpressionFields {
      operator: self.operator(),
      argument: self.argument(),
    }
  }

  pub fn operator(&self) -> SyntaxResult<SyntaxToken> {
    support::required_token(&self.syntax, 0usize)
  }

  pub fn argument(&self) -> SyntaxResult<AnyTogiExpression> {
    support::required_node(&self.syntax, 1usize)
  }
}
impl Serialize for TogiUnaryExpression {
  fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
  where
    S: Serializer,
  {
    self.as_fields().serialize(serializer)
  }
}
#[derive(Serialize)]
pub struct TogiUnaryExpressionFields {
  pub operator: SyntaxResult<SyntaxToken>,
  pub argument: SyntaxResult<AnyTogiExpression>,
}
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct TogiVariantPattern {
  pub(crate) syntax: SyntaxNode,
}
impl TogiVariantPattern {
  /// Create an AstNode from a SyntaxNode without checking its kind
  ///
  /// # Safety
  /// This function must be guarded with a call to [AstNode::can_cast]
  /// or a match on [SyntaxNode::kind]
  #[inline]
  pub const fn new_unchecked(syntax: SyntaxNode) -> Self {
    Self { syntax }
  }

  pub fn as_fields(&self) -> TogiVariantPatternFields {
    TogiVariantPatternFields {
      segments: self.segments(),
      arguments: self.arguments(),
    }
  }

  pub fn segments(&self) -> TogiPathSegmentList {
    support::list(&self.syntax, 0usize)
  }

  pub fn arguments(&self) -> Option<TogiVariantPatternArguments> {
    support::node(&self.syntax, 1usize)
  }
}
impl Serialize for TogiVariantPattern {
  fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
  where
    S: Serializer,
  {
    self.as_fields().serialize(serializer)
  }
}
#[derive(Serialize)]
pub struct TogiVariantPatternFields {
  pub segments: TogiPathSegmentList,
  pub arguments: Option<TogiVariantPatternArguments>,
}
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct TogiVariantPatternArguments {
  pub(crate) syntax: SyntaxNode,
}
impl TogiVariantPatternArguments {
  /// Create an AstNode from a SyntaxNode without checking its kind
  ///
  /// # Safety
  /// This function must be guarded with a call to [AstNode::can_cast]
  /// or a match on [SyntaxNode::kind]
  #[inline]
  pub const fn new_unchecked(syntax: SyntaxNode) -> Self {
    Self { syntax }
  }

  pub fn as_fields(&self) -> TogiVariantPatternArgumentsFields {
    TogiVariantPatternArgumentsFields {
      l_paren_token: self.l_paren_token(),
      fields: self.fields(),
      r_paren_token: self.r_paren_token(),
    }
  }

  pub fn l_paren_token(&self) -> SyntaxResult<SyntaxToken> {
    support::required_token(&self.syntax, 0usize)
  }

  pub fn fields(&self) -> TogiPatternList {
    support::list(&self.syntax, 1usize)
  }

  pub fn r_paren_token(&self) -> SyntaxResult<SyntaxToken> {
    support::required_token(&self.syntax, 2usize)
  }
}
impl Serialize for TogiVariantPatternArguments {
  fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
  where
    S: Serializer,
  {
    self.as_fields().serialize(serializer)
  }
}
#[derive(Serialize)]
pub struct TogiVariantPatternArgumentsFields {
  pub l_paren_token: SyntaxResult<SyntaxToken>,
  pub fields: TogiPatternList,
  pub r_paren_token: SyntaxResult<SyntaxToken>,
}
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct TogiWildcardPattern {
  pub(crate) syntax: SyntaxNode,
}
impl TogiWildcardPattern {
  /// Create an AstNode from a SyntaxNode without checking its kind
  ///
  /// # Safety
  /// This function must be guarded with a call to [AstNode::can_cast]
  /// or a match on [SyntaxNode::kind]
  #[inline]
  pub const fn new_unchecked(syntax: SyntaxNode) -> Self {
    Self { syntax }
  }

  pub fn as_fields(&self) -> TogiWildcardPatternFields {
    TogiWildcardPatternFields {
      value_token: self.value_token(),
    }
  }

  pub fn value_token(&self) -> SyntaxResult<SyntaxToken> {
    support::required_token(&self.syntax, 0usize)
  }
}
impl Serialize for TogiWildcardPattern {
  fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
  where
    S: Serializer,
  {
    self.as_fields().serialize(serializer)
  }
}
#[derive(Serialize)]
pub struct TogiWildcardPatternFields {
  pub value_token: SyntaxResult<SyntaxToken>,
}
#[derive(Clone, PartialEq, Eq, Hash, Serialize)]
pub enum AnyTogiArgument {
  AnyTogiExpression(AnyTogiExpression),
  TogiNamedArgument(TogiNamedArgument),
}
impl AnyTogiArgument {
  pub fn as_any_togi_expression(&self) -> Option<&AnyTogiExpression> {
    match &self {
      AnyTogiArgument::AnyTogiExpression(item) => Some(item),
      _ => None,
    }
  }

  pub fn as_togi_named_argument(&self) -> Option<&TogiNamedArgument> {
    match &self {
      AnyTogiArgument::TogiNamedArgument(item) => Some(item),
      _ => None,
    }
  }
}
#[derive(Clone, PartialEq, Eq, Hash, Serialize)]
pub enum AnyTogiElseBody {
  TogiBlockExpression(TogiBlockExpression),
  TogiIfExpression(TogiIfExpression),
}
impl AnyTogiElseBody {
  pub fn as_togi_block_expression(&self) -> Option<&TogiBlockExpression> {
    match &self {
      AnyTogiElseBody::TogiBlockExpression(item) => Some(item),
      _ => None,
    }
  }

  pub fn as_togi_if_expression(&self) -> Option<&TogiIfExpression> {
    match &self {
      AnyTogiElseBody::TogiIfExpression(item) => Some(item),
      _ => None,
    }
  }
}
#[derive(Clone, PartialEq, Eq, Hash, Serialize)]
pub enum AnyTogiExpression {
  TogiArrayExpression(TogiArrayExpression),
  TogiAwaitExpression(TogiAwaitExpression),
  TogiBinaryExpression(TogiBinaryExpression),
  TogiBogusExpression(TogiBogusExpression),
  TogiBooleanLiteralExpression(TogiBooleanLiteralExpression),
  TogiCallExpression(TogiCallExpression),
  TogiClosureExpression(TogiClosureExpression),
  TogiIfExpression(TogiIfExpression),
  TogiIndexExpression(TogiIndexExpression),
  TogiJsxElementExpression(TogiJsxElementExpression),
  TogiJsxFragmentExpression(TogiJsxFragmentExpression),
  TogiJsxSelfClosingElementExpression(TogiJsxSelfClosingElementExpression),
  TogiMemberExpression(TogiMemberExpression),
  TogiNewExpression(TogiNewExpression),
  TogiNumberLiteralExpression(TogiNumberLiteralExpression),
  TogiParenthesizedExpression(TogiParenthesizedExpression),
  TogiPathExpression(TogiPathExpression),
  TogiPipeExpression(TogiPipeExpression),
  TogiPropagateExpression(TogiPropagateExpression),
  TogiRangeExpression(TogiRangeExpression),
  TogiRecordExpression(TogiRecordExpression),
  TogiStringLiteralExpression(TogiStringLiteralExpression),
  TogiTemplateExpression(TogiTemplateExpression),
  TogiTryExpression(TogiTryExpression),
  TogiTupleExpression(TogiTupleExpression),
  TogiUnaryExpression(TogiUnaryExpression),
}
impl AnyTogiExpression {
  pub fn as_togi_array_expression(&self) -> Option<&TogiArrayExpression> {
    match &self {
      AnyTogiExpression::TogiArrayExpression(item) => Some(item),
      _ => None,
    }
  }

  pub fn as_togi_await_expression(&self) -> Option<&TogiAwaitExpression> {
    match &self {
      AnyTogiExpression::TogiAwaitExpression(item) => Some(item),
      _ => None,
    }
  }

  pub fn as_togi_binary_expression(&self) -> Option<&TogiBinaryExpression> {
    match &self {
      AnyTogiExpression::TogiBinaryExpression(item) => Some(item),
      _ => None,
    }
  }

  pub fn as_togi_bogus_expression(&self) -> Option<&TogiBogusExpression> {
    match &self {
      AnyTogiExpression::TogiBogusExpression(item) => Some(item),
      _ => None,
    }
  }

  pub fn as_togi_boolean_literal_expression(&self) -> Option<&TogiBooleanLiteralExpression> {
    match &self {
      AnyTogiExpression::TogiBooleanLiteralExpression(item) => Some(item),
      _ => None,
    }
  }

  pub fn as_togi_call_expression(&self) -> Option<&TogiCallExpression> {
    match &self {
      AnyTogiExpression::TogiCallExpression(item) => Some(item),
      _ => None,
    }
  }

  pub fn as_togi_closure_expression(&self) -> Option<&TogiClosureExpression> {
    match &self {
      AnyTogiExpression::TogiClosureExpression(item) => Some(item),
      _ => None,
    }
  }

  pub fn as_togi_if_expression(&self) -> Option<&TogiIfExpression> {
    match &self {
      AnyTogiExpression::TogiIfExpression(item) => Some(item),
      _ => None,
    }
  }

  pub fn as_togi_index_expression(&self) -> Option<&TogiIndexExpression> {
    match &self {
      AnyTogiExpression::TogiIndexExpression(item) => Some(item),
      _ => None,
    }
  }

  pub fn as_togi_jsx_element_expression(&self) -> Option<&TogiJsxElementExpression> {
    match &self {
      AnyTogiExpression::TogiJsxElementExpression(item) => Some(item),
      _ => None,
    }
  }

  pub fn as_togi_jsx_fragment_expression(&self) -> Option<&TogiJsxFragmentExpression> {
    match &self {
      AnyTogiExpression::TogiJsxFragmentExpression(item) => Some(item),
      _ => None,
    }
  }

  pub fn as_togi_jsx_self_closing_element_expression(
    &self,
  ) -> Option<&TogiJsxSelfClosingElementExpression> {
    match &self {
      AnyTogiExpression::TogiJsxSelfClosingElementExpression(item) => Some(item),
      _ => None,
    }
  }

  pub fn as_togi_member_expression(&self) -> Option<&TogiMemberExpression> {
    match &self {
      AnyTogiExpression::TogiMemberExpression(item) => Some(item),
      _ => None,
    }
  }

  pub fn as_togi_new_expression(&self) -> Option<&TogiNewExpression> {
    match &self {
      AnyTogiExpression::TogiNewExpression(item) => Some(item),
      _ => None,
    }
  }

  pub fn as_togi_number_literal_expression(&self) -> Option<&TogiNumberLiteralExpression> {
    match &self {
      AnyTogiExpression::TogiNumberLiteralExpression(item) => Some(item),
      _ => None,
    }
  }

  pub fn as_togi_parenthesized_expression(&self) -> Option<&TogiParenthesizedExpression> {
    match &self {
      AnyTogiExpression::TogiParenthesizedExpression(item) => Some(item),
      _ => None,
    }
  }

  pub fn as_togi_path_expression(&self) -> Option<&TogiPathExpression> {
    match &self {
      AnyTogiExpression::TogiPathExpression(item) => Some(item),
      _ => None,
    }
  }

  pub fn as_togi_pipe_expression(&self) -> Option<&TogiPipeExpression> {
    match &self {
      AnyTogiExpression::TogiPipeExpression(item) => Some(item),
      _ => None,
    }
  }

  pub fn as_togi_propagate_expression(&self) -> Option<&TogiPropagateExpression> {
    match &self {
      AnyTogiExpression::TogiPropagateExpression(item) => Some(item),
      _ => None,
    }
  }

  pub fn as_togi_range_expression(&self) -> Option<&TogiRangeExpression> {
    match &self {
      AnyTogiExpression::TogiRangeExpression(item) => Some(item),
      _ => None,
    }
  }

  pub fn as_togi_record_expression(&self) -> Option<&TogiRecordExpression> {
    match &self {
      AnyTogiExpression::TogiRecordExpression(item) => Some(item),
      _ => None,
    }
  }

  pub fn as_togi_string_literal_expression(&self) -> Option<&TogiStringLiteralExpression> {
    match &self {
      AnyTogiExpression::TogiStringLiteralExpression(item) => Some(item),
      _ => None,
    }
  }

  pub fn as_togi_template_expression(&self) -> Option<&TogiTemplateExpression> {
    match &self {
      AnyTogiExpression::TogiTemplateExpression(item) => Some(item),
      _ => None,
    }
  }

  pub fn as_togi_try_expression(&self) -> Option<&TogiTryExpression> {
    match &self {
      AnyTogiExpression::TogiTryExpression(item) => Some(item),
      _ => None,
    }
  }

  pub fn as_togi_tuple_expression(&self) -> Option<&TogiTupleExpression> {
    match &self {
      AnyTogiExpression::TogiTupleExpression(item) => Some(item),
      _ => None,
    }
  }

  pub fn as_togi_unary_expression(&self) -> Option<&TogiUnaryExpression> {
    match &self {
      AnyTogiExpression::TogiUnaryExpression(item) => Some(item),
      _ => None,
    }
  }
}
#[derive(Clone, PartialEq, Eq, Hash, Serialize)]
pub enum AnyTogiFunctionBody {
  TogiBlockExpression(TogiBlockExpression),
  TogiExpressionBody(TogiExpressionBody),
}
impl AnyTogiFunctionBody {
  pub fn as_togi_block_expression(&self) -> Option<&TogiBlockExpression> {
    match &self {
      AnyTogiFunctionBody::TogiBlockExpression(item) => Some(item),
      _ => None,
    }
  }

  pub fn as_togi_expression_body(&self) -> Option<&TogiExpressionBody> {
    match &self {
      AnyTogiFunctionBody::TogiExpressionBody(item) => Some(item),
      _ => None,
    }
  }
}
#[derive(Clone, PartialEq, Eq, Hash, Serialize)]
pub enum AnyTogiIfCondition {
  TogiExpressionCondition(TogiExpressionCondition),
  TogiLetCondition(TogiLetCondition),
}
impl AnyTogiIfCondition {
  pub fn as_togi_expression_condition(&self) -> Option<&TogiExpressionCondition> {
    match &self {
      AnyTogiIfCondition::TogiExpressionCondition(item) => Some(item),
      _ => None,
    }
  }

  pub fn as_togi_let_condition(&self) -> Option<&TogiLetCondition> {
    match &self {
      AnyTogiIfCondition::TogiLetCondition(item) => Some(item),
      _ => None,
    }
  }
}
#[derive(Clone, PartialEq, Eq, Hash, Serialize)]
pub enum AnyTogiItem {
  TogiBogusItem(TogiBogusItem),
  TogiFnDeclaration(TogiFnDeclaration),
}
impl AnyTogiItem {
  pub fn as_togi_bogus_item(&self) -> Option<&TogiBogusItem> {
    match &self {
      AnyTogiItem::TogiBogusItem(item) => Some(item),
      _ => None,
    }
  }

  pub fn as_togi_fn_declaration(&self) -> Option<&TogiFnDeclaration> {
    match &self {
      AnyTogiItem::TogiFnDeclaration(item) => Some(item),
      _ => None,
    }
  }
}
#[derive(Clone, PartialEq, Eq, Hash, Serialize)]
pub enum AnyTogiJsxAttribute {
  TogiJsxAttribute(TogiJsxAttribute),
  TogiJsxSpreadAttribute(TogiJsxSpreadAttribute),
}
impl AnyTogiJsxAttribute {
  pub fn as_togi_jsx_attribute(&self) -> Option<&TogiJsxAttribute> {
    match &self {
      AnyTogiJsxAttribute::TogiJsxAttribute(item) => Some(item),
      _ => None,
    }
  }

  pub fn as_togi_jsx_spread_attribute(&self) -> Option<&TogiJsxSpreadAttribute> {
    match &self {
      AnyTogiJsxAttribute::TogiJsxSpreadAttribute(item) => Some(item),
      _ => None,
    }
  }
}
#[derive(Clone, PartialEq, Eq, Hash, Serialize)]
pub enum AnyTogiJsxAttributeValue {
  TogiJsxElementExpression(TogiJsxElementExpression),
  TogiJsxExpressionAttributeValue(TogiJsxExpressionAttributeValue),
  TogiJsxFragmentExpression(TogiJsxFragmentExpression),
  TogiJsxSelfClosingElementExpression(TogiJsxSelfClosingElementExpression),
  TogiJsxString(TogiJsxString),
  TogiStringLiteralExpression(TogiStringLiteralExpression),
  TogiTemplateExpression(TogiTemplateExpression),
}
impl AnyTogiJsxAttributeValue {
  pub fn as_togi_jsx_element_expression(&self) -> Option<&TogiJsxElementExpression> {
    match &self {
      AnyTogiJsxAttributeValue::TogiJsxElementExpression(item) => Some(item),
      _ => None,
    }
  }

  pub fn as_togi_jsx_expression_attribute_value(&self) -> Option<&TogiJsxExpressionAttributeValue> {
    match &self {
      AnyTogiJsxAttributeValue::TogiJsxExpressionAttributeValue(item) => Some(item),
      _ => None,
    }
  }

  pub fn as_togi_jsx_fragment_expression(&self) -> Option<&TogiJsxFragmentExpression> {
    match &self {
      AnyTogiJsxAttributeValue::TogiJsxFragmentExpression(item) => Some(item),
      _ => None,
    }
  }

  pub fn as_togi_jsx_self_closing_element_expression(
    &self,
  ) -> Option<&TogiJsxSelfClosingElementExpression> {
    match &self {
      AnyTogiJsxAttributeValue::TogiJsxSelfClosingElementExpression(item) => Some(item),
      _ => None,
    }
  }

  pub fn as_togi_jsx_string(&self) -> Option<&TogiJsxString> {
    match &self {
      AnyTogiJsxAttributeValue::TogiJsxString(item) => Some(item),
      _ => None,
    }
  }

  pub fn as_togi_string_literal_expression(&self) -> Option<&TogiStringLiteralExpression> {
    match &self {
      AnyTogiJsxAttributeValue::TogiStringLiteralExpression(item) => Some(item),
      _ => None,
    }
  }

  pub fn as_togi_template_expression(&self) -> Option<&TogiTemplateExpression> {
    match &self {
      AnyTogiJsxAttributeValue::TogiTemplateExpression(item) => Some(item),
      _ => None,
    }
  }
}
#[derive(Clone, PartialEq, Eq, Hash, Serialize)]
pub enum AnyTogiJsxChild {
  TogiJsxElementExpression(TogiJsxElementExpression),
  TogiJsxExpressionChild(TogiJsxExpressionChild),
  TogiJsxFragmentExpression(TogiJsxFragmentExpression),
  TogiJsxSelfClosingElementExpression(TogiJsxSelfClosingElementExpression),
  TogiJsxText(TogiJsxText),
}
impl AnyTogiJsxChild {
  pub fn as_togi_jsx_element_expression(&self) -> Option<&TogiJsxElementExpression> {
    match &self {
      AnyTogiJsxChild::TogiJsxElementExpression(item) => Some(item),
      _ => None,
    }
  }

  pub fn as_togi_jsx_expression_child(&self) -> Option<&TogiJsxExpressionChild> {
    match &self {
      AnyTogiJsxChild::TogiJsxExpressionChild(item) => Some(item),
      _ => None,
    }
  }

  pub fn as_togi_jsx_fragment_expression(&self) -> Option<&TogiJsxFragmentExpression> {
    match &self {
      AnyTogiJsxChild::TogiJsxFragmentExpression(item) => Some(item),
      _ => None,
    }
  }

  pub fn as_togi_jsx_self_closing_element_expression(
    &self,
  ) -> Option<&TogiJsxSelfClosingElementExpression> {
    match &self {
      AnyTogiJsxChild::TogiJsxSelfClosingElementExpression(item) => Some(item),
      _ => None,
    }
  }

  pub fn as_togi_jsx_text(&self) -> Option<&TogiJsxText> {
    match &self {
      AnyTogiJsxChild::TogiJsxText(item) => Some(item),
      _ => None,
    }
  }
}
#[derive(Clone, PartialEq, Eq, Hash, Serialize)]
pub enum AnyTogiJsxTagName {
  TogiJsxMemberName(TogiJsxMemberName),
  TogiJsxName(TogiJsxName),
  TogiJsxNamespaceName(TogiJsxNamespaceName),
}
impl AnyTogiJsxTagName {
  pub fn as_togi_jsx_member_name(&self) -> Option<&TogiJsxMemberName> {
    match &self {
      AnyTogiJsxTagName::TogiJsxMemberName(item) => Some(item),
      _ => None,
    }
  }

  pub fn as_togi_jsx_name(&self) -> Option<&TogiJsxName> {
    match &self {
      AnyTogiJsxTagName::TogiJsxName(item) => Some(item),
      _ => None,
    }
  }

  pub fn as_togi_jsx_namespace_name(&self) -> Option<&TogiJsxNamespaceName> {
    match &self {
      AnyTogiJsxTagName::TogiJsxNamespaceName(item) => Some(item),
      _ => None,
    }
  }
}
#[derive(Clone, PartialEq, Eq, Hash, Serialize)]
pub enum AnyTogiPathSegment {
  TogiName(TogiName),
  TogiSelf(TogiSelf),
}
impl AnyTogiPathSegment {
  pub fn as_togi_name(&self) -> Option<&TogiName> {
    match &self {
      AnyTogiPathSegment::TogiName(item) => Some(item),
      _ => None,
    }
  }

  pub fn as_togi_self(&self) -> Option<&TogiSelf> {
    match &self {
      AnyTogiPathSegment::TogiSelf(item) => Some(item),
      _ => None,
    }
  }
}
#[derive(Clone, PartialEq, Eq, Hash, Serialize)]
pub enum AnyTogiPattern {
  TogiBogusPattern(TogiBogusPattern),
  TogiIdentifierPattern(TogiIdentifierPattern),
  TogiTuplePattern(TogiTuplePattern),
  TogiVariantPattern(TogiVariantPattern),
  TogiWildcardPattern(TogiWildcardPattern),
}
impl AnyTogiPattern {
  pub fn as_togi_bogus_pattern(&self) -> Option<&TogiBogusPattern> {
    match &self {
      AnyTogiPattern::TogiBogusPattern(item) => Some(item),
      _ => None,
    }
  }

  pub fn as_togi_identifier_pattern(&self) -> Option<&TogiIdentifierPattern> {
    match &self {
      AnyTogiPattern::TogiIdentifierPattern(item) => Some(item),
      _ => None,
    }
  }

  pub fn as_togi_tuple_pattern(&self) -> Option<&TogiTuplePattern> {
    match &self {
      AnyTogiPattern::TogiTuplePattern(item) => Some(item),
      _ => None,
    }
  }

  pub fn as_togi_variant_pattern(&self) -> Option<&TogiVariantPattern> {
    match &self {
      AnyTogiPattern::TogiVariantPattern(item) => Some(item),
      _ => None,
    }
  }

  pub fn as_togi_wildcard_pattern(&self) -> Option<&TogiWildcardPattern> {
    match &self {
      AnyTogiPattern::TogiWildcardPattern(item) => Some(item),
      _ => None,
    }
  }
}
#[derive(Clone, PartialEq, Eq, Hash, Serialize)]
pub enum AnyTogiRecordKey {
  TogiName(TogiName),
  TogiStringLiteralExpression(TogiStringLiteralExpression),
}
impl AnyTogiRecordKey {
  pub fn as_togi_name(&self) -> Option<&TogiName> {
    match &self {
      AnyTogiRecordKey::TogiName(item) => Some(item),
      _ => None,
    }
  }

  pub fn as_togi_string_literal_expression(&self) -> Option<&TogiStringLiteralExpression> {
    match &self {
      AnyTogiRecordKey::TogiStringLiteralExpression(item) => Some(item),
      _ => None,
    }
  }
}
#[derive(Clone, PartialEq, Eq, Hash, Serialize)]
pub enum AnyTogiRecordMember {
  TogiRecordField(TogiRecordField),
  TogiShorthandRecordField(TogiShorthandRecordField),
}
impl AnyTogiRecordMember {
  pub fn as_togi_record_field(&self) -> Option<&TogiRecordField> {
    match &self {
      AnyTogiRecordMember::TogiRecordField(item) => Some(item),
      _ => None,
    }
  }

  pub fn as_togi_shorthand_record_field(&self) -> Option<&TogiShorthandRecordField> {
    match &self {
      AnyTogiRecordMember::TogiShorthandRecordField(item) => Some(item),
      _ => None,
    }
  }
}
#[derive(Clone, PartialEq, Eq, Hash, Serialize)]
pub enum AnyTogiStatement {
  TogiAssignmentStatement(TogiAssignmentStatement),
  TogiBogusStatement(TogiBogusStatement),
  TogiExpressionStatement(TogiExpressionStatement),
  TogiForStatement(TogiForStatement),
  TogiLetStatement(TogiLetStatement),
  TogiReturnStatement(TogiReturnStatement),
}
impl AnyTogiStatement {
  pub fn as_togi_assignment_statement(&self) -> Option<&TogiAssignmentStatement> {
    match &self {
      AnyTogiStatement::TogiAssignmentStatement(item) => Some(item),
      _ => None,
    }
  }

  pub fn as_togi_bogus_statement(&self) -> Option<&TogiBogusStatement> {
    match &self {
      AnyTogiStatement::TogiBogusStatement(item) => Some(item),
      _ => None,
    }
  }

  pub fn as_togi_expression_statement(&self) -> Option<&TogiExpressionStatement> {
    match &self {
      AnyTogiStatement::TogiExpressionStatement(item) => Some(item),
      _ => None,
    }
  }

  pub fn as_togi_for_statement(&self) -> Option<&TogiForStatement> {
    match &self {
      AnyTogiStatement::TogiForStatement(item) => Some(item),
      _ => None,
    }
  }

  pub fn as_togi_let_statement(&self) -> Option<&TogiLetStatement> {
    match &self {
      AnyTogiStatement::TogiLetStatement(item) => Some(item),
      _ => None,
    }
  }

  pub fn as_togi_return_statement(&self) -> Option<&TogiReturnStatement> {
    match &self {
      AnyTogiStatement::TogiReturnStatement(item) => Some(item),
      _ => None,
    }
  }
}
#[derive(Clone, PartialEq, Eq, Hash, Serialize)]
pub enum AnyTogiType {
  TogiBogusType(TogiBogusType),
  TogiReferenceType(TogiReferenceType),
}
impl AnyTogiType {
  pub fn as_togi_bogus_type(&self) -> Option<&TogiBogusType> {
    match &self {
      AnyTogiType::TogiBogusType(item) => Some(item),
      _ => None,
    }
  }

  pub fn as_togi_reference_type(&self) -> Option<&TogiReferenceType> {
    match &self {
      AnyTogiType::TogiReferenceType(item) => Some(item),
      _ => None,
    }
  }
}
impl AstNode for TogiArrayExpression {
  type Language = Language;

  const KIND_SET: SyntaxKindSet<Language> =
    SyntaxKindSet::from_raw(RawSyntaxKind(TOGI_ARRAY_EXPRESSION as u16));

  fn can_cast(kind: SyntaxKind) -> bool {
    kind == TOGI_ARRAY_EXPRESSION
  }

  fn cast(syntax: SyntaxNode) -> Option<Self> {
    if Self::can_cast(syntax.kind()) {
      Some(Self { syntax })
    } else {
      None
    }
  }

  fn syntax(&self) -> &SyntaxNode {
    &self.syntax
  }

  fn into_syntax(self) -> SyntaxNode {
    self.syntax
  }
}
impl std::fmt::Debug for TogiArrayExpression {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.debug_struct("TogiArrayExpression")
      .field(
        "l_brack_token",
        &support::DebugSyntaxResult(self.l_brack_token()),
      )
      .field("elements", &self.elements())
      .field(
        "r_brack_token",
        &support::DebugSyntaxResult(self.r_brack_token()),
      )
      .finish()
  }
}
impl From<TogiArrayExpression> for SyntaxNode {
  fn from(n: TogiArrayExpression) -> SyntaxNode {
    n.syntax
  }
}
impl From<TogiArrayExpression> for SyntaxElement {
  fn from(n: TogiArrayExpression) -> SyntaxElement {
    n.syntax.into()
  }
}
impl AstNode for TogiAssignmentStatement {
  type Language = Language;

  const KIND_SET: SyntaxKindSet<Language> =
    SyntaxKindSet::from_raw(RawSyntaxKind(TOGI_ASSIGNMENT_STATEMENT as u16));

  fn can_cast(kind: SyntaxKind) -> bool {
    kind == TOGI_ASSIGNMENT_STATEMENT
  }

  fn cast(syntax: SyntaxNode) -> Option<Self> {
    if Self::can_cast(syntax.kind()) {
      Some(Self { syntax })
    } else {
      None
    }
  }

  fn syntax(&self) -> &SyntaxNode {
    &self.syntax
  }

  fn into_syntax(self) -> SyntaxNode {
    self.syntax
  }
}
impl std::fmt::Debug for TogiAssignmentStatement {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.debug_struct("TogiAssignmentStatement")
      .field("target", &support::DebugSyntaxResult(self.target()))
      .field("eq_token", &support::DebugSyntaxResult(self.eq_token()))
      .field("value", &support::DebugSyntaxResult(self.value()))
      .finish()
  }
}
impl From<TogiAssignmentStatement> for SyntaxNode {
  fn from(n: TogiAssignmentStatement) -> SyntaxNode {
    n.syntax
  }
}
impl From<TogiAssignmentStatement> for SyntaxElement {
  fn from(n: TogiAssignmentStatement) -> SyntaxElement {
    n.syntax.into()
  }
}
impl AstNode for TogiAwaitExpression {
  type Language = Language;

  const KIND_SET: SyntaxKindSet<Language> =
    SyntaxKindSet::from_raw(RawSyntaxKind(TOGI_AWAIT_EXPRESSION as u16));

  fn can_cast(kind: SyntaxKind) -> bool {
    kind == TOGI_AWAIT_EXPRESSION
  }

  fn cast(syntax: SyntaxNode) -> Option<Self> {
    if Self::can_cast(syntax.kind()) {
      Some(Self { syntax })
    } else {
      None
    }
  }

  fn syntax(&self) -> &SyntaxNode {
    &self.syntax
  }

  fn into_syntax(self) -> SyntaxNode {
    self.syntax
  }
}
impl std::fmt::Debug for TogiAwaitExpression {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.debug_struct("TogiAwaitExpression")
      .field("argument", &support::DebugSyntaxResult(self.argument()))
      .field("dot_token", &support::DebugSyntaxResult(self.dot_token()))
      .field(
        "await_token",
        &support::DebugSyntaxResult(self.await_token()),
      )
      .finish()
  }
}
impl From<TogiAwaitExpression> for SyntaxNode {
  fn from(n: TogiAwaitExpression) -> SyntaxNode {
    n.syntax
  }
}
impl From<TogiAwaitExpression> for SyntaxElement {
  fn from(n: TogiAwaitExpression) -> SyntaxElement {
    n.syntax.into()
  }
}
impl AstNode for TogiBinaryExpression {
  type Language = Language;

  const KIND_SET: SyntaxKindSet<Language> =
    SyntaxKindSet::from_raw(RawSyntaxKind(TOGI_BINARY_EXPRESSION as u16));

  fn can_cast(kind: SyntaxKind) -> bool {
    kind == TOGI_BINARY_EXPRESSION
  }

  fn cast(syntax: SyntaxNode) -> Option<Self> {
    if Self::can_cast(syntax.kind()) {
      Some(Self { syntax })
    } else {
      None
    }
  }

  fn syntax(&self) -> &SyntaxNode {
    &self.syntax
  }

  fn into_syntax(self) -> SyntaxNode {
    self.syntax
  }
}
impl std::fmt::Debug for TogiBinaryExpression {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.debug_struct("TogiBinaryExpression")
      .field("left", &support::DebugSyntaxResult(self.left()))
      .field("operator", &support::DebugSyntaxResult(self.operator()))
      .field("right", &support::DebugSyntaxResult(self.right()))
      .finish()
  }
}
impl From<TogiBinaryExpression> for SyntaxNode {
  fn from(n: TogiBinaryExpression) -> SyntaxNode {
    n.syntax
  }
}
impl From<TogiBinaryExpression> for SyntaxElement {
  fn from(n: TogiBinaryExpression) -> SyntaxElement {
    n.syntax.into()
  }
}
impl AstNode for TogiBlockExpression {
  type Language = Language;

  const KIND_SET: SyntaxKindSet<Language> =
    SyntaxKindSet::from_raw(RawSyntaxKind(TOGI_BLOCK_EXPRESSION as u16));

  fn can_cast(kind: SyntaxKind) -> bool {
    kind == TOGI_BLOCK_EXPRESSION
  }

  fn cast(syntax: SyntaxNode) -> Option<Self> {
    if Self::can_cast(syntax.kind()) {
      Some(Self { syntax })
    } else {
      None
    }
  }

  fn syntax(&self) -> &SyntaxNode {
    &self.syntax
  }

  fn into_syntax(self) -> SyntaxNode {
    self.syntax
  }
}
impl std::fmt::Debug for TogiBlockExpression {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.debug_struct("TogiBlockExpression")
      .field(
        "l_curly_token",
        &support::DebugSyntaxResult(self.l_curly_token()),
      )
      .field("statements", &self.statements())
      .field(
        "r_curly_token",
        &support::DebugSyntaxResult(self.r_curly_token()),
      )
      .finish()
  }
}
impl From<TogiBlockExpression> for SyntaxNode {
  fn from(n: TogiBlockExpression) -> SyntaxNode {
    n.syntax
  }
}
impl From<TogiBlockExpression> for SyntaxElement {
  fn from(n: TogiBlockExpression) -> SyntaxElement {
    n.syntax.into()
  }
}
impl AstNode for TogiBooleanLiteralExpression {
  type Language = Language;

  const KIND_SET: SyntaxKindSet<Language> =
    SyntaxKindSet::from_raw(RawSyntaxKind(TOGI_BOOLEAN_LITERAL_EXPRESSION as u16));

  fn can_cast(kind: SyntaxKind) -> bool {
    kind == TOGI_BOOLEAN_LITERAL_EXPRESSION
  }

  fn cast(syntax: SyntaxNode) -> Option<Self> {
    if Self::can_cast(syntax.kind()) {
      Some(Self { syntax })
    } else {
      None
    }
  }

  fn syntax(&self) -> &SyntaxNode {
    &self.syntax
  }

  fn into_syntax(self) -> SyntaxNode {
    self.syntax
  }
}
impl std::fmt::Debug for TogiBooleanLiteralExpression {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.debug_struct("TogiBooleanLiteralExpression")
      .field("value", &support::DebugSyntaxResult(self.value()))
      .finish()
  }
}
impl From<TogiBooleanLiteralExpression> for SyntaxNode {
  fn from(n: TogiBooleanLiteralExpression) -> SyntaxNode {
    n.syntax
  }
}
impl From<TogiBooleanLiteralExpression> for SyntaxElement {
  fn from(n: TogiBooleanLiteralExpression) -> SyntaxElement {
    n.syntax.into()
  }
}
impl AstNode for TogiCallArguments {
  type Language = Language;

  const KIND_SET: SyntaxKindSet<Language> =
    SyntaxKindSet::from_raw(RawSyntaxKind(TOGI_CALL_ARGUMENTS as u16));

  fn can_cast(kind: SyntaxKind) -> bool {
    kind == TOGI_CALL_ARGUMENTS
  }

  fn cast(syntax: SyntaxNode) -> Option<Self> {
    if Self::can_cast(syntax.kind()) {
      Some(Self { syntax })
    } else {
      None
    }
  }

  fn syntax(&self) -> &SyntaxNode {
    &self.syntax
  }

  fn into_syntax(self) -> SyntaxNode {
    self.syntax
  }
}
impl std::fmt::Debug for TogiCallArguments {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.debug_struct("TogiCallArguments")
      .field(
        "l_paren_token",
        &support::DebugSyntaxResult(self.l_paren_token()),
      )
      .field("items", &self.items())
      .field(
        "r_paren_token",
        &support::DebugSyntaxResult(self.r_paren_token()),
      )
      .finish()
  }
}
impl From<TogiCallArguments> for SyntaxNode {
  fn from(n: TogiCallArguments) -> SyntaxNode {
    n.syntax
  }
}
impl From<TogiCallArguments> for SyntaxElement {
  fn from(n: TogiCallArguments) -> SyntaxElement {
    n.syntax.into()
  }
}
impl AstNode for TogiCallExpression {
  type Language = Language;

  const KIND_SET: SyntaxKindSet<Language> =
    SyntaxKindSet::from_raw(RawSyntaxKind(TOGI_CALL_EXPRESSION as u16));

  fn can_cast(kind: SyntaxKind) -> bool {
    kind == TOGI_CALL_EXPRESSION
  }

  fn cast(syntax: SyntaxNode) -> Option<Self> {
    if Self::can_cast(syntax.kind()) {
      Some(Self { syntax })
    } else {
      None
    }
  }

  fn syntax(&self) -> &SyntaxNode {
    &self.syntax
  }

  fn into_syntax(self) -> SyntaxNode {
    self.syntax
  }
}
impl std::fmt::Debug for TogiCallExpression {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.debug_struct("TogiCallExpression")
      .field("callee", &support::DebugSyntaxResult(self.callee()))
      .field("arguments", &support::DebugSyntaxResult(self.arguments()))
      .finish()
  }
}
impl From<TogiCallExpression> for SyntaxNode {
  fn from(n: TogiCallExpression) -> SyntaxNode {
    n.syntax
  }
}
impl From<TogiCallExpression> for SyntaxElement {
  fn from(n: TogiCallExpression) -> SyntaxElement {
    n.syntax.into()
  }
}
impl AstNode for TogiClosureExpression {
  type Language = Language;

  const KIND_SET: SyntaxKindSet<Language> =
    SyntaxKindSet::from_raw(RawSyntaxKind(TOGI_CLOSURE_EXPRESSION as u16));

  fn can_cast(kind: SyntaxKind) -> bool {
    kind == TOGI_CLOSURE_EXPRESSION
  }

  fn cast(syntax: SyntaxNode) -> Option<Self> {
    if Self::can_cast(syntax.kind()) {
      Some(Self { syntax })
    } else {
      None
    }
  }

  fn syntax(&self) -> &SyntaxNode {
    &self.syntax
  }

  fn into_syntax(self) -> SyntaxNode {
    self.syntax
  }
}
impl std::fmt::Debug for TogiClosureExpression {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.debug_struct("TogiClosureExpression")
      .field("fn_token", &support::DebugSyntaxResult(self.fn_token()))
      .field("parameters", &support::DebugSyntaxResult(self.parameters()))
      .field("body", &support::DebugSyntaxResult(self.body()))
      .finish()
  }
}
impl From<TogiClosureExpression> for SyntaxNode {
  fn from(n: TogiClosureExpression) -> SyntaxNode {
    n.syntax
  }
}
impl From<TogiClosureExpression> for SyntaxElement {
  fn from(n: TogiClosureExpression) -> SyntaxElement {
    n.syntax.into()
  }
}
impl AstNode for TogiElseClause {
  type Language = Language;

  const KIND_SET: SyntaxKindSet<Language> =
    SyntaxKindSet::from_raw(RawSyntaxKind(TOGI_ELSE_CLAUSE as u16));

  fn can_cast(kind: SyntaxKind) -> bool {
    kind == TOGI_ELSE_CLAUSE
  }

  fn cast(syntax: SyntaxNode) -> Option<Self> {
    if Self::can_cast(syntax.kind()) {
      Some(Self { syntax })
    } else {
      None
    }
  }

  fn syntax(&self) -> &SyntaxNode {
    &self.syntax
  }

  fn into_syntax(self) -> SyntaxNode {
    self.syntax
  }
}
impl std::fmt::Debug for TogiElseClause {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.debug_struct("TogiElseClause")
      .field("else_token", &support::DebugSyntaxResult(self.else_token()))
      .field("body", &support::DebugSyntaxResult(self.body()))
      .finish()
  }
}
impl From<TogiElseClause> for SyntaxNode {
  fn from(n: TogiElseClause) -> SyntaxNode {
    n.syntax
  }
}
impl From<TogiElseClause> for SyntaxElement {
  fn from(n: TogiElseClause) -> SyntaxElement {
    n.syntax.into()
  }
}
impl AstNode for TogiExpressionBody {
  type Language = Language;

  const KIND_SET: SyntaxKindSet<Language> =
    SyntaxKindSet::from_raw(RawSyntaxKind(TOGI_EXPRESSION_BODY as u16));

  fn can_cast(kind: SyntaxKind) -> bool {
    kind == TOGI_EXPRESSION_BODY
  }

  fn cast(syntax: SyntaxNode) -> Option<Self> {
    if Self::can_cast(syntax.kind()) {
      Some(Self { syntax })
    } else {
      None
    }
  }

  fn syntax(&self) -> &SyntaxNode {
    &self.syntax
  }

  fn into_syntax(self) -> SyntaxNode {
    self.syntax
  }
}
impl std::fmt::Debug for TogiExpressionBody {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.debug_struct("TogiExpressionBody")
      .field("eq_token", &support::DebugSyntaxResult(self.eq_token()))
      .field("expression", &support::DebugSyntaxResult(self.expression()))
      .finish()
  }
}
impl From<TogiExpressionBody> for SyntaxNode {
  fn from(n: TogiExpressionBody) -> SyntaxNode {
    n.syntax
  }
}
impl From<TogiExpressionBody> for SyntaxElement {
  fn from(n: TogiExpressionBody) -> SyntaxElement {
    n.syntax.into()
  }
}
impl AstNode for TogiExpressionCondition {
  type Language = Language;

  const KIND_SET: SyntaxKindSet<Language> =
    SyntaxKindSet::from_raw(RawSyntaxKind(TOGI_EXPRESSION_CONDITION as u16));

  fn can_cast(kind: SyntaxKind) -> bool {
    kind == TOGI_EXPRESSION_CONDITION
  }

  fn cast(syntax: SyntaxNode) -> Option<Self> {
    if Self::can_cast(syntax.kind()) {
      Some(Self { syntax })
    } else {
      None
    }
  }

  fn syntax(&self) -> &SyntaxNode {
    &self.syntax
  }

  fn into_syntax(self) -> SyntaxNode {
    self.syntax
  }
}
impl std::fmt::Debug for TogiExpressionCondition {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.debug_struct("TogiExpressionCondition")
      .field("expression", &support::DebugSyntaxResult(self.expression()))
      .finish()
  }
}
impl From<TogiExpressionCondition> for SyntaxNode {
  fn from(n: TogiExpressionCondition) -> SyntaxNode {
    n.syntax
  }
}
impl From<TogiExpressionCondition> for SyntaxElement {
  fn from(n: TogiExpressionCondition) -> SyntaxElement {
    n.syntax.into()
  }
}
impl AstNode for TogiExpressionStatement {
  type Language = Language;

  const KIND_SET: SyntaxKindSet<Language> =
    SyntaxKindSet::from_raw(RawSyntaxKind(TOGI_EXPRESSION_STATEMENT as u16));

  fn can_cast(kind: SyntaxKind) -> bool {
    kind == TOGI_EXPRESSION_STATEMENT
  }

  fn cast(syntax: SyntaxNode) -> Option<Self> {
    if Self::can_cast(syntax.kind()) {
      Some(Self { syntax })
    } else {
      None
    }
  }

  fn syntax(&self) -> &SyntaxNode {
    &self.syntax
  }

  fn into_syntax(self) -> SyntaxNode {
    self.syntax
  }
}
impl std::fmt::Debug for TogiExpressionStatement {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.debug_struct("TogiExpressionStatement")
      .field("expression", &support::DebugSyntaxResult(self.expression()))
      .finish()
  }
}
impl From<TogiExpressionStatement> for SyntaxNode {
  fn from(n: TogiExpressionStatement) -> SyntaxNode {
    n.syntax
  }
}
impl From<TogiExpressionStatement> for SyntaxElement {
  fn from(n: TogiExpressionStatement) -> SyntaxElement {
    n.syntax.into()
  }
}
impl AstNode for TogiFnDeclaration {
  type Language = Language;

  const KIND_SET: SyntaxKindSet<Language> =
    SyntaxKindSet::from_raw(RawSyntaxKind(TOGI_FN_DECLARATION as u16));

  fn can_cast(kind: SyntaxKind) -> bool {
    kind == TOGI_FN_DECLARATION
  }

  fn cast(syntax: SyntaxNode) -> Option<Self> {
    if Self::can_cast(syntax.kind()) {
      Some(Self { syntax })
    } else {
      None
    }
  }

  fn syntax(&self) -> &SyntaxNode {
    &self.syntax
  }

  fn into_syntax(self) -> SyntaxNode {
    self.syntax
  }
}
impl std::fmt::Debug for TogiFnDeclaration {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.debug_struct("TogiFnDeclaration")
      .field("fn_token", &support::DebugSyntaxResult(self.fn_token()))
      .field("name", &support::DebugSyntaxResult(self.name()))
      .field("parameters", &support::DebugSyntaxResult(self.parameters()))
      .field("body", &support::DebugSyntaxResult(self.body()))
      .finish()
  }
}
impl From<TogiFnDeclaration> for SyntaxNode {
  fn from(n: TogiFnDeclaration) -> SyntaxNode {
    n.syntax
  }
}
impl From<TogiFnDeclaration> for SyntaxElement {
  fn from(n: TogiFnDeclaration) -> SyntaxElement {
    n.syntax.into()
  }
}
impl AstNode for TogiForStatement {
  type Language = Language;

  const KIND_SET: SyntaxKindSet<Language> =
    SyntaxKindSet::from_raw(RawSyntaxKind(TOGI_FOR_STATEMENT as u16));

  fn can_cast(kind: SyntaxKind) -> bool {
    kind == TOGI_FOR_STATEMENT
  }

  fn cast(syntax: SyntaxNode) -> Option<Self> {
    if Self::can_cast(syntax.kind()) {
      Some(Self { syntax })
    } else {
      None
    }
  }

  fn syntax(&self) -> &SyntaxNode {
    &self.syntax
  }

  fn into_syntax(self) -> SyntaxNode {
    self.syntax
  }
}
impl std::fmt::Debug for TogiForStatement {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.debug_struct("TogiForStatement")
      .field("for_token", &support::DebugSyntaxResult(self.for_token()))
      .field("pattern", &support::DebugSyntaxResult(self.pattern()))
      .field("in_token", &support::DebugSyntaxResult(self.in_token()))
      .field("iterable", &support::DebugSyntaxResult(self.iterable()))
      .field("body", &support::DebugSyntaxResult(self.body()))
      .finish()
  }
}
impl From<TogiForStatement> for SyntaxNode {
  fn from(n: TogiForStatement) -> SyntaxNode {
    n.syntax
  }
}
impl From<TogiForStatement> for SyntaxElement {
  fn from(n: TogiForStatement) -> SyntaxElement {
    n.syntax.into()
  }
}
impl AstNode for TogiIdentifierPattern {
  type Language = Language;

  const KIND_SET: SyntaxKindSet<Language> =
    SyntaxKindSet::from_raw(RawSyntaxKind(TOGI_IDENTIFIER_PATTERN as u16));

  fn can_cast(kind: SyntaxKind) -> bool {
    kind == TOGI_IDENTIFIER_PATTERN
  }

  fn cast(syntax: SyntaxNode) -> Option<Self> {
    if Self::can_cast(syntax.kind()) {
      Some(Self { syntax })
    } else {
      None
    }
  }

  fn syntax(&self) -> &SyntaxNode {
    &self.syntax
  }

  fn into_syntax(self) -> SyntaxNode {
    self.syntax
  }
}
impl std::fmt::Debug for TogiIdentifierPattern {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.debug_struct("TogiIdentifierPattern")
      .field(
        "mut_token",
        &support::DebugOptionalElement(self.mut_token()),
      )
      .field("name", &support::DebugSyntaxResult(self.name()))
      .finish()
  }
}
impl From<TogiIdentifierPattern> for SyntaxNode {
  fn from(n: TogiIdentifierPattern) -> SyntaxNode {
    n.syntax
  }
}
impl From<TogiIdentifierPattern> for SyntaxElement {
  fn from(n: TogiIdentifierPattern) -> SyntaxElement {
    n.syntax.into()
  }
}
impl AstNode for TogiIfExpression {
  type Language = Language;

  const KIND_SET: SyntaxKindSet<Language> =
    SyntaxKindSet::from_raw(RawSyntaxKind(TOGI_IF_EXPRESSION as u16));

  fn can_cast(kind: SyntaxKind) -> bool {
    kind == TOGI_IF_EXPRESSION
  }

  fn cast(syntax: SyntaxNode) -> Option<Self> {
    if Self::can_cast(syntax.kind()) {
      Some(Self { syntax })
    } else {
      None
    }
  }

  fn syntax(&self) -> &SyntaxNode {
    &self.syntax
  }

  fn into_syntax(self) -> SyntaxNode {
    self.syntax
  }
}
impl std::fmt::Debug for TogiIfExpression {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.debug_struct("TogiIfExpression")
      .field("if_token", &support::DebugSyntaxResult(self.if_token()))
      .field("condition", &support::DebugSyntaxResult(self.condition()))
      .field(
        "then_branch",
        &support::DebugSyntaxResult(self.then_branch()),
      )
      .field(
        "else_branch",
        &support::DebugOptionalElement(self.else_branch()),
      )
      .finish()
  }
}
impl From<TogiIfExpression> for SyntaxNode {
  fn from(n: TogiIfExpression) -> SyntaxNode {
    n.syntax
  }
}
impl From<TogiIfExpression> for SyntaxElement {
  fn from(n: TogiIfExpression) -> SyntaxElement {
    n.syntax.into()
  }
}
impl AstNode for TogiIndexExpression {
  type Language = Language;

  const KIND_SET: SyntaxKindSet<Language> =
    SyntaxKindSet::from_raw(RawSyntaxKind(TOGI_INDEX_EXPRESSION as u16));

  fn can_cast(kind: SyntaxKind) -> bool {
    kind == TOGI_INDEX_EXPRESSION
  }

  fn cast(syntax: SyntaxNode) -> Option<Self> {
    if Self::can_cast(syntax.kind()) {
      Some(Self { syntax })
    } else {
      None
    }
  }

  fn syntax(&self) -> &SyntaxNode {
    &self.syntax
  }

  fn into_syntax(self) -> SyntaxNode {
    self.syntax
  }
}
impl std::fmt::Debug for TogiIndexExpression {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.debug_struct("TogiIndexExpression")
      .field("object", &support::DebugSyntaxResult(self.object()))
      .field(
        "l_brack_token",
        &support::DebugSyntaxResult(self.l_brack_token()),
      )
      .field("index", &support::DebugSyntaxResult(self.index()))
      .field(
        "r_brack_token",
        &support::DebugSyntaxResult(self.r_brack_token()),
      )
      .finish()
  }
}
impl From<TogiIndexExpression> for SyntaxNode {
  fn from(n: TogiIndexExpression) -> SyntaxNode {
    n.syntax
  }
}
impl From<TogiIndexExpression> for SyntaxElement {
  fn from(n: TogiIndexExpression) -> SyntaxElement {
    n.syntax.into()
  }
}
impl AstNode for TogiJsxAttribute {
  type Language = Language;

  const KIND_SET: SyntaxKindSet<Language> =
    SyntaxKindSet::from_raw(RawSyntaxKind(TOGI_JSX_ATTRIBUTE as u16));

  fn can_cast(kind: SyntaxKind) -> bool {
    kind == TOGI_JSX_ATTRIBUTE
  }

  fn cast(syntax: SyntaxNode) -> Option<Self> {
    if Self::can_cast(syntax.kind()) {
      Some(Self { syntax })
    } else {
      None
    }
  }

  fn syntax(&self) -> &SyntaxNode {
    &self.syntax
  }

  fn into_syntax(self) -> SyntaxNode {
    self.syntax
  }
}
impl std::fmt::Debug for TogiJsxAttribute {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.debug_struct("TogiJsxAttribute")
      .field("name", &support::DebugSyntaxResult(self.name()))
      .field(
        "initializer",
        &support::DebugOptionalElement(self.initializer()),
      )
      .finish()
  }
}
impl From<TogiJsxAttribute> for SyntaxNode {
  fn from(n: TogiJsxAttribute) -> SyntaxNode {
    n.syntax
  }
}
impl From<TogiJsxAttribute> for SyntaxElement {
  fn from(n: TogiJsxAttribute) -> SyntaxElement {
    n.syntax.into()
  }
}
impl AstNode for TogiJsxAttributeInitializerClause {
  type Language = Language;

  const KIND_SET: SyntaxKindSet<Language> =
    SyntaxKindSet::from_raw(RawSyntaxKind(TOGI_JSX_ATTRIBUTE_INITIALIZER_CLAUSE as u16));

  fn can_cast(kind: SyntaxKind) -> bool {
    kind == TOGI_JSX_ATTRIBUTE_INITIALIZER_CLAUSE
  }

  fn cast(syntax: SyntaxNode) -> Option<Self> {
    if Self::can_cast(syntax.kind()) {
      Some(Self { syntax })
    } else {
      None
    }
  }

  fn syntax(&self) -> &SyntaxNode {
    &self.syntax
  }

  fn into_syntax(self) -> SyntaxNode {
    self.syntax
  }
}
impl std::fmt::Debug for TogiJsxAttributeInitializerClause {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.debug_struct("TogiJsxAttributeInitializerClause")
      .field("eq_token", &support::DebugSyntaxResult(self.eq_token()))
      .field("value", &support::DebugSyntaxResult(self.value()))
      .finish()
  }
}
impl From<TogiJsxAttributeInitializerClause> for SyntaxNode {
  fn from(n: TogiJsxAttributeInitializerClause) -> SyntaxNode {
    n.syntax
  }
}
impl From<TogiJsxAttributeInitializerClause> for SyntaxElement {
  fn from(n: TogiJsxAttributeInitializerClause) -> SyntaxElement {
    n.syntax.into()
  }
}
impl AstNode for TogiJsxClosingElement {
  type Language = Language;

  const KIND_SET: SyntaxKindSet<Language> =
    SyntaxKindSet::from_raw(RawSyntaxKind(TOGI_JSX_CLOSING_ELEMENT as u16));

  fn can_cast(kind: SyntaxKind) -> bool {
    kind == TOGI_JSX_CLOSING_ELEMENT
  }

  fn cast(syntax: SyntaxNode) -> Option<Self> {
    if Self::can_cast(syntax.kind()) {
      Some(Self { syntax })
    } else {
      None
    }
  }

  fn syntax(&self) -> &SyntaxNode {
    &self.syntax
  }

  fn into_syntax(self) -> SyntaxNode {
    self.syntax
  }
}
impl std::fmt::Debug for TogiJsxClosingElement {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.debug_struct("TogiJsxClosingElement")
      .field(
        "l_angle_token",
        &support::DebugSyntaxResult(self.l_angle_token()),
      )
      .field(
        "slash_token",
        &support::DebugSyntaxResult(self.slash_token()),
      )
      .field("name", &support::DebugOptionalElement(self.name()))
      .field(
        "r_angle_token",
        &support::DebugSyntaxResult(self.r_angle_token()),
      )
      .finish()
  }
}
impl From<TogiJsxClosingElement> for SyntaxNode {
  fn from(n: TogiJsxClosingElement) -> SyntaxNode {
    n.syntax
  }
}
impl From<TogiJsxClosingElement> for SyntaxElement {
  fn from(n: TogiJsxClosingElement) -> SyntaxElement {
    n.syntax.into()
  }
}
impl AstNode for TogiJsxClosingFragment {
  type Language = Language;

  const KIND_SET: SyntaxKindSet<Language> =
    SyntaxKindSet::from_raw(RawSyntaxKind(TOGI_JSX_CLOSING_FRAGMENT as u16));

  fn can_cast(kind: SyntaxKind) -> bool {
    kind == TOGI_JSX_CLOSING_FRAGMENT
  }

  fn cast(syntax: SyntaxNode) -> Option<Self> {
    if Self::can_cast(syntax.kind()) {
      Some(Self { syntax })
    } else {
      None
    }
  }

  fn syntax(&self) -> &SyntaxNode {
    &self.syntax
  }

  fn into_syntax(self) -> SyntaxNode {
    self.syntax
  }
}
impl std::fmt::Debug for TogiJsxClosingFragment {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.debug_struct("TogiJsxClosingFragment")
      .field(
        "l_angle_token",
        &support::DebugSyntaxResult(self.l_angle_token()),
      )
      .field(
        "slash_token",
        &support::DebugSyntaxResult(self.slash_token()),
      )
      .field(
        "r_angle_token",
        &support::DebugSyntaxResult(self.r_angle_token()),
      )
      .finish()
  }
}
impl From<TogiJsxClosingFragment> for SyntaxNode {
  fn from(n: TogiJsxClosingFragment) -> SyntaxNode {
    n.syntax
  }
}
impl From<TogiJsxClosingFragment> for SyntaxElement {
  fn from(n: TogiJsxClosingFragment) -> SyntaxElement {
    n.syntax.into()
  }
}
impl AstNode for TogiJsxElementExpression {
  type Language = Language;

  const KIND_SET: SyntaxKindSet<Language> =
    SyntaxKindSet::from_raw(RawSyntaxKind(TOGI_JSX_ELEMENT_EXPRESSION as u16));

  fn can_cast(kind: SyntaxKind) -> bool {
    kind == TOGI_JSX_ELEMENT_EXPRESSION
  }

  fn cast(syntax: SyntaxNode) -> Option<Self> {
    if Self::can_cast(syntax.kind()) {
      Some(Self { syntax })
    } else {
      None
    }
  }

  fn syntax(&self) -> &SyntaxNode {
    &self.syntax
  }

  fn into_syntax(self) -> SyntaxNode {
    self.syntax
  }
}
impl std::fmt::Debug for TogiJsxElementExpression {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.debug_struct("TogiJsxElementExpression")
      .field(
        "opening_tag",
        &support::DebugSyntaxResult(self.opening_tag()),
      )
      .field("children", &self.children())
      .field(
        "closing_tag",
        &support::DebugSyntaxResult(self.closing_tag()),
      )
      .finish()
  }
}
impl From<TogiJsxElementExpression> for SyntaxNode {
  fn from(n: TogiJsxElementExpression) -> SyntaxNode {
    n.syntax
  }
}
impl From<TogiJsxElementExpression> for SyntaxElement {
  fn from(n: TogiJsxElementExpression) -> SyntaxElement {
    n.syntax.into()
  }
}
impl AstNode for TogiJsxExpressionAttributeValue {
  type Language = Language;

  const KIND_SET: SyntaxKindSet<Language> =
    SyntaxKindSet::from_raw(RawSyntaxKind(TOGI_JSX_EXPRESSION_ATTRIBUTE_VALUE as u16));

  fn can_cast(kind: SyntaxKind) -> bool {
    kind == TOGI_JSX_EXPRESSION_ATTRIBUTE_VALUE
  }

  fn cast(syntax: SyntaxNode) -> Option<Self> {
    if Self::can_cast(syntax.kind()) {
      Some(Self { syntax })
    } else {
      None
    }
  }

  fn syntax(&self) -> &SyntaxNode {
    &self.syntax
  }

  fn into_syntax(self) -> SyntaxNode {
    self.syntax
  }
}
impl std::fmt::Debug for TogiJsxExpressionAttributeValue {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.debug_struct("TogiJsxExpressionAttributeValue")
      .field(
        "l_curly_token",
        &support::DebugSyntaxResult(self.l_curly_token()),
      )
      .field("expression", &support::DebugSyntaxResult(self.expression()))
      .field(
        "r_curly_token",
        &support::DebugSyntaxResult(self.r_curly_token()),
      )
      .finish()
  }
}
impl From<TogiJsxExpressionAttributeValue> for SyntaxNode {
  fn from(n: TogiJsxExpressionAttributeValue) -> SyntaxNode {
    n.syntax
  }
}
impl From<TogiJsxExpressionAttributeValue> for SyntaxElement {
  fn from(n: TogiJsxExpressionAttributeValue) -> SyntaxElement {
    n.syntax.into()
  }
}
impl AstNode for TogiJsxExpressionChild {
  type Language = Language;

  const KIND_SET: SyntaxKindSet<Language> =
    SyntaxKindSet::from_raw(RawSyntaxKind(TOGI_JSX_EXPRESSION_CHILD as u16));

  fn can_cast(kind: SyntaxKind) -> bool {
    kind == TOGI_JSX_EXPRESSION_CHILD
  }

  fn cast(syntax: SyntaxNode) -> Option<Self> {
    if Self::can_cast(syntax.kind()) {
      Some(Self { syntax })
    } else {
      None
    }
  }

  fn syntax(&self) -> &SyntaxNode {
    &self.syntax
  }

  fn into_syntax(self) -> SyntaxNode {
    self.syntax
  }
}
impl std::fmt::Debug for TogiJsxExpressionChild {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.debug_struct("TogiJsxExpressionChild")
      .field(
        "l_curly_token",
        &support::DebugSyntaxResult(self.l_curly_token()),
      )
      .field(
        "expression",
        &support::DebugOptionalElement(self.expression()),
      )
      .field(
        "r_curly_token",
        &support::DebugSyntaxResult(self.r_curly_token()),
      )
      .finish()
  }
}
impl From<TogiJsxExpressionChild> for SyntaxNode {
  fn from(n: TogiJsxExpressionChild) -> SyntaxNode {
    n.syntax
  }
}
impl From<TogiJsxExpressionChild> for SyntaxElement {
  fn from(n: TogiJsxExpressionChild) -> SyntaxElement {
    n.syntax.into()
  }
}
impl AstNode for TogiJsxFragmentExpression {
  type Language = Language;

  const KIND_SET: SyntaxKindSet<Language> =
    SyntaxKindSet::from_raw(RawSyntaxKind(TOGI_JSX_FRAGMENT_EXPRESSION as u16));

  fn can_cast(kind: SyntaxKind) -> bool {
    kind == TOGI_JSX_FRAGMENT_EXPRESSION
  }

  fn cast(syntax: SyntaxNode) -> Option<Self> {
    if Self::can_cast(syntax.kind()) {
      Some(Self { syntax })
    } else {
      None
    }
  }

  fn syntax(&self) -> &SyntaxNode {
    &self.syntax
  }

  fn into_syntax(self) -> SyntaxNode {
    self.syntax
  }
}
impl std::fmt::Debug for TogiJsxFragmentExpression {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.debug_struct("TogiJsxFragmentExpression")
      .field(
        "opening_tag",
        &support::DebugSyntaxResult(self.opening_tag()),
      )
      .field("children", &self.children())
      .field(
        "closing_tag",
        &support::DebugSyntaxResult(self.closing_tag()),
      )
      .finish()
  }
}
impl From<TogiJsxFragmentExpression> for SyntaxNode {
  fn from(n: TogiJsxFragmentExpression) -> SyntaxNode {
    n.syntax
  }
}
impl From<TogiJsxFragmentExpression> for SyntaxElement {
  fn from(n: TogiJsxFragmentExpression) -> SyntaxElement {
    n.syntax.into()
  }
}
impl AstNode for TogiJsxMemberName {
  type Language = Language;

  const KIND_SET: SyntaxKindSet<Language> =
    SyntaxKindSet::from_raw(RawSyntaxKind(TOGI_JSX_MEMBER_NAME as u16));

  fn can_cast(kind: SyntaxKind) -> bool {
    kind == TOGI_JSX_MEMBER_NAME
  }

  fn cast(syntax: SyntaxNode) -> Option<Self> {
    if Self::can_cast(syntax.kind()) {
      Some(Self { syntax })
    } else {
      None
    }
  }

  fn syntax(&self) -> &SyntaxNode {
    &self.syntax
  }

  fn into_syntax(self) -> SyntaxNode {
    self.syntax
  }
}
impl std::fmt::Debug for TogiJsxMemberName {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.debug_struct("TogiJsxMemberName")
      .field("object", &support::DebugSyntaxResult(self.object()))
      .field("dot_token", &support::DebugSyntaxResult(self.dot_token()))
      .field("member", &support::DebugSyntaxResult(self.member()))
      .finish()
  }
}
impl From<TogiJsxMemberName> for SyntaxNode {
  fn from(n: TogiJsxMemberName) -> SyntaxNode {
    n.syntax
  }
}
impl From<TogiJsxMemberName> for SyntaxElement {
  fn from(n: TogiJsxMemberName) -> SyntaxElement {
    n.syntax.into()
  }
}
impl AstNode for TogiJsxName {
  type Language = Language;

  const KIND_SET: SyntaxKindSet<Language> =
    SyntaxKindSet::from_raw(RawSyntaxKind(TOGI_JSX_NAME as u16));

  fn can_cast(kind: SyntaxKind) -> bool {
    kind == TOGI_JSX_NAME
  }

  fn cast(syntax: SyntaxNode) -> Option<Self> {
    if Self::can_cast(syntax.kind()) {
      Some(Self { syntax })
    } else {
      None
    }
  }

  fn syntax(&self) -> &SyntaxNode {
    &self.syntax
  }

  fn into_syntax(self) -> SyntaxNode {
    self.syntax
  }
}
impl std::fmt::Debug for TogiJsxName {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.debug_struct("TogiJsxName")
      .field(
        "value_token",
        &support::DebugSyntaxResult(self.value_token()),
      )
      .finish()
  }
}
impl From<TogiJsxName> for SyntaxNode {
  fn from(n: TogiJsxName) -> SyntaxNode {
    n.syntax
  }
}
impl From<TogiJsxName> for SyntaxElement {
  fn from(n: TogiJsxName) -> SyntaxElement {
    n.syntax.into()
  }
}
impl AstNode for TogiJsxNamespaceName {
  type Language = Language;

  const KIND_SET: SyntaxKindSet<Language> =
    SyntaxKindSet::from_raw(RawSyntaxKind(TOGI_JSX_NAMESPACE_NAME as u16));

  fn can_cast(kind: SyntaxKind) -> bool {
    kind == TOGI_JSX_NAMESPACE_NAME
  }

  fn cast(syntax: SyntaxNode) -> Option<Self> {
    if Self::can_cast(syntax.kind()) {
      Some(Self { syntax })
    } else {
      None
    }
  }

  fn syntax(&self) -> &SyntaxNode {
    &self.syntax
  }

  fn into_syntax(self) -> SyntaxNode {
    self.syntax
  }
}
impl std::fmt::Debug for TogiJsxNamespaceName {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.debug_struct("TogiJsxNamespaceName")
      .field("namespace", &support::DebugSyntaxResult(self.namespace()))
      .field(
        "colon_token",
        &support::DebugSyntaxResult(self.colon_token()),
      )
      .field("name", &support::DebugSyntaxResult(self.name()))
      .finish()
  }
}
impl From<TogiJsxNamespaceName> for SyntaxNode {
  fn from(n: TogiJsxNamespaceName) -> SyntaxNode {
    n.syntax
  }
}
impl From<TogiJsxNamespaceName> for SyntaxElement {
  fn from(n: TogiJsxNamespaceName) -> SyntaxElement {
    n.syntax.into()
  }
}
impl AstNode for TogiJsxOpeningElement {
  type Language = Language;

  const KIND_SET: SyntaxKindSet<Language> =
    SyntaxKindSet::from_raw(RawSyntaxKind(TOGI_JSX_OPENING_ELEMENT as u16));

  fn can_cast(kind: SyntaxKind) -> bool {
    kind == TOGI_JSX_OPENING_ELEMENT
  }

  fn cast(syntax: SyntaxNode) -> Option<Self> {
    if Self::can_cast(syntax.kind()) {
      Some(Self { syntax })
    } else {
      None
    }
  }

  fn syntax(&self) -> &SyntaxNode {
    &self.syntax
  }

  fn into_syntax(self) -> SyntaxNode {
    self.syntax
  }
}
impl std::fmt::Debug for TogiJsxOpeningElement {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.debug_struct("TogiJsxOpeningElement")
      .field(
        "l_angle_token",
        &support::DebugSyntaxResult(self.l_angle_token()),
      )
      .field("name", &support::DebugSyntaxResult(self.name()))
      .field("attributes", &self.attributes())
      .field(
        "r_angle_token",
        &support::DebugSyntaxResult(self.r_angle_token()),
      )
      .finish()
  }
}
impl From<TogiJsxOpeningElement> for SyntaxNode {
  fn from(n: TogiJsxOpeningElement) -> SyntaxNode {
    n.syntax
  }
}
impl From<TogiJsxOpeningElement> for SyntaxElement {
  fn from(n: TogiJsxOpeningElement) -> SyntaxElement {
    n.syntax.into()
  }
}
impl AstNode for TogiJsxOpeningFragment {
  type Language = Language;

  const KIND_SET: SyntaxKindSet<Language> =
    SyntaxKindSet::from_raw(RawSyntaxKind(TOGI_JSX_OPENING_FRAGMENT as u16));

  fn can_cast(kind: SyntaxKind) -> bool {
    kind == TOGI_JSX_OPENING_FRAGMENT
  }

  fn cast(syntax: SyntaxNode) -> Option<Self> {
    if Self::can_cast(syntax.kind()) {
      Some(Self { syntax })
    } else {
      None
    }
  }

  fn syntax(&self) -> &SyntaxNode {
    &self.syntax
  }

  fn into_syntax(self) -> SyntaxNode {
    self.syntax
  }
}
impl std::fmt::Debug for TogiJsxOpeningFragment {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.debug_struct("TogiJsxOpeningFragment")
      .field(
        "l_angle_token",
        &support::DebugSyntaxResult(self.l_angle_token()),
      )
      .field(
        "r_angle_token",
        &support::DebugSyntaxResult(self.r_angle_token()),
      )
      .finish()
  }
}
impl From<TogiJsxOpeningFragment> for SyntaxNode {
  fn from(n: TogiJsxOpeningFragment) -> SyntaxNode {
    n.syntax
  }
}
impl From<TogiJsxOpeningFragment> for SyntaxElement {
  fn from(n: TogiJsxOpeningFragment) -> SyntaxElement {
    n.syntax.into()
  }
}
impl AstNode for TogiJsxSelfClosingElementExpression {
  type Language = Language;

  const KIND_SET: SyntaxKindSet<Language> = SyntaxKindSet::from_raw(RawSyntaxKind(
    TOGI_JSX_SELF_CLOSING_ELEMENT_EXPRESSION as u16,
  ));

  fn can_cast(kind: SyntaxKind) -> bool {
    kind == TOGI_JSX_SELF_CLOSING_ELEMENT_EXPRESSION
  }

  fn cast(syntax: SyntaxNode) -> Option<Self> {
    if Self::can_cast(syntax.kind()) {
      Some(Self { syntax })
    } else {
      None
    }
  }

  fn syntax(&self) -> &SyntaxNode {
    &self.syntax
  }

  fn into_syntax(self) -> SyntaxNode {
    self.syntax
  }
}
impl std::fmt::Debug for TogiJsxSelfClosingElementExpression {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.debug_struct("TogiJsxSelfClosingElementExpression")
      .field(
        "l_angle_token",
        &support::DebugSyntaxResult(self.l_angle_token()),
      )
      .field("name", &support::DebugSyntaxResult(self.name()))
      .field("attributes", &self.attributes())
      .field(
        "slash_token",
        &support::DebugSyntaxResult(self.slash_token()),
      )
      .field(
        "r_angle_token",
        &support::DebugSyntaxResult(self.r_angle_token()),
      )
      .finish()
  }
}
impl From<TogiJsxSelfClosingElementExpression> for SyntaxNode {
  fn from(n: TogiJsxSelfClosingElementExpression) -> SyntaxNode {
    n.syntax
  }
}
impl From<TogiJsxSelfClosingElementExpression> for SyntaxElement {
  fn from(n: TogiJsxSelfClosingElementExpression) -> SyntaxElement {
    n.syntax.into()
  }
}
impl AstNode for TogiJsxSpreadAttribute {
  type Language = Language;

  const KIND_SET: SyntaxKindSet<Language> =
    SyntaxKindSet::from_raw(RawSyntaxKind(TOGI_JSX_SPREAD_ATTRIBUTE as u16));

  fn can_cast(kind: SyntaxKind) -> bool {
    kind == TOGI_JSX_SPREAD_ATTRIBUTE
  }

  fn cast(syntax: SyntaxNode) -> Option<Self> {
    if Self::can_cast(syntax.kind()) {
      Some(Self { syntax })
    } else {
      None
    }
  }

  fn syntax(&self) -> &SyntaxNode {
    &self.syntax
  }

  fn into_syntax(self) -> SyntaxNode {
    self.syntax
  }
}
impl std::fmt::Debug for TogiJsxSpreadAttribute {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.debug_struct("TogiJsxSpreadAttribute")
      .field(
        "l_curly_token",
        &support::DebugSyntaxResult(self.l_curly_token()),
      )
      .field("dot3_token", &support::DebugSyntaxResult(self.dot3_token()))
      .field("argument", &support::DebugOptionalElement(self.argument()))
      .field(
        "r_curly_token",
        &support::DebugSyntaxResult(self.r_curly_token()),
      )
      .finish()
  }
}
impl From<TogiJsxSpreadAttribute> for SyntaxNode {
  fn from(n: TogiJsxSpreadAttribute) -> SyntaxNode {
    n.syntax
  }
}
impl From<TogiJsxSpreadAttribute> for SyntaxElement {
  fn from(n: TogiJsxSpreadAttribute) -> SyntaxElement {
    n.syntax.into()
  }
}
impl AstNode for TogiJsxString {
  type Language = Language;

  const KIND_SET: SyntaxKindSet<Language> =
    SyntaxKindSet::from_raw(RawSyntaxKind(TOGI_JSX_STRING as u16));

  fn can_cast(kind: SyntaxKind) -> bool {
    kind == TOGI_JSX_STRING
  }

  fn cast(syntax: SyntaxNode) -> Option<Self> {
    if Self::can_cast(syntax.kind()) {
      Some(Self { syntax })
    } else {
      None
    }
  }

  fn syntax(&self) -> &SyntaxNode {
    &self.syntax
  }

  fn into_syntax(self) -> SyntaxNode {
    self.syntax
  }
}
impl std::fmt::Debug for TogiJsxString {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.debug_struct("TogiJsxString")
      .field(
        "value_token",
        &support::DebugSyntaxResult(self.value_token()),
      )
      .finish()
  }
}
impl From<TogiJsxString> for SyntaxNode {
  fn from(n: TogiJsxString) -> SyntaxNode {
    n.syntax
  }
}
impl From<TogiJsxString> for SyntaxElement {
  fn from(n: TogiJsxString) -> SyntaxElement {
    n.syntax.into()
  }
}
impl AstNode for TogiJsxText {
  type Language = Language;

  const KIND_SET: SyntaxKindSet<Language> =
    SyntaxKindSet::from_raw(RawSyntaxKind(TOGI_JSX_TEXT as u16));

  fn can_cast(kind: SyntaxKind) -> bool {
    kind == TOGI_JSX_TEXT
  }

  fn cast(syntax: SyntaxNode) -> Option<Self> {
    if Self::can_cast(syntax.kind()) {
      Some(Self { syntax })
    } else {
      None
    }
  }

  fn syntax(&self) -> &SyntaxNode {
    &self.syntax
  }

  fn into_syntax(self) -> SyntaxNode {
    self.syntax
  }
}
impl std::fmt::Debug for TogiJsxText {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.debug_struct("TogiJsxText")
      .field(
        "value_token",
        &support::DebugSyntaxResult(self.value_token()),
      )
      .finish()
  }
}
impl From<TogiJsxText> for SyntaxNode {
  fn from(n: TogiJsxText) -> SyntaxNode {
    n.syntax
  }
}
impl From<TogiJsxText> for SyntaxElement {
  fn from(n: TogiJsxText) -> SyntaxElement {
    n.syntax.into()
  }
}
impl AstNode for TogiLetCondition {
  type Language = Language;

  const KIND_SET: SyntaxKindSet<Language> =
    SyntaxKindSet::from_raw(RawSyntaxKind(TOGI_LET_CONDITION as u16));

  fn can_cast(kind: SyntaxKind) -> bool {
    kind == TOGI_LET_CONDITION
  }

  fn cast(syntax: SyntaxNode) -> Option<Self> {
    if Self::can_cast(syntax.kind()) {
      Some(Self { syntax })
    } else {
      None
    }
  }

  fn syntax(&self) -> &SyntaxNode {
    &self.syntax
  }

  fn into_syntax(self) -> SyntaxNode {
    self.syntax
  }
}
impl std::fmt::Debug for TogiLetCondition {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.debug_struct("TogiLetCondition")
      .field("let_token", &support::DebugSyntaxResult(self.let_token()))
      .field("pattern", &support::DebugSyntaxResult(self.pattern()))
      .field("eq_token", &support::DebugSyntaxResult(self.eq_token()))
      .field("expression", &support::DebugSyntaxResult(self.expression()))
      .finish()
  }
}
impl From<TogiLetCondition> for SyntaxNode {
  fn from(n: TogiLetCondition) -> SyntaxNode {
    n.syntax
  }
}
impl From<TogiLetCondition> for SyntaxElement {
  fn from(n: TogiLetCondition) -> SyntaxElement {
    n.syntax.into()
  }
}
impl AstNode for TogiLetElseClause {
  type Language = Language;

  const KIND_SET: SyntaxKindSet<Language> =
    SyntaxKindSet::from_raw(RawSyntaxKind(TOGI_LET_ELSE_CLAUSE as u16));

  fn can_cast(kind: SyntaxKind) -> bool {
    kind == TOGI_LET_ELSE_CLAUSE
  }

  fn cast(syntax: SyntaxNode) -> Option<Self> {
    if Self::can_cast(syntax.kind()) {
      Some(Self { syntax })
    } else {
      None
    }
  }

  fn syntax(&self) -> &SyntaxNode {
    &self.syntax
  }

  fn into_syntax(self) -> SyntaxNode {
    self.syntax
  }
}
impl std::fmt::Debug for TogiLetElseClause {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.debug_struct("TogiLetElseClause")
      .field("else_token", &support::DebugSyntaxResult(self.else_token()))
      .field("body", &support::DebugSyntaxResult(self.body()))
      .finish()
  }
}
impl From<TogiLetElseClause> for SyntaxNode {
  fn from(n: TogiLetElseClause) -> SyntaxNode {
    n.syntax
  }
}
impl From<TogiLetElseClause> for SyntaxElement {
  fn from(n: TogiLetElseClause) -> SyntaxElement {
    n.syntax.into()
  }
}
impl AstNode for TogiLetStatement {
  type Language = Language;

  const KIND_SET: SyntaxKindSet<Language> =
    SyntaxKindSet::from_raw(RawSyntaxKind(TOGI_LET_STATEMENT as u16));

  fn can_cast(kind: SyntaxKind) -> bool {
    kind == TOGI_LET_STATEMENT
  }

  fn cast(syntax: SyntaxNode) -> Option<Self> {
    if Self::can_cast(syntax.kind()) {
      Some(Self { syntax })
    } else {
      None
    }
  }

  fn syntax(&self) -> &SyntaxNode {
    &self.syntax
  }

  fn into_syntax(self) -> SyntaxNode {
    self.syntax
  }
}
impl std::fmt::Debug for TogiLetStatement {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.debug_struct("TogiLetStatement")
      .field("let_token", &support::DebugSyntaxResult(self.let_token()))
      .field("pattern", &support::DebugSyntaxResult(self.pattern()))
      .field(
        "type_annotation",
        &support::DebugOptionalElement(self.type_annotation()),
      )
      .field("eq_token", &support::DebugSyntaxResult(self.eq_token()))
      .field(
        "initializer",
        &support::DebugSyntaxResult(self.initializer()),
      )
      .field(
        "else_clause",
        &support::DebugOptionalElement(self.else_clause()),
      )
      .finish()
  }
}
impl From<TogiLetStatement> for SyntaxNode {
  fn from(n: TogiLetStatement) -> SyntaxNode {
    n.syntax
  }
}
impl From<TogiLetStatement> for SyntaxElement {
  fn from(n: TogiLetStatement) -> SyntaxElement {
    n.syntax.into()
  }
}
impl AstNode for TogiMemberExpression {
  type Language = Language;

  const KIND_SET: SyntaxKindSet<Language> =
    SyntaxKindSet::from_raw(RawSyntaxKind(TOGI_MEMBER_EXPRESSION as u16));

  fn can_cast(kind: SyntaxKind) -> bool {
    kind == TOGI_MEMBER_EXPRESSION
  }

  fn cast(syntax: SyntaxNode) -> Option<Self> {
    if Self::can_cast(syntax.kind()) {
      Some(Self { syntax })
    } else {
      None
    }
  }

  fn syntax(&self) -> &SyntaxNode {
    &self.syntax
  }

  fn into_syntax(self) -> SyntaxNode {
    self.syntax
  }
}
impl std::fmt::Debug for TogiMemberExpression {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.debug_struct("TogiMemberExpression")
      .field("object", &support::DebugSyntaxResult(self.object()))
      .field("dot_token", &support::DebugSyntaxResult(self.dot_token()))
      .field("member", &support::DebugSyntaxResult(self.member()))
      .field(
        "type_arguments",
        &support::DebugOptionalElement(self.type_arguments()),
      )
      .finish()
  }
}
impl From<TogiMemberExpression> for SyntaxNode {
  fn from(n: TogiMemberExpression) -> SyntaxNode {
    n.syntax
  }
}
impl From<TogiMemberExpression> for SyntaxElement {
  fn from(n: TogiMemberExpression) -> SyntaxElement {
    n.syntax.into()
  }
}
impl AstNode for TogiModule {
  type Language = Language;

  const KIND_SET: SyntaxKindSet<Language> =
    SyntaxKindSet::from_raw(RawSyntaxKind(TOGI_MODULE as u16));

  fn can_cast(kind: SyntaxKind) -> bool {
    kind == TOGI_MODULE
  }

  fn cast(syntax: SyntaxNode) -> Option<Self> {
    if Self::can_cast(syntax.kind()) {
      Some(Self { syntax })
    } else {
      None
    }
  }

  fn syntax(&self) -> &SyntaxNode {
    &self.syntax
  }

  fn into_syntax(self) -> SyntaxNode {
    self.syntax
  }
}
impl std::fmt::Debug for TogiModule {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.debug_struct("TogiModule")
      .field("items", &self.items())
      .field("eof_token", &support::DebugSyntaxResult(self.eof_token()))
      .finish()
  }
}
impl From<TogiModule> for SyntaxNode {
  fn from(n: TogiModule) -> SyntaxNode {
    n.syntax
  }
}
impl From<TogiModule> for SyntaxElement {
  fn from(n: TogiModule) -> SyntaxElement {
    n.syntax.into()
  }
}
impl AstNode for TogiName {
  type Language = Language;

  const KIND_SET: SyntaxKindSet<Language> =
    SyntaxKindSet::from_raw(RawSyntaxKind(TOGI_NAME as u16));

  fn can_cast(kind: SyntaxKind) -> bool {
    kind == TOGI_NAME
  }

  fn cast(syntax: SyntaxNode) -> Option<Self> {
    if Self::can_cast(syntax.kind()) {
      Some(Self { syntax })
    } else {
      None
    }
  }

  fn syntax(&self) -> &SyntaxNode {
    &self.syntax
  }

  fn into_syntax(self) -> SyntaxNode {
    self.syntax
  }
}
impl std::fmt::Debug for TogiName {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.debug_struct("TogiName")
      .field(
        "value_token",
        &support::DebugSyntaxResult(self.value_token()),
      )
      .finish()
  }
}
impl From<TogiName> for SyntaxNode {
  fn from(n: TogiName) -> SyntaxNode {
    n.syntax
  }
}
impl From<TogiName> for SyntaxElement {
  fn from(n: TogiName) -> SyntaxElement {
    n.syntax.into()
  }
}
impl AstNode for TogiNamedArgument {
  type Language = Language;

  const KIND_SET: SyntaxKindSet<Language> =
    SyntaxKindSet::from_raw(RawSyntaxKind(TOGI_NAMED_ARGUMENT as u16));

  fn can_cast(kind: SyntaxKind) -> bool {
    kind == TOGI_NAMED_ARGUMENT
  }

  fn cast(syntax: SyntaxNode) -> Option<Self> {
    if Self::can_cast(syntax.kind()) {
      Some(Self { syntax })
    } else {
      None
    }
  }

  fn syntax(&self) -> &SyntaxNode {
    &self.syntax
  }

  fn into_syntax(self) -> SyntaxNode {
    self.syntax
  }
}
impl std::fmt::Debug for TogiNamedArgument {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.debug_struct("TogiNamedArgument")
      .field("name", &support::DebugSyntaxResult(self.name()))
      .field(
        "colon_token",
        &support::DebugSyntaxResult(self.colon_token()),
      )
      .field("value", &support::DebugSyntaxResult(self.value()))
      .finish()
  }
}
impl From<TogiNamedArgument> for SyntaxNode {
  fn from(n: TogiNamedArgument) -> SyntaxNode {
    n.syntax
  }
}
impl From<TogiNamedArgument> for SyntaxElement {
  fn from(n: TogiNamedArgument) -> SyntaxElement {
    n.syntax.into()
  }
}
impl AstNode for TogiNewExpression {
  type Language = Language;

  const KIND_SET: SyntaxKindSet<Language> =
    SyntaxKindSet::from_raw(RawSyntaxKind(TOGI_NEW_EXPRESSION as u16));

  fn can_cast(kind: SyntaxKind) -> bool {
    kind == TOGI_NEW_EXPRESSION
  }

  fn cast(syntax: SyntaxNode) -> Option<Self> {
    if Self::can_cast(syntax.kind()) {
      Some(Self { syntax })
    } else {
      None
    }
  }

  fn syntax(&self) -> &SyntaxNode {
    &self.syntax
  }

  fn into_syntax(self) -> SyntaxNode {
    self.syntax
  }
}
impl std::fmt::Debug for TogiNewExpression {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.debug_struct("TogiNewExpression")
      .field("new_token", &support::DebugSyntaxResult(self.new_token()))
      .field("callee", &support::DebugSyntaxResult(self.callee()))
      .field("arguments", &support::DebugSyntaxResult(self.arguments()))
      .finish()
  }
}
impl From<TogiNewExpression> for SyntaxNode {
  fn from(n: TogiNewExpression) -> SyntaxNode {
    n.syntax
  }
}
impl From<TogiNewExpression> for SyntaxElement {
  fn from(n: TogiNewExpression) -> SyntaxElement {
    n.syntax.into()
  }
}
impl AstNode for TogiNumberLiteralExpression {
  type Language = Language;

  const KIND_SET: SyntaxKindSet<Language> =
    SyntaxKindSet::from_raw(RawSyntaxKind(TOGI_NUMBER_LITERAL_EXPRESSION as u16));

  fn can_cast(kind: SyntaxKind) -> bool {
    kind == TOGI_NUMBER_LITERAL_EXPRESSION
  }

  fn cast(syntax: SyntaxNode) -> Option<Self> {
    if Self::can_cast(syntax.kind()) {
      Some(Self { syntax })
    } else {
      None
    }
  }

  fn syntax(&self) -> &SyntaxNode {
    &self.syntax
  }

  fn into_syntax(self) -> SyntaxNode {
    self.syntax
  }
}
impl std::fmt::Debug for TogiNumberLiteralExpression {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.debug_struct("TogiNumberLiteralExpression")
      .field(
        "value_token",
        &support::DebugSyntaxResult(self.value_token()),
      )
      .finish()
  }
}
impl From<TogiNumberLiteralExpression> for SyntaxNode {
  fn from(n: TogiNumberLiteralExpression) -> SyntaxNode {
    n.syntax
  }
}
impl From<TogiNumberLiteralExpression> for SyntaxElement {
  fn from(n: TogiNumberLiteralExpression) -> SyntaxElement {
    n.syntax.into()
  }
}
impl AstNode for TogiParameter {
  type Language = Language;

  const KIND_SET: SyntaxKindSet<Language> =
    SyntaxKindSet::from_raw(RawSyntaxKind(TOGI_PARAMETER as u16));

  fn can_cast(kind: SyntaxKind) -> bool {
    kind == TOGI_PARAMETER
  }

  fn cast(syntax: SyntaxNode) -> Option<Self> {
    if Self::can_cast(syntax.kind()) {
      Some(Self { syntax })
    } else {
      None
    }
  }

  fn syntax(&self) -> &SyntaxNode {
    &self.syntax
  }

  fn into_syntax(self) -> SyntaxNode {
    self.syntax
  }
}
impl std::fmt::Debug for TogiParameter {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.debug_struct("TogiParameter")
      .field("name", &support::DebugSyntaxResult(self.name()))
      .field(
        "type_annotation",
        &support::DebugOptionalElement(self.type_annotation()),
      )
      .finish()
  }
}
impl From<TogiParameter> for SyntaxNode {
  fn from(n: TogiParameter) -> SyntaxNode {
    n.syntax
  }
}
impl From<TogiParameter> for SyntaxElement {
  fn from(n: TogiParameter) -> SyntaxElement {
    n.syntax.into()
  }
}
impl AstNode for TogiParameters {
  type Language = Language;

  const KIND_SET: SyntaxKindSet<Language> =
    SyntaxKindSet::from_raw(RawSyntaxKind(TOGI_PARAMETERS as u16));

  fn can_cast(kind: SyntaxKind) -> bool {
    kind == TOGI_PARAMETERS
  }

  fn cast(syntax: SyntaxNode) -> Option<Self> {
    if Self::can_cast(syntax.kind()) {
      Some(Self { syntax })
    } else {
      None
    }
  }

  fn syntax(&self) -> &SyntaxNode {
    &self.syntax
  }

  fn into_syntax(self) -> SyntaxNode {
    self.syntax
  }
}
impl std::fmt::Debug for TogiParameters {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.debug_struct("TogiParameters")
      .field(
        "l_paren_token",
        &support::DebugSyntaxResult(self.l_paren_token()),
      )
      .field("items", &self.items())
      .field(
        "r_paren_token",
        &support::DebugSyntaxResult(self.r_paren_token()),
      )
      .finish()
  }
}
impl From<TogiParameters> for SyntaxNode {
  fn from(n: TogiParameters) -> SyntaxNode {
    n.syntax
  }
}
impl From<TogiParameters> for SyntaxElement {
  fn from(n: TogiParameters) -> SyntaxElement {
    n.syntax.into()
  }
}
impl AstNode for TogiParenthesizedExpression {
  type Language = Language;

  const KIND_SET: SyntaxKindSet<Language> =
    SyntaxKindSet::from_raw(RawSyntaxKind(TOGI_PARENTHESIZED_EXPRESSION as u16));

  fn can_cast(kind: SyntaxKind) -> bool {
    kind == TOGI_PARENTHESIZED_EXPRESSION
  }

  fn cast(syntax: SyntaxNode) -> Option<Self> {
    if Self::can_cast(syntax.kind()) {
      Some(Self { syntax })
    } else {
      None
    }
  }

  fn syntax(&self) -> &SyntaxNode {
    &self.syntax
  }

  fn into_syntax(self) -> SyntaxNode {
    self.syntax
  }
}
impl std::fmt::Debug for TogiParenthesizedExpression {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.debug_struct("TogiParenthesizedExpression")
      .field(
        "l_paren_token",
        &support::DebugSyntaxResult(self.l_paren_token()),
      )
      .field("expression", &support::DebugSyntaxResult(self.expression()))
      .field(
        "r_paren_token",
        &support::DebugSyntaxResult(self.r_paren_token()),
      )
      .finish()
  }
}
impl From<TogiParenthesizedExpression> for SyntaxNode {
  fn from(n: TogiParenthesizedExpression) -> SyntaxNode {
    n.syntax
  }
}
impl From<TogiParenthesizedExpression> for SyntaxElement {
  fn from(n: TogiParenthesizedExpression) -> SyntaxElement {
    n.syntax.into()
  }
}
impl AstNode for TogiPathExpression {
  type Language = Language;

  const KIND_SET: SyntaxKindSet<Language> =
    SyntaxKindSet::from_raw(RawSyntaxKind(TOGI_PATH_EXPRESSION as u16));

  fn can_cast(kind: SyntaxKind) -> bool {
    kind == TOGI_PATH_EXPRESSION
  }

  fn cast(syntax: SyntaxNode) -> Option<Self> {
    if Self::can_cast(syntax.kind()) {
      Some(Self { syntax })
    } else {
      None
    }
  }

  fn syntax(&self) -> &SyntaxNode {
    &self.syntax
  }

  fn into_syntax(self) -> SyntaxNode {
    self.syntax
  }
}
impl std::fmt::Debug for TogiPathExpression {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.debug_struct("TogiPathExpression")
      .field("segments", &self.segments())
      .field(
        "type_arguments",
        &support::DebugOptionalElement(self.type_arguments()),
      )
      .finish()
  }
}
impl From<TogiPathExpression> for SyntaxNode {
  fn from(n: TogiPathExpression) -> SyntaxNode {
    n.syntax
  }
}
impl From<TogiPathExpression> for SyntaxElement {
  fn from(n: TogiPathExpression) -> SyntaxElement {
    n.syntax.into()
  }
}
impl AstNode for TogiPipeExpression {
  type Language = Language;

  const KIND_SET: SyntaxKindSet<Language> =
    SyntaxKindSet::from_raw(RawSyntaxKind(TOGI_PIPE_EXPRESSION as u16));

  fn can_cast(kind: SyntaxKind) -> bool {
    kind == TOGI_PIPE_EXPRESSION
  }

  fn cast(syntax: SyntaxNode) -> Option<Self> {
    if Self::can_cast(syntax.kind()) {
      Some(Self { syntax })
    } else {
      None
    }
  }

  fn syntax(&self) -> &SyntaxNode {
    &self.syntax
  }

  fn into_syntax(self) -> SyntaxNode {
    self.syntax
  }
}
impl std::fmt::Debug for TogiPipeExpression {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.debug_struct("TogiPipeExpression")
      .field("left", &support::DebugSyntaxResult(self.left()))
      .field(
        "pipe_gt_token",
        &support::DebugSyntaxResult(self.pipe_gt_token()),
      )
      .field("right", &support::DebugSyntaxResult(self.right()))
      .finish()
  }
}
impl From<TogiPipeExpression> for SyntaxNode {
  fn from(n: TogiPipeExpression) -> SyntaxNode {
    n.syntax
  }
}
impl From<TogiPipeExpression> for SyntaxElement {
  fn from(n: TogiPipeExpression) -> SyntaxElement {
    n.syntax.into()
  }
}
impl AstNode for TogiPropagateExpression {
  type Language = Language;

  const KIND_SET: SyntaxKindSet<Language> =
    SyntaxKindSet::from_raw(RawSyntaxKind(TOGI_PROPAGATE_EXPRESSION as u16));

  fn can_cast(kind: SyntaxKind) -> bool {
    kind == TOGI_PROPAGATE_EXPRESSION
  }

  fn cast(syntax: SyntaxNode) -> Option<Self> {
    if Self::can_cast(syntax.kind()) {
      Some(Self { syntax })
    } else {
      None
    }
  }

  fn syntax(&self) -> &SyntaxNode {
    &self.syntax
  }

  fn into_syntax(self) -> SyntaxNode {
    self.syntax
  }
}
impl std::fmt::Debug for TogiPropagateExpression {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.debug_struct("TogiPropagateExpression")
      .field("argument", &support::DebugSyntaxResult(self.argument()))
      .field(
        "question_token",
        &support::DebugSyntaxResult(self.question_token()),
      )
      .finish()
  }
}
impl From<TogiPropagateExpression> for SyntaxNode {
  fn from(n: TogiPropagateExpression) -> SyntaxNode {
    n.syntax
  }
}
impl From<TogiPropagateExpression> for SyntaxElement {
  fn from(n: TogiPropagateExpression) -> SyntaxElement {
    n.syntax.into()
  }
}
impl AstNode for TogiRangeExpression {
  type Language = Language;

  const KIND_SET: SyntaxKindSet<Language> =
    SyntaxKindSet::from_raw(RawSyntaxKind(TOGI_RANGE_EXPRESSION as u16));

  fn can_cast(kind: SyntaxKind) -> bool {
    kind == TOGI_RANGE_EXPRESSION
  }

  fn cast(syntax: SyntaxNode) -> Option<Self> {
    if Self::can_cast(syntax.kind()) {
      Some(Self { syntax })
    } else {
      None
    }
  }

  fn syntax(&self) -> &SyntaxNode {
    &self.syntax
  }

  fn into_syntax(self) -> SyntaxNode {
    self.syntax
  }
}
impl std::fmt::Debug for TogiRangeExpression {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.debug_struct("TogiRangeExpression")
      .field("start", &support::DebugSyntaxResult(self.start()))
      .field("dot2_token", &support::DebugSyntaxResult(self.dot2_token()))
      .field("end", &support::DebugSyntaxResult(self.end()))
      .finish()
  }
}
impl From<TogiRangeExpression> for SyntaxNode {
  fn from(n: TogiRangeExpression) -> SyntaxNode {
    n.syntax
  }
}
impl From<TogiRangeExpression> for SyntaxElement {
  fn from(n: TogiRangeExpression) -> SyntaxElement {
    n.syntax.into()
  }
}
impl AstNode for TogiRecordExpression {
  type Language = Language;

  const KIND_SET: SyntaxKindSet<Language> =
    SyntaxKindSet::from_raw(RawSyntaxKind(TOGI_RECORD_EXPRESSION as u16));

  fn can_cast(kind: SyntaxKind) -> bool {
    kind == TOGI_RECORD_EXPRESSION
  }

  fn cast(syntax: SyntaxNode) -> Option<Self> {
    if Self::can_cast(syntax.kind()) {
      Some(Self { syntax })
    } else {
      None
    }
  }

  fn syntax(&self) -> &SyntaxNode {
    &self.syntax
  }

  fn into_syntax(self) -> SyntaxNode {
    self.syntax
  }
}
impl std::fmt::Debug for TogiRecordExpression {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.debug_struct("TogiRecordExpression")
      .field(
        "l_curly_token",
        &support::DebugSyntaxResult(self.l_curly_token()),
      )
      .field("members", &self.members())
      .field(
        "r_curly_token",
        &support::DebugSyntaxResult(self.r_curly_token()),
      )
      .finish()
  }
}
impl From<TogiRecordExpression> for SyntaxNode {
  fn from(n: TogiRecordExpression) -> SyntaxNode {
    n.syntax
  }
}
impl From<TogiRecordExpression> for SyntaxElement {
  fn from(n: TogiRecordExpression) -> SyntaxElement {
    n.syntax.into()
  }
}
impl AstNode for TogiRecordField {
  type Language = Language;

  const KIND_SET: SyntaxKindSet<Language> =
    SyntaxKindSet::from_raw(RawSyntaxKind(TOGI_RECORD_FIELD as u16));

  fn can_cast(kind: SyntaxKind) -> bool {
    kind == TOGI_RECORD_FIELD
  }

  fn cast(syntax: SyntaxNode) -> Option<Self> {
    if Self::can_cast(syntax.kind()) {
      Some(Self { syntax })
    } else {
      None
    }
  }

  fn syntax(&self) -> &SyntaxNode {
    &self.syntax
  }

  fn into_syntax(self) -> SyntaxNode {
    self.syntax
  }
}
impl std::fmt::Debug for TogiRecordField {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.debug_struct("TogiRecordField")
      .field("key", &support::DebugSyntaxResult(self.key()))
      .field(
        "colon_token",
        &support::DebugSyntaxResult(self.colon_token()),
      )
      .field("value", &support::DebugSyntaxResult(self.value()))
      .finish()
  }
}
impl From<TogiRecordField> for SyntaxNode {
  fn from(n: TogiRecordField) -> SyntaxNode {
    n.syntax
  }
}
impl From<TogiRecordField> for SyntaxElement {
  fn from(n: TogiRecordField) -> SyntaxElement {
    n.syntax.into()
  }
}
impl AstNode for TogiReferenceType {
  type Language = Language;

  const KIND_SET: SyntaxKindSet<Language> =
    SyntaxKindSet::from_raw(RawSyntaxKind(TOGI_REFERENCE_TYPE as u16));

  fn can_cast(kind: SyntaxKind) -> bool {
    kind == TOGI_REFERENCE_TYPE
  }

  fn cast(syntax: SyntaxNode) -> Option<Self> {
    if Self::can_cast(syntax.kind()) {
      Some(Self { syntax })
    } else {
      None
    }
  }

  fn syntax(&self) -> &SyntaxNode {
    &self.syntax
  }

  fn into_syntax(self) -> SyntaxNode {
    self.syntax
  }
}
impl std::fmt::Debug for TogiReferenceType {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.debug_struct("TogiReferenceType")
      .field("names", &self.names())
      .field(
        "type_arguments",
        &support::DebugOptionalElement(self.type_arguments()),
      )
      .finish()
  }
}
impl From<TogiReferenceType> for SyntaxNode {
  fn from(n: TogiReferenceType) -> SyntaxNode {
    n.syntax
  }
}
impl From<TogiReferenceType> for SyntaxElement {
  fn from(n: TogiReferenceType) -> SyntaxElement {
    n.syntax.into()
  }
}
impl AstNode for TogiReturnStatement {
  type Language = Language;

  const KIND_SET: SyntaxKindSet<Language> =
    SyntaxKindSet::from_raw(RawSyntaxKind(TOGI_RETURN_STATEMENT as u16));

  fn can_cast(kind: SyntaxKind) -> bool {
    kind == TOGI_RETURN_STATEMENT
  }

  fn cast(syntax: SyntaxNode) -> Option<Self> {
    if Self::can_cast(syntax.kind()) {
      Some(Self { syntax })
    } else {
      None
    }
  }

  fn syntax(&self) -> &SyntaxNode {
    &self.syntax
  }

  fn into_syntax(self) -> SyntaxNode {
    self.syntax
  }
}
impl std::fmt::Debug for TogiReturnStatement {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.debug_struct("TogiReturnStatement")
      .field(
        "return_token",
        &support::DebugSyntaxResult(self.return_token()),
      )
      .field("value", &support::DebugOptionalElement(self.value()))
      .finish()
  }
}
impl From<TogiReturnStatement> for SyntaxNode {
  fn from(n: TogiReturnStatement) -> SyntaxNode {
    n.syntax
  }
}
impl From<TogiReturnStatement> for SyntaxElement {
  fn from(n: TogiReturnStatement) -> SyntaxElement {
    n.syntax.into()
  }
}
impl AstNode for TogiSelf {
  type Language = Language;

  const KIND_SET: SyntaxKindSet<Language> =
    SyntaxKindSet::from_raw(RawSyntaxKind(TOGI_SELF as u16));

  fn can_cast(kind: SyntaxKind) -> bool {
    kind == TOGI_SELF
  }

  fn cast(syntax: SyntaxNode) -> Option<Self> {
    if Self::can_cast(syntax.kind()) {
      Some(Self { syntax })
    } else {
      None
    }
  }

  fn syntax(&self) -> &SyntaxNode {
    &self.syntax
  }

  fn into_syntax(self) -> SyntaxNode {
    self.syntax
  }
}
impl std::fmt::Debug for TogiSelf {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.debug_struct("TogiSelf")
      .field("self_token", &support::DebugSyntaxResult(self.self_token()))
      .finish()
  }
}
impl From<TogiSelf> for SyntaxNode {
  fn from(n: TogiSelf) -> SyntaxNode {
    n.syntax
  }
}
impl From<TogiSelf> for SyntaxElement {
  fn from(n: TogiSelf) -> SyntaxElement {
    n.syntax.into()
  }
}
impl AstNode for TogiShorthandRecordField {
  type Language = Language;

  const KIND_SET: SyntaxKindSet<Language> =
    SyntaxKindSet::from_raw(RawSyntaxKind(TOGI_SHORTHAND_RECORD_FIELD as u16));

  fn can_cast(kind: SyntaxKind) -> bool {
    kind == TOGI_SHORTHAND_RECORD_FIELD
  }

  fn cast(syntax: SyntaxNode) -> Option<Self> {
    if Self::can_cast(syntax.kind()) {
      Some(Self { syntax })
    } else {
      None
    }
  }

  fn syntax(&self) -> &SyntaxNode {
    &self.syntax
  }

  fn into_syntax(self) -> SyntaxNode {
    self.syntax
  }
}
impl std::fmt::Debug for TogiShorthandRecordField {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.debug_struct("TogiShorthandRecordField")
      .field("name", &support::DebugSyntaxResult(self.name()))
      .finish()
  }
}
impl From<TogiShorthandRecordField> for SyntaxNode {
  fn from(n: TogiShorthandRecordField) -> SyntaxNode {
    n.syntax
  }
}
impl From<TogiShorthandRecordField> for SyntaxElement {
  fn from(n: TogiShorthandRecordField) -> SyntaxElement {
    n.syntax.into()
  }
}
impl AstNode for TogiStringLiteralExpression {
  type Language = Language;

  const KIND_SET: SyntaxKindSet<Language> =
    SyntaxKindSet::from_raw(RawSyntaxKind(TOGI_STRING_LITERAL_EXPRESSION as u16));

  fn can_cast(kind: SyntaxKind) -> bool {
    kind == TOGI_STRING_LITERAL_EXPRESSION
  }

  fn cast(syntax: SyntaxNode) -> Option<Self> {
    if Self::can_cast(syntax.kind()) {
      Some(Self { syntax })
    } else {
      None
    }
  }

  fn syntax(&self) -> &SyntaxNode {
    &self.syntax
  }

  fn into_syntax(self) -> SyntaxNode {
    self.syntax
  }
}
impl std::fmt::Debug for TogiStringLiteralExpression {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.debug_struct("TogiStringLiteralExpression")
      .field(
        "value_token",
        &support::DebugSyntaxResult(self.value_token()),
      )
      .finish()
  }
}
impl From<TogiStringLiteralExpression> for SyntaxNode {
  fn from(n: TogiStringLiteralExpression) -> SyntaxNode {
    n.syntax
  }
}
impl From<TogiStringLiteralExpression> for SyntaxElement {
  fn from(n: TogiStringLiteralExpression) -> SyntaxElement {
    n.syntax.into()
  }
}
impl AstNode for TogiTemplateElement {
  type Language = Language;

  const KIND_SET: SyntaxKindSet<Language> =
    SyntaxKindSet::from_raw(RawSyntaxKind(TOGI_TEMPLATE_ELEMENT as u16));

  fn can_cast(kind: SyntaxKind) -> bool {
    kind == TOGI_TEMPLATE_ELEMENT
  }

  fn cast(syntax: SyntaxNode) -> Option<Self> {
    if Self::can_cast(syntax.kind()) {
      Some(Self { syntax })
    } else {
      None
    }
  }

  fn syntax(&self) -> &SyntaxNode {
    &self.syntax
  }

  fn into_syntax(self) -> SyntaxNode {
    self.syntax
  }
}
impl std::fmt::Debug for TogiTemplateElement {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.debug_struct("TogiTemplateElement")
      .field("expression", &support::DebugSyntaxResult(self.expression()))
      .field("chunk", &support::DebugSyntaxResult(self.chunk()))
      .finish()
  }
}
impl From<TogiTemplateElement> for SyntaxNode {
  fn from(n: TogiTemplateElement) -> SyntaxNode {
    n.syntax
  }
}
impl From<TogiTemplateElement> for SyntaxElement {
  fn from(n: TogiTemplateElement) -> SyntaxElement {
    n.syntax.into()
  }
}
impl AstNode for TogiTemplateExpression {
  type Language = Language;

  const KIND_SET: SyntaxKindSet<Language> =
    SyntaxKindSet::from_raw(RawSyntaxKind(TOGI_TEMPLATE_EXPRESSION as u16));

  fn can_cast(kind: SyntaxKind) -> bool {
    kind == TOGI_TEMPLATE_EXPRESSION
  }

  fn cast(syntax: SyntaxNode) -> Option<Self> {
    if Self::can_cast(syntax.kind()) {
      Some(Self { syntax })
    } else {
      None
    }
  }

  fn syntax(&self) -> &SyntaxNode {
    &self.syntax
  }

  fn into_syntax(self) -> SyntaxNode {
    self.syntax
  }
}
impl std::fmt::Debug for TogiTemplateExpression {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.debug_struct("TogiTemplateExpression")
      .field("head_token", &support::DebugSyntaxResult(self.head_token()))
      .field("elements", &self.elements())
      .finish()
  }
}
impl From<TogiTemplateExpression> for SyntaxNode {
  fn from(n: TogiTemplateExpression) -> SyntaxNode {
    n.syntax
  }
}
impl From<TogiTemplateExpression> for SyntaxElement {
  fn from(n: TogiTemplateExpression) -> SyntaxElement {
    n.syntax.into()
  }
}
impl AstNode for TogiTryExpression {
  type Language = Language;

  const KIND_SET: SyntaxKindSet<Language> =
    SyntaxKindSet::from_raw(RawSyntaxKind(TOGI_TRY_EXPRESSION as u16));

  fn can_cast(kind: SyntaxKind) -> bool {
    kind == TOGI_TRY_EXPRESSION
  }

  fn cast(syntax: SyntaxNode) -> Option<Self> {
    if Self::can_cast(syntax.kind()) {
      Some(Self { syntax })
    } else {
      None
    }
  }

  fn syntax(&self) -> &SyntaxNode {
    &self.syntax
  }

  fn into_syntax(self) -> SyntaxNode {
    self.syntax
  }
}
impl std::fmt::Debug for TogiTryExpression {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.debug_struct("TogiTryExpression")
      .field("argument", &support::DebugSyntaxResult(self.argument()))
      .field("dot_token", &support::DebugSyntaxResult(self.dot_token()))
      .field("try_token", &support::DebugSyntaxResult(self.try_token()))
      .finish()
  }
}
impl From<TogiTryExpression> for SyntaxNode {
  fn from(n: TogiTryExpression) -> SyntaxNode {
    n.syntax
  }
}
impl From<TogiTryExpression> for SyntaxElement {
  fn from(n: TogiTryExpression) -> SyntaxElement {
    n.syntax.into()
  }
}
impl AstNode for TogiTupleExpression {
  type Language = Language;

  const KIND_SET: SyntaxKindSet<Language> =
    SyntaxKindSet::from_raw(RawSyntaxKind(TOGI_TUPLE_EXPRESSION as u16));

  fn can_cast(kind: SyntaxKind) -> bool {
    kind == TOGI_TUPLE_EXPRESSION
  }

  fn cast(syntax: SyntaxNode) -> Option<Self> {
    if Self::can_cast(syntax.kind()) {
      Some(Self { syntax })
    } else {
      None
    }
  }

  fn syntax(&self) -> &SyntaxNode {
    &self.syntax
  }

  fn into_syntax(self) -> SyntaxNode {
    self.syntax
  }
}
impl std::fmt::Debug for TogiTupleExpression {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.debug_struct("TogiTupleExpression")
      .field(
        "l_paren_token",
        &support::DebugSyntaxResult(self.l_paren_token()),
      )
      .field("elements", &self.elements())
      .field(
        "r_paren_token",
        &support::DebugSyntaxResult(self.r_paren_token()),
      )
      .finish()
  }
}
impl From<TogiTupleExpression> for SyntaxNode {
  fn from(n: TogiTupleExpression) -> SyntaxNode {
    n.syntax
  }
}
impl From<TogiTupleExpression> for SyntaxElement {
  fn from(n: TogiTupleExpression) -> SyntaxElement {
    n.syntax.into()
  }
}
impl AstNode for TogiTuplePattern {
  type Language = Language;

  const KIND_SET: SyntaxKindSet<Language> =
    SyntaxKindSet::from_raw(RawSyntaxKind(TOGI_TUPLE_PATTERN as u16));

  fn can_cast(kind: SyntaxKind) -> bool {
    kind == TOGI_TUPLE_PATTERN
  }

  fn cast(syntax: SyntaxNode) -> Option<Self> {
    if Self::can_cast(syntax.kind()) {
      Some(Self { syntax })
    } else {
      None
    }
  }

  fn syntax(&self) -> &SyntaxNode {
    &self.syntax
  }

  fn into_syntax(self) -> SyntaxNode {
    self.syntax
  }
}
impl std::fmt::Debug for TogiTuplePattern {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.debug_struct("TogiTuplePattern")
      .field(
        "l_paren_token",
        &support::DebugSyntaxResult(self.l_paren_token()),
      )
      .field("elements", &self.elements())
      .field(
        "r_paren_token",
        &support::DebugSyntaxResult(self.r_paren_token()),
      )
      .finish()
  }
}
impl From<TogiTuplePattern> for SyntaxNode {
  fn from(n: TogiTuplePattern) -> SyntaxNode {
    n.syntax
  }
}
impl From<TogiTuplePattern> for SyntaxElement {
  fn from(n: TogiTuplePattern) -> SyntaxElement {
    n.syntax.into()
  }
}
impl AstNode for TogiTurbofish {
  type Language = Language;

  const KIND_SET: SyntaxKindSet<Language> =
    SyntaxKindSet::from_raw(RawSyntaxKind(TOGI_TURBOFISH as u16));

  fn can_cast(kind: SyntaxKind) -> bool {
    kind == TOGI_TURBOFISH
  }

  fn cast(syntax: SyntaxNode) -> Option<Self> {
    if Self::can_cast(syntax.kind()) {
      Some(Self { syntax })
    } else {
      None
    }
  }

  fn syntax(&self) -> &SyntaxNode {
    &self.syntax
  }

  fn into_syntax(self) -> SyntaxNode {
    self.syntax
  }
}
impl std::fmt::Debug for TogiTurbofish {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.debug_struct("TogiTurbofish")
      .field(
        "colon2_token",
        &support::DebugSyntaxResult(self.colon2_token()),
      )
      .field("arguments", &support::DebugSyntaxResult(self.arguments()))
      .finish()
  }
}
impl From<TogiTurbofish> for SyntaxNode {
  fn from(n: TogiTurbofish) -> SyntaxNode {
    n.syntax
  }
}
impl From<TogiTurbofish> for SyntaxElement {
  fn from(n: TogiTurbofish) -> SyntaxElement {
    n.syntax.into()
  }
}
impl AstNode for TogiTypeAnnotation {
  type Language = Language;

  const KIND_SET: SyntaxKindSet<Language> =
    SyntaxKindSet::from_raw(RawSyntaxKind(TOGI_TYPE_ANNOTATION as u16));

  fn can_cast(kind: SyntaxKind) -> bool {
    kind == TOGI_TYPE_ANNOTATION
  }

  fn cast(syntax: SyntaxNode) -> Option<Self> {
    if Self::can_cast(syntax.kind()) {
      Some(Self { syntax })
    } else {
      None
    }
  }

  fn syntax(&self) -> &SyntaxNode {
    &self.syntax
  }

  fn into_syntax(self) -> SyntaxNode {
    self.syntax
  }
}
impl std::fmt::Debug for TogiTypeAnnotation {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.debug_struct("TogiTypeAnnotation")
      .field(
        "colon_token",
        &support::DebugSyntaxResult(self.colon_token()),
      )
      .field("ty", &support::DebugSyntaxResult(self.ty()))
      .finish()
  }
}
impl From<TogiTypeAnnotation> for SyntaxNode {
  fn from(n: TogiTypeAnnotation) -> SyntaxNode {
    n.syntax
  }
}
impl From<TogiTypeAnnotation> for SyntaxElement {
  fn from(n: TogiTypeAnnotation) -> SyntaxElement {
    n.syntax.into()
  }
}
impl AstNode for TogiTypeArguments {
  type Language = Language;

  const KIND_SET: SyntaxKindSet<Language> =
    SyntaxKindSet::from_raw(RawSyntaxKind(TOGI_TYPE_ARGUMENTS as u16));

  fn can_cast(kind: SyntaxKind) -> bool {
    kind == TOGI_TYPE_ARGUMENTS
  }

  fn cast(syntax: SyntaxNode) -> Option<Self> {
    if Self::can_cast(syntax.kind()) {
      Some(Self { syntax })
    } else {
      None
    }
  }

  fn syntax(&self) -> &SyntaxNode {
    &self.syntax
  }

  fn into_syntax(self) -> SyntaxNode {
    self.syntax
  }
}
impl std::fmt::Debug for TogiTypeArguments {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.debug_struct("TogiTypeArguments")
      .field(
        "l_angle_token",
        &support::DebugSyntaxResult(self.l_angle_token()),
      )
      .field("items", &self.items())
      .field(
        "r_angle_token",
        &support::DebugSyntaxResult(self.r_angle_token()),
      )
      .finish()
  }
}
impl From<TogiTypeArguments> for SyntaxNode {
  fn from(n: TogiTypeArguments) -> SyntaxNode {
    n.syntax
  }
}
impl From<TogiTypeArguments> for SyntaxElement {
  fn from(n: TogiTypeArguments) -> SyntaxElement {
    n.syntax.into()
  }
}
impl AstNode for TogiUnaryExpression {
  type Language = Language;

  const KIND_SET: SyntaxKindSet<Language> =
    SyntaxKindSet::from_raw(RawSyntaxKind(TOGI_UNARY_EXPRESSION as u16));

  fn can_cast(kind: SyntaxKind) -> bool {
    kind == TOGI_UNARY_EXPRESSION
  }

  fn cast(syntax: SyntaxNode) -> Option<Self> {
    if Self::can_cast(syntax.kind()) {
      Some(Self { syntax })
    } else {
      None
    }
  }

  fn syntax(&self) -> &SyntaxNode {
    &self.syntax
  }

  fn into_syntax(self) -> SyntaxNode {
    self.syntax
  }
}
impl std::fmt::Debug for TogiUnaryExpression {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.debug_struct("TogiUnaryExpression")
      .field("operator", &support::DebugSyntaxResult(self.operator()))
      .field("argument", &support::DebugSyntaxResult(self.argument()))
      .finish()
  }
}
impl From<TogiUnaryExpression> for SyntaxNode {
  fn from(n: TogiUnaryExpression) -> SyntaxNode {
    n.syntax
  }
}
impl From<TogiUnaryExpression> for SyntaxElement {
  fn from(n: TogiUnaryExpression) -> SyntaxElement {
    n.syntax.into()
  }
}
impl AstNode for TogiVariantPattern {
  type Language = Language;

  const KIND_SET: SyntaxKindSet<Language> =
    SyntaxKindSet::from_raw(RawSyntaxKind(TOGI_VARIANT_PATTERN as u16));

  fn can_cast(kind: SyntaxKind) -> bool {
    kind == TOGI_VARIANT_PATTERN
  }

  fn cast(syntax: SyntaxNode) -> Option<Self> {
    if Self::can_cast(syntax.kind()) {
      Some(Self { syntax })
    } else {
      None
    }
  }

  fn syntax(&self) -> &SyntaxNode {
    &self.syntax
  }

  fn into_syntax(self) -> SyntaxNode {
    self.syntax
  }
}
impl std::fmt::Debug for TogiVariantPattern {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.debug_struct("TogiVariantPattern")
      .field("segments", &self.segments())
      .field(
        "arguments",
        &support::DebugOptionalElement(self.arguments()),
      )
      .finish()
  }
}
impl From<TogiVariantPattern> for SyntaxNode {
  fn from(n: TogiVariantPattern) -> SyntaxNode {
    n.syntax
  }
}
impl From<TogiVariantPattern> for SyntaxElement {
  fn from(n: TogiVariantPattern) -> SyntaxElement {
    n.syntax.into()
  }
}
impl AstNode for TogiVariantPatternArguments {
  type Language = Language;

  const KIND_SET: SyntaxKindSet<Language> =
    SyntaxKindSet::from_raw(RawSyntaxKind(TOGI_VARIANT_PATTERN_ARGUMENTS as u16));

  fn can_cast(kind: SyntaxKind) -> bool {
    kind == TOGI_VARIANT_PATTERN_ARGUMENTS
  }

  fn cast(syntax: SyntaxNode) -> Option<Self> {
    if Self::can_cast(syntax.kind()) {
      Some(Self { syntax })
    } else {
      None
    }
  }

  fn syntax(&self) -> &SyntaxNode {
    &self.syntax
  }

  fn into_syntax(self) -> SyntaxNode {
    self.syntax
  }
}
impl std::fmt::Debug for TogiVariantPatternArguments {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.debug_struct("TogiVariantPatternArguments")
      .field(
        "l_paren_token",
        &support::DebugSyntaxResult(self.l_paren_token()),
      )
      .field("fields", &self.fields())
      .field(
        "r_paren_token",
        &support::DebugSyntaxResult(self.r_paren_token()),
      )
      .finish()
  }
}
impl From<TogiVariantPatternArguments> for SyntaxNode {
  fn from(n: TogiVariantPatternArguments) -> SyntaxNode {
    n.syntax
  }
}
impl From<TogiVariantPatternArguments> for SyntaxElement {
  fn from(n: TogiVariantPatternArguments) -> SyntaxElement {
    n.syntax.into()
  }
}
impl AstNode for TogiWildcardPattern {
  type Language = Language;

  const KIND_SET: SyntaxKindSet<Language> =
    SyntaxKindSet::from_raw(RawSyntaxKind(TOGI_WILDCARD_PATTERN as u16));

  fn can_cast(kind: SyntaxKind) -> bool {
    kind == TOGI_WILDCARD_PATTERN
  }

  fn cast(syntax: SyntaxNode) -> Option<Self> {
    if Self::can_cast(syntax.kind()) {
      Some(Self { syntax })
    } else {
      None
    }
  }

  fn syntax(&self) -> &SyntaxNode {
    &self.syntax
  }

  fn into_syntax(self) -> SyntaxNode {
    self.syntax
  }
}
impl std::fmt::Debug for TogiWildcardPattern {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.debug_struct("TogiWildcardPattern")
      .field(
        "value_token",
        &support::DebugSyntaxResult(self.value_token()),
      )
      .finish()
  }
}
impl From<TogiWildcardPattern> for SyntaxNode {
  fn from(n: TogiWildcardPattern) -> SyntaxNode {
    n.syntax
  }
}
impl From<TogiWildcardPattern> for SyntaxElement {
  fn from(n: TogiWildcardPattern) -> SyntaxElement {
    n.syntax.into()
  }
}
impl From<TogiNamedArgument> for AnyTogiArgument {
  fn from(node: TogiNamedArgument) -> AnyTogiArgument {
    AnyTogiArgument::TogiNamedArgument(node)
  }
}
impl AstNode for AnyTogiArgument {
  type Language = Language;

  const KIND_SET: SyntaxKindSet<Language> =
    AnyTogiExpression::KIND_SET.union(TogiNamedArgument::KIND_SET);

  fn can_cast(kind: SyntaxKind) -> bool {
    match kind {
      TOGI_NAMED_ARGUMENT => true,
      k if AnyTogiExpression::can_cast(k) => true,
      _ => false,
    }
  }

  fn cast(syntax: SyntaxNode) -> Option<Self> {
    let res = match syntax.kind() {
      TOGI_NAMED_ARGUMENT => AnyTogiArgument::TogiNamedArgument(TogiNamedArgument { syntax }),
      _ => {
        if let Some(any_togi_expression) = AnyTogiExpression::cast(syntax) {
          return Some(AnyTogiArgument::AnyTogiExpression(any_togi_expression));
        }
        return None;
      },
    };
    Some(res)
  }

  fn syntax(&self) -> &SyntaxNode {
    match self {
      AnyTogiArgument::TogiNamedArgument(it) => &it.syntax,
      AnyTogiArgument::AnyTogiExpression(it) => it.syntax(),
    }
  }

  fn into_syntax(self) -> SyntaxNode {
    match self {
      AnyTogiArgument::TogiNamedArgument(it) => it.syntax,
      AnyTogiArgument::AnyTogiExpression(it) => it.into_syntax(),
    }
  }
}
impl std::fmt::Debug for AnyTogiArgument {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    match self {
      AnyTogiArgument::AnyTogiExpression(it) => std::fmt::Debug::fmt(it, f),
      AnyTogiArgument::TogiNamedArgument(it) => std::fmt::Debug::fmt(it, f),
    }
  }
}
impl From<AnyTogiArgument> for SyntaxNode {
  fn from(n: AnyTogiArgument) -> SyntaxNode {
    match n {
      AnyTogiArgument::AnyTogiExpression(it) => it.into(),
      AnyTogiArgument::TogiNamedArgument(it) => it.into(),
    }
  }
}
impl From<AnyTogiArgument> for SyntaxElement {
  fn from(n: AnyTogiArgument) -> SyntaxElement {
    let node: SyntaxNode = n.into();
    node.into()
  }
}
impl From<TogiBlockExpression> for AnyTogiElseBody {
  fn from(node: TogiBlockExpression) -> AnyTogiElseBody {
    AnyTogiElseBody::TogiBlockExpression(node)
  }
}
impl From<TogiIfExpression> for AnyTogiElseBody {
  fn from(node: TogiIfExpression) -> AnyTogiElseBody {
    AnyTogiElseBody::TogiIfExpression(node)
  }
}
impl AstNode for AnyTogiElseBody {
  type Language = Language;

  const KIND_SET: SyntaxKindSet<Language> =
    TogiBlockExpression::KIND_SET.union(TogiIfExpression::KIND_SET);

  fn can_cast(kind: SyntaxKind) -> bool {
    matches!(kind, TOGI_BLOCK_EXPRESSION | TOGI_IF_EXPRESSION)
  }

  fn cast(syntax: SyntaxNode) -> Option<Self> {
    let res = match syntax.kind() {
      TOGI_BLOCK_EXPRESSION => AnyTogiElseBody::TogiBlockExpression(TogiBlockExpression { syntax }),
      TOGI_IF_EXPRESSION => AnyTogiElseBody::TogiIfExpression(TogiIfExpression { syntax }),
      _ => return None,
    };
    Some(res)
  }

  fn syntax(&self) -> &SyntaxNode {
    match self {
      AnyTogiElseBody::TogiBlockExpression(it) => &it.syntax,
      AnyTogiElseBody::TogiIfExpression(it) => &it.syntax,
    }
  }

  fn into_syntax(self) -> SyntaxNode {
    match self {
      AnyTogiElseBody::TogiBlockExpression(it) => it.syntax,
      AnyTogiElseBody::TogiIfExpression(it) => it.syntax,
    }
  }
}
impl std::fmt::Debug for AnyTogiElseBody {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    match self {
      AnyTogiElseBody::TogiBlockExpression(it) => std::fmt::Debug::fmt(it, f),
      AnyTogiElseBody::TogiIfExpression(it) => std::fmt::Debug::fmt(it, f),
    }
  }
}
impl From<AnyTogiElseBody> for SyntaxNode {
  fn from(n: AnyTogiElseBody) -> SyntaxNode {
    match n {
      AnyTogiElseBody::TogiBlockExpression(it) => it.into(),
      AnyTogiElseBody::TogiIfExpression(it) => it.into(),
    }
  }
}
impl From<AnyTogiElseBody> for SyntaxElement {
  fn from(n: AnyTogiElseBody) -> SyntaxElement {
    let node: SyntaxNode = n.into();
    node.into()
  }
}
impl From<TogiArrayExpression> for AnyTogiExpression {
  fn from(node: TogiArrayExpression) -> AnyTogiExpression {
    AnyTogiExpression::TogiArrayExpression(node)
  }
}
impl From<TogiAwaitExpression> for AnyTogiExpression {
  fn from(node: TogiAwaitExpression) -> AnyTogiExpression {
    AnyTogiExpression::TogiAwaitExpression(node)
  }
}
impl From<TogiBinaryExpression> for AnyTogiExpression {
  fn from(node: TogiBinaryExpression) -> AnyTogiExpression {
    AnyTogiExpression::TogiBinaryExpression(node)
  }
}
impl From<TogiBogusExpression> for AnyTogiExpression {
  fn from(node: TogiBogusExpression) -> AnyTogiExpression {
    AnyTogiExpression::TogiBogusExpression(node)
  }
}
impl From<TogiBooleanLiteralExpression> for AnyTogiExpression {
  fn from(node: TogiBooleanLiteralExpression) -> AnyTogiExpression {
    AnyTogiExpression::TogiBooleanLiteralExpression(node)
  }
}
impl From<TogiCallExpression> for AnyTogiExpression {
  fn from(node: TogiCallExpression) -> AnyTogiExpression {
    AnyTogiExpression::TogiCallExpression(node)
  }
}
impl From<TogiClosureExpression> for AnyTogiExpression {
  fn from(node: TogiClosureExpression) -> AnyTogiExpression {
    AnyTogiExpression::TogiClosureExpression(node)
  }
}
impl From<TogiIfExpression> for AnyTogiExpression {
  fn from(node: TogiIfExpression) -> AnyTogiExpression {
    AnyTogiExpression::TogiIfExpression(node)
  }
}
impl From<TogiIndexExpression> for AnyTogiExpression {
  fn from(node: TogiIndexExpression) -> AnyTogiExpression {
    AnyTogiExpression::TogiIndexExpression(node)
  }
}
impl From<TogiJsxElementExpression> for AnyTogiExpression {
  fn from(node: TogiJsxElementExpression) -> AnyTogiExpression {
    AnyTogiExpression::TogiJsxElementExpression(node)
  }
}
impl From<TogiJsxFragmentExpression> for AnyTogiExpression {
  fn from(node: TogiJsxFragmentExpression) -> AnyTogiExpression {
    AnyTogiExpression::TogiJsxFragmentExpression(node)
  }
}
impl From<TogiJsxSelfClosingElementExpression> for AnyTogiExpression {
  fn from(node: TogiJsxSelfClosingElementExpression) -> AnyTogiExpression {
    AnyTogiExpression::TogiJsxSelfClosingElementExpression(node)
  }
}
impl From<TogiMemberExpression> for AnyTogiExpression {
  fn from(node: TogiMemberExpression) -> AnyTogiExpression {
    AnyTogiExpression::TogiMemberExpression(node)
  }
}
impl From<TogiNewExpression> for AnyTogiExpression {
  fn from(node: TogiNewExpression) -> AnyTogiExpression {
    AnyTogiExpression::TogiNewExpression(node)
  }
}
impl From<TogiNumberLiteralExpression> for AnyTogiExpression {
  fn from(node: TogiNumberLiteralExpression) -> AnyTogiExpression {
    AnyTogiExpression::TogiNumberLiteralExpression(node)
  }
}
impl From<TogiParenthesizedExpression> for AnyTogiExpression {
  fn from(node: TogiParenthesizedExpression) -> AnyTogiExpression {
    AnyTogiExpression::TogiParenthesizedExpression(node)
  }
}
impl From<TogiPathExpression> for AnyTogiExpression {
  fn from(node: TogiPathExpression) -> AnyTogiExpression {
    AnyTogiExpression::TogiPathExpression(node)
  }
}
impl From<TogiPipeExpression> for AnyTogiExpression {
  fn from(node: TogiPipeExpression) -> AnyTogiExpression {
    AnyTogiExpression::TogiPipeExpression(node)
  }
}
impl From<TogiPropagateExpression> for AnyTogiExpression {
  fn from(node: TogiPropagateExpression) -> AnyTogiExpression {
    AnyTogiExpression::TogiPropagateExpression(node)
  }
}
impl From<TogiRangeExpression> for AnyTogiExpression {
  fn from(node: TogiRangeExpression) -> AnyTogiExpression {
    AnyTogiExpression::TogiRangeExpression(node)
  }
}
impl From<TogiRecordExpression> for AnyTogiExpression {
  fn from(node: TogiRecordExpression) -> AnyTogiExpression {
    AnyTogiExpression::TogiRecordExpression(node)
  }
}
impl From<TogiStringLiteralExpression> for AnyTogiExpression {
  fn from(node: TogiStringLiteralExpression) -> AnyTogiExpression {
    AnyTogiExpression::TogiStringLiteralExpression(node)
  }
}
impl From<TogiTemplateExpression> for AnyTogiExpression {
  fn from(node: TogiTemplateExpression) -> AnyTogiExpression {
    AnyTogiExpression::TogiTemplateExpression(node)
  }
}
impl From<TogiTryExpression> for AnyTogiExpression {
  fn from(node: TogiTryExpression) -> AnyTogiExpression {
    AnyTogiExpression::TogiTryExpression(node)
  }
}
impl From<TogiTupleExpression> for AnyTogiExpression {
  fn from(node: TogiTupleExpression) -> AnyTogiExpression {
    AnyTogiExpression::TogiTupleExpression(node)
  }
}
impl From<TogiUnaryExpression> for AnyTogiExpression {
  fn from(node: TogiUnaryExpression) -> AnyTogiExpression {
    AnyTogiExpression::TogiUnaryExpression(node)
  }
}
impl AstNode for AnyTogiExpression {
  type Language = Language;

  const KIND_SET: SyntaxKindSet<Language> = TogiArrayExpression::KIND_SET
    .union(TogiAwaitExpression::KIND_SET)
    .union(TogiBinaryExpression::KIND_SET)
    .union(TogiBogusExpression::KIND_SET)
    .union(TogiBooleanLiteralExpression::KIND_SET)
    .union(TogiCallExpression::KIND_SET)
    .union(TogiClosureExpression::KIND_SET)
    .union(TogiIfExpression::KIND_SET)
    .union(TogiIndexExpression::KIND_SET)
    .union(TogiJsxElementExpression::KIND_SET)
    .union(TogiJsxFragmentExpression::KIND_SET)
    .union(TogiJsxSelfClosingElementExpression::KIND_SET)
    .union(TogiMemberExpression::KIND_SET)
    .union(TogiNewExpression::KIND_SET)
    .union(TogiNumberLiteralExpression::KIND_SET)
    .union(TogiParenthesizedExpression::KIND_SET)
    .union(TogiPathExpression::KIND_SET)
    .union(TogiPipeExpression::KIND_SET)
    .union(TogiPropagateExpression::KIND_SET)
    .union(TogiRangeExpression::KIND_SET)
    .union(TogiRecordExpression::KIND_SET)
    .union(TogiStringLiteralExpression::KIND_SET)
    .union(TogiTemplateExpression::KIND_SET)
    .union(TogiTryExpression::KIND_SET)
    .union(TogiTupleExpression::KIND_SET)
    .union(TogiUnaryExpression::KIND_SET);

  fn can_cast(kind: SyntaxKind) -> bool {
    matches!(
      kind,
      TOGI_ARRAY_EXPRESSION
        | TOGI_AWAIT_EXPRESSION
        | TOGI_BINARY_EXPRESSION
        | TOGI_BOGUS_EXPRESSION
        | TOGI_BOOLEAN_LITERAL_EXPRESSION
        | TOGI_CALL_EXPRESSION
        | TOGI_CLOSURE_EXPRESSION
        | TOGI_IF_EXPRESSION
        | TOGI_INDEX_EXPRESSION
        | TOGI_JSX_ELEMENT_EXPRESSION
        | TOGI_JSX_FRAGMENT_EXPRESSION
        | TOGI_JSX_SELF_CLOSING_ELEMENT_EXPRESSION
        | TOGI_MEMBER_EXPRESSION
        | TOGI_NEW_EXPRESSION
        | TOGI_NUMBER_LITERAL_EXPRESSION
        | TOGI_PARENTHESIZED_EXPRESSION
        | TOGI_PATH_EXPRESSION
        | TOGI_PIPE_EXPRESSION
        | TOGI_PROPAGATE_EXPRESSION
        | TOGI_RANGE_EXPRESSION
        | TOGI_RECORD_EXPRESSION
        | TOGI_STRING_LITERAL_EXPRESSION
        | TOGI_TEMPLATE_EXPRESSION
        | TOGI_TRY_EXPRESSION
        | TOGI_TUPLE_EXPRESSION
        | TOGI_UNARY_EXPRESSION
    )
  }

  fn cast(syntax: SyntaxNode) -> Option<Self> {
    let res = match syntax.kind() {
      TOGI_ARRAY_EXPRESSION =>
        AnyTogiExpression::TogiArrayExpression(TogiArrayExpression { syntax }),
      TOGI_AWAIT_EXPRESSION =>
        AnyTogiExpression::TogiAwaitExpression(TogiAwaitExpression { syntax }),
      TOGI_BINARY_EXPRESSION =>
        AnyTogiExpression::TogiBinaryExpression(TogiBinaryExpression { syntax }),
      TOGI_BOGUS_EXPRESSION =>
        AnyTogiExpression::TogiBogusExpression(TogiBogusExpression { syntax }),
      TOGI_BOOLEAN_LITERAL_EXPRESSION =>
        AnyTogiExpression::TogiBooleanLiteralExpression(TogiBooleanLiteralExpression { syntax }),
      TOGI_CALL_EXPRESSION => AnyTogiExpression::TogiCallExpression(TogiCallExpression { syntax }),
      TOGI_CLOSURE_EXPRESSION =>
        AnyTogiExpression::TogiClosureExpression(TogiClosureExpression { syntax }),
      TOGI_IF_EXPRESSION => AnyTogiExpression::TogiIfExpression(TogiIfExpression { syntax }),
      TOGI_INDEX_EXPRESSION =>
        AnyTogiExpression::TogiIndexExpression(TogiIndexExpression { syntax }),
      TOGI_JSX_ELEMENT_EXPRESSION =>
        AnyTogiExpression::TogiJsxElementExpression(TogiJsxElementExpression { syntax }),
      TOGI_JSX_FRAGMENT_EXPRESSION =>
        AnyTogiExpression::TogiJsxFragmentExpression(TogiJsxFragmentExpression { syntax }),
      TOGI_JSX_SELF_CLOSING_ELEMENT_EXPRESSION =>
        AnyTogiExpression::TogiJsxSelfClosingElementExpression(
          TogiJsxSelfClosingElementExpression { syntax },
        ),
      TOGI_MEMBER_EXPRESSION =>
        AnyTogiExpression::TogiMemberExpression(TogiMemberExpression { syntax }),
      TOGI_NEW_EXPRESSION => AnyTogiExpression::TogiNewExpression(TogiNewExpression { syntax }),
      TOGI_NUMBER_LITERAL_EXPRESSION =>
        AnyTogiExpression::TogiNumberLiteralExpression(TogiNumberLiteralExpression { syntax }),
      TOGI_PARENTHESIZED_EXPRESSION =>
        AnyTogiExpression::TogiParenthesizedExpression(TogiParenthesizedExpression { syntax }),
      TOGI_PATH_EXPRESSION => AnyTogiExpression::TogiPathExpression(TogiPathExpression { syntax }),
      TOGI_PIPE_EXPRESSION => AnyTogiExpression::TogiPipeExpression(TogiPipeExpression { syntax }),
      TOGI_PROPAGATE_EXPRESSION =>
        AnyTogiExpression::TogiPropagateExpression(TogiPropagateExpression { syntax }),
      TOGI_RANGE_EXPRESSION =>
        AnyTogiExpression::TogiRangeExpression(TogiRangeExpression { syntax }),
      TOGI_RECORD_EXPRESSION =>
        AnyTogiExpression::TogiRecordExpression(TogiRecordExpression { syntax }),
      TOGI_STRING_LITERAL_EXPRESSION =>
        AnyTogiExpression::TogiStringLiteralExpression(TogiStringLiteralExpression { syntax }),
      TOGI_TEMPLATE_EXPRESSION =>
        AnyTogiExpression::TogiTemplateExpression(TogiTemplateExpression { syntax }),
      TOGI_TRY_EXPRESSION => AnyTogiExpression::TogiTryExpression(TogiTryExpression { syntax }),
      TOGI_TUPLE_EXPRESSION =>
        AnyTogiExpression::TogiTupleExpression(TogiTupleExpression { syntax }),
      TOGI_UNARY_EXPRESSION =>
        AnyTogiExpression::TogiUnaryExpression(TogiUnaryExpression { syntax }),
      _ => return None,
    };
    Some(res)
  }

  fn syntax(&self) -> &SyntaxNode {
    match self {
      AnyTogiExpression::TogiArrayExpression(it) => &it.syntax,
      AnyTogiExpression::TogiAwaitExpression(it) => &it.syntax,
      AnyTogiExpression::TogiBinaryExpression(it) => &it.syntax,
      AnyTogiExpression::TogiBogusExpression(it) => &it.syntax,
      AnyTogiExpression::TogiBooleanLiteralExpression(it) => &it.syntax,
      AnyTogiExpression::TogiCallExpression(it) => &it.syntax,
      AnyTogiExpression::TogiClosureExpression(it) => &it.syntax,
      AnyTogiExpression::TogiIfExpression(it) => &it.syntax,
      AnyTogiExpression::TogiIndexExpression(it) => &it.syntax,
      AnyTogiExpression::TogiJsxElementExpression(it) => &it.syntax,
      AnyTogiExpression::TogiJsxFragmentExpression(it) => &it.syntax,
      AnyTogiExpression::TogiJsxSelfClosingElementExpression(it) => &it.syntax,
      AnyTogiExpression::TogiMemberExpression(it) => &it.syntax,
      AnyTogiExpression::TogiNewExpression(it) => &it.syntax,
      AnyTogiExpression::TogiNumberLiteralExpression(it) => &it.syntax,
      AnyTogiExpression::TogiParenthesizedExpression(it) => &it.syntax,
      AnyTogiExpression::TogiPathExpression(it) => &it.syntax,
      AnyTogiExpression::TogiPipeExpression(it) => &it.syntax,
      AnyTogiExpression::TogiPropagateExpression(it) => &it.syntax,
      AnyTogiExpression::TogiRangeExpression(it) => &it.syntax,
      AnyTogiExpression::TogiRecordExpression(it) => &it.syntax,
      AnyTogiExpression::TogiStringLiteralExpression(it) => &it.syntax,
      AnyTogiExpression::TogiTemplateExpression(it) => &it.syntax,
      AnyTogiExpression::TogiTryExpression(it) => &it.syntax,
      AnyTogiExpression::TogiTupleExpression(it) => &it.syntax,
      AnyTogiExpression::TogiUnaryExpression(it) => &it.syntax,
    }
  }

  fn into_syntax(self) -> SyntaxNode {
    match self {
      AnyTogiExpression::TogiArrayExpression(it) => it.syntax,
      AnyTogiExpression::TogiAwaitExpression(it) => it.syntax,
      AnyTogiExpression::TogiBinaryExpression(it) => it.syntax,
      AnyTogiExpression::TogiBogusExpression(it) => it.syntax,
      AnyTogiExpression::TogiBooleanLiteralExpression(it) => it.syntax,
      AnyTogiExpression::TogiCallExpression(it) => it.syntax,
      AnyTogiExpression::TogiClosureExpression(it) => it.syntax,
      AnyTogiExpression::TogiIfExpression(it) => it.syntax,
      AnyTogiExpression::TogiIndexExpression(it) => it.syntax,
      AnyTogiExpression::TogiJsxElementExpression(it) => it.syntax,
      AnyTogiExpression::TogiJsxFragmentExpression(it) => it.syntax,
      AnyTogiExpression::TogiJsxSelfClosingElementExpression(it) => it.syntax,
      AnyTogiExpression::TogiMemberExpression(it) => it.syntax,
      AnyTogiExpression::TogiNewExpression(it) => it.syntax,
      AnyTogiExpression::TogiNumberLiteralExpression(it) => it.syntax,
      AnyTogiExpression::TogiParenthesizedExpression(it) => it.syntax,
      AnyTogiExpression::TogiPathExpression(it) => it.syntax,
      AnyTogiExpression::TogiPipeExpression(it) => it.syntax,
      AnyTogiExpression::TogiPropagateExpression(it) => it.syntax,
      AnyTogiExpression::TogiRangeExpression(it) => it.syntax,
      AnyTogiExpression::TogiRecordExpression(it) => it.syntax,
      AnyTogiExpression::TogiStringLiteralExpression(it) => it.syntax,
      AnyTogiExpression::TogiTemplateExpression(it) => it.syntax,
      AnyTogiExpression::TogiTryExpression(it) => it.syntax,
      AnyTogiExpression::TogiTupleExpression(it) => it.syntax,
      AnyTogiExpression::TogiUnaryExpression(it) => it.syntax,
    }
  }
}
impl std::fmt::Debug for AnyTogiExpression {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    match self {
      AnyTogiExpression::TogiArrayExpression(it) => std::fmt::Debug::fmt(it, f),
      AnyTogiExpression::TogiAwaitExpression(it) => std::fmt::Debug::fmt(it, f),
      AnyTogiExpression::TogiBinaryExpression(it) => std::fmt::Debug::fmt(it, f),
      AnyTogiExpression::TogiBogusExpression(it) => std::fmt::Debug::fmt(it, f),
      AnyTogiExpression::TogiBooleanLiteralExpression(it) => std::fmt::Debug::fmt(it, f),
      AnyTogiExpression::TogiCallExpression(it) => std::fmt::Debug::fmt(it, f),
      AnyTogiExpression::TogiClosureExpression(it) => std::fmt::Debug::fmt(it, f),
      AnyTogiExpression::TogiIfExpression(it) => std::fmt::Debug::fmt(it, f),
      AnyTogiExpression::TogiIndexExpression(it) => std::fmt::Debug::fmt(it, f),
      AnyTogiExpression::TogiJsxElementExpression(it) => std::fmt::Debug::fmt(it, f),
      AnyTogiExpression::TogiJsxFragmentExpression(it) => std::fmt::Debug::fmt(it, f),
      AnyTogiExpression::TogiJsxSelfClosingElementExpression(it) => std::fmt::Debug::fmt(it, f),
      AnyTogiExpression::TogiMemberExpression(it) => std::fmt::Debug::fmt(it, f),
      AnyTogiExpression::TogiNewExpression(it) => std::fmt::Debug::fmt(it, f),
      AnyTogiExpression::TogiNumberLiteralExpression(it) => std::fmt::Debug::fmt(it, f),
      AnyTogiExpression::TogiParenthesizedExpression(it) => std::fmt::Debug::fmt(it, f),
      AnyTogiExpression::TogiPathExpression(it) => std::fmt::Debug::fmt(it, f),
      AnyTogiExpression::TogiPipeExpression(it) => std::fmt::Debug::fmt(it, f),
      AnyTogiExpression::TogiPropagateExpression(it) => std::fmt::Debug::fmt(it, f),
      AnyTogiExpression::TogiRangeExpression(it) => std::fmt::Debug::fmt(it, f),
      AnyTogiExpression::TogiRecordExpression(it) => std::fmt::Debug::fmt(it, f),
      AnyTogiExpression::TogiStringLiteralExpression(it) => std::fmt::Debug::fmt(it, f),
      AnyTogiExpression::TogiTemplateExpression(it) => std::fmt::Debug::fmt(it, f),
      AnyTogiExpression::TogiTryExpression(it) => std::fmt::Debug::fmt(it, f),
      AnyTogiExpression::TogiTupleExpression(it) => std::fmt::Debug::fmt(it, f),
      AnyTogiExpression::TogiUnaryExpression(it) => std::fmt::Debug::fmt(it, f),
    }
  }
}
impl From<AnyTogiExpression> for SyntaxNode {
  fn from(n: AnyTogiExpression) -> SyntaxNode {
    match n {
      AnyTogiExpression::TogiArrayExpression(it) => it.into(),
      AnyTogiExpression::TogiAwaitExpression(it) => it.into(),
      AnyTogiExpression::TogiBinaryExpression(it) => it.into(),
      AnyTogiExpression::TogiBogusExpression(it) => it.into(),
      AnyTogiExpression::TogiBooleanLiteralExpression(it) => it.into(),
      AnyTogiExpression::TogiCallExpression(it) => it.into(),
      AnyTogiExpression::TogiClosureExpression(it) => it.into(),
      AnyTogiExpression::TogiIfExpression(it) => it.into(),
      AnyTogiExpression::TogiIndexExpression(it) => it.into(),
      AnyTogiExpression::TogiJsxElementExpression(it) => it.into(),
      AnyTogiExpression::TogiJsxFragmentExpression(it) => it.into(),
      AnyTogiExpression::TogiJsxSelfClosingElementExpression(it) => it.into(),
      AnyTogiExpression::TogiMemberExpression(it) => it.into(),
      AnyTogiExpression::TogiNewExpression(it) => it.into(),
      AnyTogiExpression::TogiNumberLiteralExpression(it) => it.into(),
      AnyTogiExpression::TogiParenthesizedExpression(it) => it.into(),
      AnyTogiExpression::TogiPathExpression(it) => it.into(),
      AnyTogiExpression::TogiPipeExpression(it) => it.into(),
      AnyTogiExpression::TogiPropagateExpression(it) => it.into(),
      AnyTogiExpression::TogiRangeExpression(it) => it.into(),
      AnyTogiExpression::TogiRecordExpression(it) => it.into(),
      AnyTogiExpression::TogiStringLiteralExpression(it) => it.into(),
      AnyTogiExpression::TogiTemplateExpression(it) => it.into(),
      AnyTogiExpression::TogiTryExpression(it) => it.into(),
      AnyTogiExpression::TogiTupleExpression(it) => it.into(),
      AnyTogiExpression::TogiUnaryExpression(it) => it.into(),
    }
  }
}
impl From<AnyTogiExpression> for SyntaxElement {
  fn from(n: AnyTogiExpression) -> SyntaxElement {
    let node: SyntaxNode = n.into();
    node.into()
  }
}
impl From<TogiBlockExpression> for AnyTogiFunctionBody {
  fn from(node: TogiBlockExpression) -> AnyTogiFunctionBody {
    AnyTogiFunctionBody::TogiBlockExpression(node)
  }
}
impl From<TogiExpressionBody> for AnyTogiFunctionBody {
  fn from(node: TogiExpressionBody) -> AnyTogiFunctionBody {
    AnyTogiFunctionBody::TogiExpressionBody(node)
  }
}
impl AstNode for AnyTogiFunctionBody {
  type Language = Language;

  const KIND_SET: SyntaxKindSet<Language> =
    TogiBlockExpression::KIND_SET.union(TogiExpressionBody::KIND_SET);

  fn can_cast(kind: SyntaxKind) -> bool {
    matches!(kind, TOGI_BLOCK_EXPRESSION | TOGI_EXPRESSION_BODY)
  }

  fn cast(syntax: SyntaxNode) -> Option<Self> {
    let res = match syntax.kind() {
      TOGI_BLOCK_EXPRESSION =>
        AnyTogiFunctionBody::TogiBlockExpression(TogiBlockExpression { syntax }),
      TOGI_EXPRESSION_BODY =>
        AnyTogiFunctionBody::TogiExpressionBody(TogiExpressionBody { syntax }),
      _ => return None,
    };
    Some(res)
  }

  fn syntax(&self) -> &SyntaxNode {
    match self {
      AnyTogiFunctionBody::TogiBlockExpression(it) => &it.syntax,
      AnyTogiFunctionBody::TogiExpressionBody(it) => &it.syntax,
    }
  }

  fn into_syntax(self) -> SyntaxNode {
    match self {
      AnyTogiFunctionBody::TogiBlockExpression(it) => it.syntax,
      AnyTogiFunctionBody::TogiExpressionBody(it) => it.syntax,
    }
  }
}
impl std::fmt::Debug for AnyTogiFunctionBody {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    match self {
      AnyTogiFunctionBody::TogiBlockExpression(it) => std::fmt::Debug::fmt(it, f),
      AnyTogiFunctionBody::TogiExpressionBody(it) => std::fmt::Debug::fmt(it, f),
    }
  }
}
impl From<AnyTogiFunctionBody> for SyntaxNode {
  fn from(n: AnyTogiFunctionBody) -> SyntaxNode {
    match n {
      AnyTogiFunctionBody::TogiBlockExpression(it) => it.into(),
      AnyTogiFunctionBody::TogiExpressionBody(it) => it.into(),
    }
  }
}
impl From<AnyTogiFunctionBody> for SyntaxElement {
  fn from(n: AnyTogiFunctionBody) -> SyntaxElement {
    let node: SyntaxNode = n.into();
    node.into()
  }
}
impl From<TogiExpressionCondition> for AnyTogiIfCondition {
  fn from(node: TogiExpressionCondition) -> AnyTogiIfCondition {
    AnyTogiIfCondition::TogiExpressionCondition(node)
  }
}
impl From<TogiLetCondition> for AnyTogiIfCondition {
  fn from(node: TogiLetCondition) -> AnyTogiIfCondition {
    AnyTogiIfCondition::TogiLetCondition(node)
  }
}
impl AstNode for AnyTogiIfCondition {
  type Language = Language;

  const KIND_SET: SyntaxKindSet<Language> =
    TogiExpressionCondition::KIND_SET.union(TogiLetCondition::KIND_SET);

  fn can_cast(kind: SyntaxKind) -> bool {
    matches!(kind, TOGI_EXPRESSION_CONDITION | TOGI_LET_CONDITION)
  }

  fn cast(syntax: SyntaxNode) -> Option<Self> {
    let res = match syntax.kind() {
      TOGI_EXPRESSION_CONDITION =>
        AnyTogiIfCondition::TogiExpressionCondition(TogiExpressionCondition { syntax }),
      TOGI_LET_CONDITION => AnyTogiIfCondition::TogiLetCondition(TogiLetCondition { syntax }),
      _ => return None,
    };
    Some(res)
  }

  fn syntax(&self) -> &SyntaxNode {
    match self {
      AnyTogiIfCondition::TogiExpressionCondition(it) => &it.syntax,
      AnyTogiIfCondition::TogiLetCondition(it) => &it.syntax,
    }
  }

  fn into_syntax(self) -> SyntaxNode {
    match self {
      AnyTogiIfCondition::TogiExpressionCondition(it) => it.syntax,
      AnyTogiIfCondition::TogiLetCondition(it) => it.syntax,
    }
  }
}
impl std::fmt::Debug for AnyTogiIfCondition {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    match self {
      AnyTogiIfCondition::TogiExpressionCondition(it) => std::fmt::Debug::fmt(it, f),
      AnyTogiIfCondition::TogiLetCondition(it) => std::fmt::Debug::fmt(it, f),
    }
  }
}
impl From<AnyTogiIfCondition> for SyntaxNode {
  fn from(n: AnyTogiIfCondition) -> SyntaxNode {
    match n {
      AnyTogiIfCondition::TogiExpressionCondition(it) => it.into(),
      AnyTogiIfCondition::TogiLetCondition(it) => it.into(),
    }
  }
}
impl From<AnyTogiIfCondition> for SyntaxElement {
  fn from(n: AnyTogiIfCondition) -> SyntaxElement {
    let node: SyntaxNode = n.into();
    node.into()
  }
}
impl From<TogiBogusItem> for AnyTogiItem {
  fn from(node: TogiBogusItem) -> AnyTogiItem {
    AnyTogiItem::TogiBogusItem(node)
  }
}
impl From<TogiFnDeclaration> for AnyTogiItem {
  fn from(node: TogiFnDeclaration) -> AnyTogiItem {
    AnyTogiItem::TogiFnDeclaration(node)
  }
}
impl AstNode for AnyTogiItem {
  type Language = Language;

  const KIND_SET: SyntaxKindSet<Language> =
    TogiBogusItem::KIND_SET.union(TogiFnDeclaration::KIND_SET);

  fn can_cast(kind: SyntaxKind) -> bool {
    matches!(kind, TOGI_BOGUS_ITEM | TOGI_FN_DECLARATION)
  }

  fn cast(syntax: SyntaxNode) -> Option<Self> {
    let res = match syntax.kind() {
      TOGI_BOGUS_ITEM => AnyTogiItem::TogiBogusItem(TogiBogusItem { syntax }),
      TOGI_FN_DECLARATION => AnyTogiItem::TogiFnDeclaration(TogiFnDeclaration { syntax }),
      _ => return None,
    };
    Some(res)
  }

  fn syntax(&self) -> &SyntaxNode {
    match self {
      AnyTogiItem::TogiBogusItem(it) => &it.syntax,
      AnyTogiItem::TogiFnDeclaration(it) => &it.syntax,
    }
  }

  fn into_syntax(self) -> SyntaxNode {
    match self {
      AnyTogiItem::TogiBogusItem(it) => it.syntax,
      AnyTogiItem::TogiFnDeclaration(it) => it.syntax,
    }
  }
}
impl std::fmt::Debug for AnyTogiItem {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    match self {
      AnyTogiItem::TogiBogusItem(it) => std::fmt::Debug::fmt(it, f),
      AnyTogiItem::TogiFnDeclaration(it) => std::fmt::Debug::fmt(it, f),
    }
  }
}
impl From<AnyTogiItem> for SyntaxNode {
  fn from(n: AnyTogiItem) -> SyntaxNode {
    match n {
      AnyTogiItem::TogiBogusItem(it) => it.into(),
      AnyTogiItem::TogiFnDeclaration(it) => it.into(),
    }
  }
}
impl From<AnyTogiItem> for SyntaxElement {
  fn from(n: AnyTogiItem) -> SyntaxElement {
    let node: SyntaxNode = n.into();
    node.into()
  }
}
impl From<TogiJsxAttribute> for AnyTogiJsxAttribute {
  fn from(node: TogiJsxAttribute) -> AnyTogiJsxAttribute {
    AnyTogiJsxAttribute::TogiJsxAttribute(node)
  }
}
impl From<TogiJsxSpreadAttribute> for AnyTogiJsxAttribute {
  fn from(node: TogiJsxSpreadAttribute) -> AnyTogiJsxAttribute {
    AnyTogiJsxAttribute::TogiJsxSpreadAttribute(node)
  }
}
impl AstNode for AnyTogiJsxAttribute {
  type Language = Language;

  const KIND_SET: SyntaxKindSet<Language> =
    TogiJsxAttribute::KIND_SET.union(TogiJsxSpreadAttribute::KIND_SET);

  fn can_cast(kind: SyntaxKind) -> bool {
    matches!(kind, TOGI_JSX_ATTRIBUTE | TOGI_JSX_SPREAD_ATTRIBUTE)
  }

  fn cast(syntax: SyntaxNode) -> Option<Self> {
    let res = match syntax.kind() {
      TOGI_JSX_ATTRIBUTE => AnyTogiJsxAttribute::TogiJsxAttribute(TogiJsxAttribute { syntax }),
      TOGI_JSX_SPREAD_ATTRIBUTE =>
        AnyTogiJsxAttribute::TogiJsxSpreadAttribute(TogiJsxSpreadAttribute { syntax }),
      _ => return None,
    };
    Some(res)
  }

  fn syntax(&self) -> &SyntaxNode {
    match self {
      AnyTogiJsxAttribute::TogiJsxAttribute(it) => &it.syntax,
      AnyTogiJsxAttribute::TogiJsxSpreadAttribute(it) => &it.syntax,
    }
  }

  fn into_syntax(self) -> SyntaxNode {
    match self {
      AnyTogiJsxAttribute::TogiJsxAttribute(it) => it.syntax,
      AnyTogiJsxAttribute::TogiJsxSpreadAttribute(it) => it.syntax,
    }
  }
}
impl std::fmt::Debug for AnyTogiJsxAttribute {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    match self {
      AnyTogiJsxAttribute::TogiJsxAttribute(it) => std::fmt::Debug::fmt(it, f),
      AnyTogiJsxAttribute::TogiJsxSpreadAttribute(it) => std::fmt::Debug::fmt(it, f),
    }
  }
}
impl From<AnyTogiJsxAttribute> for SyntaxNode {
  fn from(n: AnyTogiJsxAttribute) -> SyntaxNode {
    match n {
      AnyTogiJsxAttribute::TogiJsxAttribute(it) => it.into(),
      AnyTogiJsxAttribute::TogiJsxSpreadAttribute(it) => it.into(),
    }
  }
}
impl From<AnyTogiJsxAttribute> for SyntaxElement {
  fn from(n: AnyTogiJsxAttribute) -> SyntaxElement {
    let node: SyntaxNode = n.into();
    node.into()
  }
}
impl From<TogiJsxElementExpression> for AnyTogiJsxAttributeValue {
  fn from(node: TogiJsxElementExpression) -> AnyTogiJsxAttributeValue {
    AnyTogiJsxAttributeValue::TogiJsxElementExpression(node)
  }
}
impl From<TogiJsxExpressionAttributeValue> for AnyTogiJsxAttributeValue {
  fn from(node: TogiJsxExpressionAttributeValue) -> AnyTogiJsxAttributeValue {
    AnyTogiJsxAttributeValue::TogiJsxExpressionAttributeValue(node)
  }
}
impl From<TogiJsxFragmentExpression> for AnyTogiJsxAttributeValue {
  fn from(node: TogiJsxFragmentExpression) -> AnyTogiJsxAttributeValue {
    AnyTogiJsxAttributeValue::TogiJsxFragmentExpression(node)
  }
}
impl From<TogiJsxSelfClosingElementExpression> for AnyTogiJsxAttributeValue {
  fn from(node: TogiJsxSelfClosingElementExpression) -> AnyTogiJsxAttributeValue {
    AnyTogiJsxAttributeValue::TogiJsxSelfClosingElementExpression(node)
  }
}
impl From<TogiJsxString> for AnyTogiJsxAttributeValue {
  fn from(node: TogiJsxString) -> AnyTogiJsxAttributeValue {
    AnyTogiJsxAttributeValue::TogiJsxString(node)
  }
}
impl From<TogiStringLiteralExpression> for AnyTogiJsxAttributeValue {
  fn from(node: TogiStringLiteralExpression) -> AnyTogiJsxAttributeValue {
    AnyTogiJsxAttributeValue::TogiStringLiteralExpression(node)
  }
}
impl From<TogiTemplateExpression> for AnyTogiJsxAttributeValue {
  fn from(node: TogiTemplateExpression) -> AnyTogiJsxAttributeValue {
    AnyTogiJsxAttributeValue::TogiTemplateExpression(node)
  }
}
impl AstNode for AnyTogiJsxAttributeValue {
  type Language = Language;

  const KIND_SET: SyntaxKindSet<Language> = TogiJsxElementExpression::KIND_SET
    .union(TogiJsxExpressionAttributeValue::KIND_SET)
    .union(TogiJsxFragmentExpression::KIND_SET)
    .union(TogiJsxSelfClosingElementExpression::KIND_SET)
    .union(TogiJsxString::KIND_SET)
    .union(TogiStringLiteralExpression::KIND_SET)
    .union(TogiTemplateExpression::KIND_SET);

  fn can_cast(kind: SyntaxKind) -> bool {
    matches!(
      kind,
      TOGI_JSX_ELEMENT_EXPRESSION
        | TOGI_JSX_EXPRESSION_ATTRIBUTE_VALUE
        | TOGI_JSX_FRAGMENT_EXPRESSION
        | TOGI_JSX_SELF_CLOSING_ELEMENT_EXPRESSION
        | TOGI_JSX_STRING
        | TOGI_STRING_LITERAL_EXPRESSION
        | TOGI_TEMPLATE_EXPRESSION
    )
  }

  fn cast(syntax: SyntaxNode) -> Option<Self> {
    let res = match syntax.kind() {
      TOGI_JSX_ELEMENT_EXPRESSION =>
        AnyTogiJsxAttributeValue::TogiJsxElementExpression(TogiJsxElementExpression { syntax }),
      TOGI_JSX_EXPRESSION_ATTRIBUTE_VALUE =>
        AnyTogiJsxAttributeValue::TogiJsxExpressionAttributeValue(TogiJsxExpressionAttributeValue {
          syntax,
        }),
      TOGI_JSX_FRAGMENT_EXPRESSION =>
        AnyTogiJsxAttributeValue::TogiJsxFragmentExpression(TogiJsxFragmentExpression { syntax }),
      TOGI_JSX_SELF_CLOSING_ELEMENT_EXPRESSION =>
        AnyTogiJsxAttributeValue::TogiJsxSelfClosingElementExpression(
          TogiJsxSelfClosingElementExpression { syntax },
        ),
      TOGI_JSX_STRING => AnyTogiJsxAttributeValue::TogiJsxString(TogiJsxString { syntax }),
      TOGI_STRING_LITERAL_EXPRESSION =>
        AnyTogiJsxAttributeValue::TogiStringLiteralExpression(TogiStringLiteralExpression {
          syntax,
        }),
      TOGI_TEMPLATE_EXPRESSION =>
        AnyTogiJsxAttributeValue::TogiTemplateExpression(TogiTemplateExpression { syntax }),
      _ => return None,
    };
    Some(res)
  }

  fn syntax(&self) -> &SyntaxNode {
    match self {
      AnyTogiJsxAttributeValue::TogiJsxElementExpression(it) => &it.syntax,
      AnyTogiJsxAttributeValue::TogiJsxExpressionAttributeValue(it) => &it.syntax,
      AnyTogiJsxAttributeValue::TogiJsxFragmentExpression(it) => &it.syntax,
      AnyTogiJsxAttributeValue::TogiJsxSelfClosingElementExpression(it) => &it.syntax,
      AnyTogiJsxAttributeValue::TogiJsxString(it) => &it.syntax,
      AnyTogiJsxAttributeValue::TogiStringLiteralExpression(it) => &it.syntax,
      AnyTogiJsxAttributeValue::TogiTemplateExpression(it) => &it.syntax,
    }
  }

  fn into_syntax(self) -> SyntaxNode {
    match self {
      AnyTogiJsxAttributeValue::TogiJsxElementExpression(it) => it.syntax,
      AnyTogiJsxAttributeValue::TogiJsxExpressionAttributeValue(it) => it.syntax,
      AnyTogiJsxAttributeValue::TogiJsxFragmentExpression(it) => it.syntax,
      AnyTogiJsxAttributeValue::TogiJsxSelfClosingElementExpression(it) => it.syntax,
      AnyTogiJsxAttributeValue::TogiJsxString(it) => it.syntax,
      AnyTogiJsxAttributeValue::TogiStringLiteralExpression(it) => it.syntax,
      AnyTogiJsxAttributeValue::TogiTemplateExpression(it) => it.syntax,
    }
  }
}
impl std::fmt::Debug for AnyTogiJsxAttributeValue {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    match self {
      AnyTogiJsxAttributeValue::TogiJsxElementExpression(it) => std::fmt::Debug::fmt(it, f),
      AnyTogiJsxAttributeValue::TogiJsxExpressionAttributeValue(it) => std::fmt::Debug::fmt(it, f),
      AnyTogiJsxAttributeValue::TogiJsxFragmentExpression(it) => std::fmt::Debug::fmt(it, f),
      AnyTogiJsxAttributeValue::TogiJsxSelfClosingElementExpression(it) =>
        std::fmt::Debug::fmt(it, f),
      AnyTogiJsxAttributeValue::TogiJsxString(it) => std::fmt::Debug::fmt(it, f),
      AnyTogiJsxAttributeValue::TogiStringLiteralExpression(it) => std::fmt::Debug::fmt(it, f),
      AnyTogiJsxAttributeValue::TogiTemplateExpression(it) => std::fmt::Debug::fmt(it, f),
    }
  }
}
impl From<AnyTogiJsxAttributeValue> for SyntaxNode {
  fn from(n: AnyTogiJsxAttributeValue) -> SyntaxNode {
    match n {
      AnyTogiJsxAttributeValue::TogiJsxElementExpression(it) => it.into(),
      AnyTogiJsxAttributeValue::TogiJsxExpressionAttributeValue(it) => it.into(),
      AnyTogiJsxAttributeValue::TogiJsxFragmentExpression(it) => it.into(),
      AnyTogiJsxAttributeValue::TogiJsxSelfClosingElementExpression(it) => it.into(),
      AnyTogiJsxAttributeValue::TogiJsxString(it) => it.into(),
      AnyTogiJsxAttributeValue::TogiStringLiteralExpression(it) => it.into(),
      AnyTogiJsxAttributeValue::TogiTemplateExpression(it) => it.into(),
    }
  }
}
impl From<AnyTogiJsxAttributeValue> for SyntaxElement {
  fn from(n: AnyTogiJsxAttributeValue) -> SyntaxElement {
    let node: SyntaxNode = n.into();
    node.into()
  }
}
impl From<TogiJsxElementExpression> for AnyTogiJsxChild {
  fn from(node: TogiJsxElementExpression) -> AnyTogiJsxChild {
    AnyTogiJsxChild::TogiJsxElementExpression(node)
  }
}
impl From<TogiJsxExpressionChild> for AnyTogiJsxChild {
  fn from(node: TogiJsxExpressionChild) -> AnyTogiJsxChild {
    AnyTogiJsxChild::TogiJsxExpressionChild(node)
  }
}
impl From<TogiJsxFragmentExpression> for AnyTogiJsxChild {
  fn from(node: TogiJsxFragmentExpression) -> AnyTogiJsxChild {
    AnyTogiJsxChild::TogiJsxFragmentExpression(node)
  }
}
impl From<TogiJsxSelfClosingElementExpression> for AnyTogiJsxChild {
  fn from(node: TogiJsxSelfClosingElementExpression) -> AnyTogiJsxChild {
    AnyTogiJsxChild::TogiJsxSelfClosingElementExpression(node)
  }
}
impl From<TogiJsxText> for AnyTogiJsxChild {
  fn from(node: TogiJsxText) -> AnyTogiJsxChild {
    AnyTogiJsxChild::TogiJsxText(node)
  }
}
impl AstNode for AnyTogiJsxChild {
  type Language = Language;

  const KIND_SET: SyntaxKindSet<Language> = TogiJsxElementExpression::KIND_SET
    .union(TogiJsxExpressionChild::KIND_SET)
    .union(TogiJsxFragmentExpression::KIND_SET)
    .union(TogiJsxSelfClosingElementExpression::KIND_SET)
    .union(TogiJsxText::KIND_SET);

  fn can_cast(kind: SyntaxKind) -> bool {
    matches!(
      kind,
      TOGI_JSX_ELEMENT_EXPRESSION
        | TOGI_JSX_EXPRESSION_CHILD
        | TOGI_JSX_FRAGMENT_EXPRESSION
        | TOGI_JSX_SELF_CLOSING_ELEMENT_EXPRESSION
        | TOGI_JSX_TEXT
    )
  }

  fn cast(syntax: SyntaxNode) -> Option<Self> {
    let res = match syntax.kind() {
      TOGI_JSX_ELEMENT_EXPRESSION =>
        AnyTogiJsxChild::TogiJsxElementExpression(TogiJsxElementExpression { syntax }),
      TOGI_JSX_EXPRESSION_CHILD =>
        AnyTogiJsxChild::TogiJsxExpressionChild(TogiJsxExpressionChild { syntax }),
      TOGI_JSX_FRAGMENT_EXPRESSION =>
        AnyTogiJsxChild::TogiJsxFragmentExpression(TogiJsxFragmentExpression { syntax }),
      TOGI_JSX_SELF_CLOSING_ELEMENT_EXPRESSION =>
        AnyTogiJsxChild::TogiJsxSelfClosingElementExpression(TogiJsxSelfClosingElementExpression {
          syntax,
        }),
      TOGI_JSX_TEXT => AnyTogiJsxChild::TogiJsxText(TogiJsxText { syntax }),
      _ => return None,
    };
    Some(res)
  }

  fn syntax(&self) -> &SyntaxNode {
    match self {
      AnyTogiJsxChild::TogiJsxElementExpression(it) => &it.syntax,
      AnyTogiJsxChild::TogiJsxExpressionChild(it) => &it.syntax,
      AnyTogiJsxChild::TogiJsxFragmentExpression(it) => &it.syntax,
      AnyTogiJsxChild::TogiJsxSelfClosingElementExpression(it) => &it.syntax,
      AnyTogiJsxChild::TogiJsxText(it) => &it.syntax,
    }
  }

  fn into_syntax(self) -> SyntaxNode {
    match self {
      AnyTogiJsxChild::TogiJsxElementExpression(it) => it.syntax,
      AnyTogiJsxChild::TogiJsxExpressionChild(it) => it.syntax,
      AnyTogiJsxChild::TogiJsxFragmentExpression(it) => it.syntax,
      AnyTogiJsxChild::TogiJsxSelfClosingElementExpression(it) => it.syntax,
      AnyTogiJsxChild::TogiJsxText(it) => it.syntax,
    }
  }
}
impl std::fmt::Debug for AnyTogiJsxChild {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    match self {
      AnyTogiJsxChild::TogiJsxElementExpression(it) => std::fmt::Debug::fmt(it, f),
      AnyTogiJsxChild::TogiJsxExpressionChild(it) => std::fmt::Debug::fmt(it, f),
      AnyTogiJsxChild::TogiJsxFragmentExpression(it) => std::fmt::Debug::fmt(it, f),
      AnyTogiJsxChild::TogiJsxSelfClosingElementExpression(it) => std::fmt::Debug::fmt(it, f),
      AnyTogiJsxChild::TogiJsxText(it) => std::fmt::Debug::fmt(it, f),
    }
  }
}
impl From<AnyTogiJsxChild> for SyntaxNode {
  fn from(n: AnyTogiJsxChild) -> SyntaxNode {
    match n {
      AnyTogiJsxChild::TogiJsxElementExpression(it) => it.into(),
      AnyTogiJsxChild::TogiJsxExpressionChild(it) => it.into(),
      AnyTogiJsxChild::TogiJsxFragmentExpression(it) => it.into(),
      AnyTogiJsxChild::TogiJsxSelfClosingElementExpression(it) => it.into(),
      AnyTogiJsxChild::TogiJsxText(it) => it.into(),
    }
  }
}
impl From<AnyTogiJsxChild> for SyntaxElement {
  fn from(n: AnyTogiJsxChild) -> SyntaxElement {
    let node: SyntaxNode = n.into();
    node.into()
  }
}
impl From<TogiJsxMemberName> for AnyTogiJsxTagName {
  fn from(node: TogiJsxMemberName) -> AnyTogiJsxTagName {
    AnyTogiJsxTagName::TogiJsxMemberName(node)
  }
}
impl From<TogiJsxName> for AnyTogiJsxTagName {
  fn from(node: TogiJsxName) -> AnyTogiJsxTagName {
    AnyTogiJsxTagName::TogiJsxName(node)
  }
}
impl From<TogiJsxNamespaceName> for AnyTogiJsxTagName {
  fn from(node: TogiJsxNamespaceName) -> AnyTogiJsxTagName {
    AnyTogiJsxTagName::TogiJsxNamespaceName(node)
  }
}
impl AstNode for AnyTogiJsxTagName {
  type Language = Language;

  const KIND_SET: SyntaxKindSet<Language> = TogiJsxMemberName::KIND_SET
    .union(TogiJsxName::KIND_SET)
    .union(TogiJsxNamespaceName::KIND_SET);

  fn can_cast(kind: SyntaxKind) -> bool {
    matches!(
      kind,
      TOGI_JSX_MEMBER_NAME | TOGI_JSX_NAME | TOGI_JSX_NAMESPACE_NAME
    )
  }

  fn cast(syntax: SyntaxNode) -> Option<Self> {
    let res = match syntax.kind() {
      TOGI_JSX_MEMBER_NAME => AnyTogiJsxTagName::TogiJsxMemberName(TogiJsxMemberName { syntax }),
      TOGI_JSX_NAME => AnyTogiJsxTagName::TogiJsxName(TogiJsxName { syntax }),
      TOGI_JSX_NAMESPACE_NAME =>
        AnyTogiJsxTagName::TogiJsxNamespaceName(TogiJsxNamespaceName { syntax }),
      _ => return None,
    };
    Some(res)
  }

  fn syntax(&self) -> &SyntaxNode {
    match self {
      AnyTogiJsxTagName::TogiJsxMemberName(it) => &it.syntax,
      AnyTogiJsxTagName::TogiJsxName(it) => &it.syntax,
      AnyTogiJsxTagName::TogiJsxNamespaceName(it) => &it.syntax,
    }
  }

  fn into_syntax(self) -> SyntaxNode {
    match self {
      AnyTogiJsxTagName::TogiJsxMemberName(it) => it.syntax,
      AnyTogiJsxTagName::TogiJsxName(it) => it.syntax,
      AnyTogiJsxTagName::TogiJsxNamespaceName(it) => it.syntax,
    }
  }
}
impl std::fmt::Debug for AnyTogiJsxTagName {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    match self {
      AnyTogiJsxTagName::TogiJsxMemberName(it) => std::fmt::Debug::fmt(it, f),
      AnyTogiJsxTagName::TogiJsxName(it) => std::fmt::Debug::fmt(it, f),
      AnyTogiJsxTagName::TogiJsxNamespaceName(it) => std::fmt::Debug::fmt(it, f),
    }
  }
}
impl From<AnyTogiJsxTagName> for SyntaxNode {
  fn from(n: AnyTogiJsxTagName) -> SyntaxNode {
    match n {
      AnyTogiJsxTagName::TogiJsxMemberName(it) => it.into(),
      AnyTogiJsxTagName::TogiJsxName(it) => it.into(),
      AnyTogiJsxTagName::TogiJsxNamespaceName(it) => it.into(),
    }
  }
}
impl From<AnyTogiJsxTagName> for SyntaxElement {
  fn from(n: AnyTogiJsxTagName) -> SyntaxElement {
    let node: SyntaxNode = n.into();
    node.into()
  }
}
impl From<TogiName> for AnyTogiPathSegment {
  fn from(node: TogiName) -> AnyTogiPathSegment {
    AnyTogiPathSegment::TogiName(node)
  }
}
impl From<TogiSelf> for AnyTogiPathSegment {
  fn from(node: TogiSelf) -> AnyTogiPathSegment {
    AnyTogiPathSegment::TogiSelf(node)
  }
}
impl AstNode for AnyTogiPathSegment {
  type Language = Language;

  const KIND_SET: SyntaxKindSet<Language> = TogiName::KIND_SET.union(TogiSelf::KIND_SET);

  fn can_cast(kind: SyntaxKind) -> bool {
    matches!(kind, TOGI_NAME | TOGI_SELF)
  }

  fn cast(syntax: SyntaxNode) -> Option<Self> {
    let res = match syntax.kind() {
      TOGI_NAME => AnyTogiPathSegment::TogiName(TogiName { syntax }),
      TOGI_SELF => AnyTogiPathSegment::TogiSelf(TogiSelf { syntax }),
      _ => return None,
    };
    Some(res)
  }

  fn syntax(&self) -> &SyntaxNode {
    match self {
      AnyTogiPathSegment::TogiName(it) => &it.syntax,
      AnyTogiPathSegment::TogiSelf(it) => &it.syntax,
    }
  }

  fn into_syntax(self) -> SyntaxNode {
    match self {
      AnyTogiPathSegment::TogiName(it) => it.syntax,
      AnyTogiPathSegment::TogiSelf(it) => it.syntax,
    }
  }
}
impl std::fmt::Debug for AnyTogiPathSegment {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    match self {
      AnyTogiPathSegment::TogiName(it) => std::fmt::Debug::fmt(it, f),
      AnyTogiPathSegment::TogiSelf(it) => std::fmt::Debug::fmt(it, f),
    }
  }
}
impl From<AnyTogiPathSegment> for SyntaxNode {
  fn from(n: AnyTogiPathSegment) -> SyntaxNode {
    match n {
      AnyTogiPathSegment::TogiName(it) => it.into(),
      AnyTogiPathSegment::TogiSelf(it) => it.into(),
    }
  }
}
impl From<AnyTogiPathSegment> for SyntaxElement {
  fn from(n: AnyTogiPathSegment) -> SyntaxElement {
    let node: SyntaxNode = n.into();
    node.into()
  }
}
impl From<TogiBogusPattern> for AnyTogiPattern {
  fn from(node: TogiBogusPattern) -> AnyTogiPattern {
    AnyTogiPattern::TogiBogusPattern(node)
  }
}
impl From<TogiIdentifierPattern> for AnyTogiPattern {
  fn from(node: TogiIdentifierPattern) -> AnyTogiPattern {
    AnyTogiPattern::TogiIdentifierPattern(node)
  }
}
impl From<TogiTuplePattern> for AnyTogiPattern {
  fn from(node: TogiTuplePattern) -> AnyTogiPattern {
    AnyTogiPattern::TogiTuplePattern(node)
  }
}
impl From<TogiVariantPattern> for AnyTogiPattern {
  fn from(node: TogiVariantPattern) -> AnyTogiPattern {
    AnyTogiPattern::TogiVariantPattern(node)
  }
}
impl From<TogiWildcardPattern> for AnyTogiPattern {
  fn from(node: TogiWildcardPattern) -> AnyTogiPattern {
    AnyTogiPattern::TogiWildcardPattern(node)
  }
}
impl AstNode for AnyTogiPattern {
  type Language = Language;

  const KIND_SET: SyntaxKindSet<Language> = TogiBogusPattern::KIND_SET
    .union(TogiIdentifierPattern::KIND_SET)
    .union(TogiTuplePattern::KIND_SET)
    .union(TogiVariantPattern::KIND_SET)
    .union(TogiWildcardPattern::KIND_SET);

  fn can_cast(kind: SyntaxKind) -> bool {
    matches!(
      kind,
      TOGI_BOGUS_PATTERN
        | TOGI_IDENTIFIER_PATTERN
        | TOGI_TUPLE_PATTERN
        | TOGI_VARIANT_PATTERN
        | TOGI_WILDCARD_PATTERN
    )
  }

  fn cast(syntax: SyntaxNode) -> Option<Self> {
    let res = match syntax.kind() {
      TOGI_BOGUS_PATTERN => AnyTogiPattern::TogiBogusPattern(TogiBogusPattern { syntax }),
      TOGI_IDENTIFIER_PATTERN =>
        AnyTogiPattern::TogiIdentifierPattern(TogiIdentifierPattern { syntax }),
      TOGI_TUPLE_PATTERN => AnyTogiPattern::TogiTuplePattern(TogiTuplePattern { syntax }),
      TOGI_VARIANT_PATTERN => AnyTogiPattern::TogiVariantPattern(TogiVariantPattern { syntax }),
      TOGI_WILDCARD_PATTERN => AnyTogiPattern::TogiWildcardPattern(TogiWildcardPattern { syntax }),
      _ => return None,
    };
    Some(res)
  }

  fn syntax(&self) -> &SyntaxNode {
    match self {
      AnyTogiPattern::TogiBogusPattern(it) => &it.syntax,
      AnyTogiPattern::TogiIdentifierPattern(it) => &it.syntax,
      AnyTogiPattern::TogiTuplePattern(it) => &it.syntax,
      AnyTogiPattern::TogiVariantPattern(it) => &it.syntax,
      AnyTogiPattern::TogiWildcardPattern(it) => &it.syntax,
    }
  }

  fn into_syntax(self) -> SyntaxNode {
    match self {
      AnyTogiPattern::TogiBogusPattern(it) => it.syntax,
      AnyTogiPattern::TogiIdentifierPattern(it) => it.syntax,
      AnyTogiPattern::TogiTuplePattern(it) => it.syntax,
      AnyTogiPattern::TogiVariantPattern(it) => it.syntax,
      AnyTogiPattern::TogiWildcardPattern(it) => it.syntax,
    }
  }
}
impl std::fmt::Debug for AnyTogiPattern {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    match self {
      AnyTogiPattern::TogiBogusPattern(it) => std::fmt::Debug::fmt(it, f),
      AnyTogiPattern::TogiIdentifierPattern(it) => std::fmt::Debug::fmt(it, f),
      AnyTogiPattern::TogiTuplePattern(it) => std::fmt::Debug::fmt(it, f),
      AnyTogiPattern::TogiVariantPattern(it) => std::fmt::Debug::fmt(it, f),
      AnyTogiPattern::TogiWildcardPattern(it) => std::fmt::Debug::fmt(it, f),
    }
  }
}
impl From<AnyTogiPattern> for SyntaxNode {
  fn from(n: AnyTogiPattern) -> SyntaxNode {
    match n {
      AnyTogiPattern::TogiBogusPattern(it) => it.into(),
      AnyTogiPattern::TogiIdentifierPattern(it) => it.into(),
      AnyTogiPattern::TogiTuplePattern(it) => it.into(),
      AnyTogiPattern::TogiVariantPattern(it) => it.into(),
      AnyTogiPattern::TogiWildcardPattern(it) => it.into(),
    }
  }
}
impl From<AnyTogiPattern> for SyntaxElement {
  fn from(n: AnyTogiPattern) -> SyntaxElement {
    let node: SyntaxNode = n.into();
    node.into()
  }
}
impl From<TogiName> for AnyTogiRecordKey {
  fn from(node: TogiName) -> AnyTogiRecordKey {
    AnyTogiRecordKey::TogiName(node)
  }
}
impl From<TogiStringLiteralExpression> for AnyTogiRecordKey {
  fn from(node: TogiStringLiteralExpression) -> AnyTogiRecordKey {
    AnyTogiRecordKey::TogiStringLiteralExpression(node)
  }
}
impl AstNode for AnyTogiRecordKey {
  type Language = Language;

  const KIND_SET: SyntaxKindSet<Language> =
    TogiName::KIND_SET.union(TogiStringLiteralExpression::KIND_SET);

  fn can_cast(kind: SyntaxKind) -> bool {
    matches!(kind, TOGI_NAME | TOGI_STRING_LITERAL_EXPRESSION)
  }

  fn cast(syntax: SyntaxNode) -> Option<Self> {
    let res = match syntax.kind() {
      TOGI_NAME => AnyTogiRecordKey::TogiName(TogiName { syntax }),
      TOGI_STRING_LITERAL_EXPRESSION =>
        AnyTogiRecordKey::TogiStringLiteralExpression(TogiStringLiteralExpression { syntax }),
      _ => return None,
    };
    Some(res)
  }

  fn syntax(&self) -> &SyntaxNode {
    match self {
      AnyTogiRecordKey::TogiName(it) => &it.syntax,
      AnyTogiRecordKey::TogiStringLiteralExpression(it) => &it.syntax,
    }
  }

  fn into_syntax(self) -> SyntaxNode {
    match self {
      AnyTogiRecordKey::TogiName(it) => it.syntax,
      AnyTogiRecordKey::TogiStringLiteralExpression(it) => it.syntax,
    }
  }
}
impl std::fmt::Debug for AnyTogiRecordKey {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    match self {
      AnyTogiRecordKey::TogiName(it) => std::fmt::Debug::fmt(it, f),
      AnyTogiRecordKey::TogiStringLiteralExpression(it) => std::fmt::Debug::fmt(it, f),
    }
  }
}
impl From<AnyTogiRecordKey> for SyntaxNode {
  fn from(n: AnyTogiRecordKey) -> SyntaxNode {
    match n {
      AnyTogiRecordKey::TogiName(it) => it.into(),
      AnyTogiRecordKey::TogiStringLiteralExpression(it) => it.into(),
    }
  }
}
impl From<AnyTogiRecordKey> for SyntaxElement {
  fn from(n: AnyTogiRecordKey) -> SyntaxElement {
    let node: SyntaxNode = n.into();
    node.into()
  }
}
impl From<TogiRecordField> for AnyTogiRecordMember {
  fn from(node: TogiRecordField) -> AnyTogiRecordMember {
    AnyTogiRecordMember::TogiRecordField(node)
  }
}
impl From<TogiShorthandRecordField> for AnyTogiRecordMember {
  fn from(node: TogiShorthandRecordField) -> AnyTogiRecordMember {
    AnyTogiRecordMember::TogiShorthandRecordField(node)
  }
}
impl AstNode for AnyTogiRecordMember {
  type Language = Language;

  const KIND_SET: SyntaxKindSet<Language> =
    TogiRecordField::KIND_SET.union(TogiShorthandRecordField::KIND_SET);

  fn can_cast(kind: SyntaxKind) -> bool {
    matches!(kind, TOGI_RECORD_FIELD | TOGI_SHORTHAND_RECORD_FIELD)
  }

  fn cast(syntax: SyntaxNode) -> Option<Self> {
    let res = match syntax.kind() {
      TOGI_RECORD_FIELD => AnyTogiRecordMember::TogiRecordField(TogiRecordField { syntax }),
      TOGI_SHORTHAND_RECORD_FIELD =>
        AnyTogiRecordMember::TogiShorthandRecordField(TogiShorthandRecordField { syntax }),
      _ => return None,
    };
    Some(res)
  }

  fn syntax(&self) -> &SyntaxNode {
    match self {
      AnyTogiRecordMember::TogiRecordField(it) => &it.syntax,
      AnyTogiRecordMember::TogiShorthandRecordField(it) => &it.syntax,
    }
  }

  fn into_syntax(self) -> SyntaxNode {
    match self {
      AnyTogiRecordMember::TogiRecordField(it) => it.syntax,
      AnyTogiRecordMember::TogiShorthandRecordField(it) => it.syntax,
    }
  }
}
impl std::fmt::Debug for AnyTogiRecordMember {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    match self {
      AnyTogiRecordMember::TogiRecordField(it) => std::fmt::Debug::fmt(it, f),
      AnyTogiRecordMember::TogiShorthandRecordField(it) => std::fmt::Debug::fmt(it, f),
    }
  }
}
impl From<AnyTogiRecordMember> for SyntaxNode {
  fn from(n: AnyTogiRecordMember) -> SyntaxNode {
    match n {
      AnyTogiRecordMember::TogiRecordField(it) => it.into(),
      AnyTogiRecordMember::TogiShorthandRecordField(it) => it.into(),
    }
  }
}
impl From<AnyTogiRecordMember> for SyntaxElement {
  fn from(n: AnyTogiRecordMember) -> SyntaxElement {
    let node: SyntaxNode = n.into();
    node.into()
  }
}
impl From<TogiAssignmentStatement> for AnyTogiStatement {
  fn from(node: TogiAssignmentStatement) -> AnyTogiStatement {
    AnyTogiStatement::TogiAssignmentStatement(node)
  }
}
impl From<TogiBogusStatement> for AnyTogiStatement {
  fn from(node: TogiBogusStatement) -> AnyTogiStatement {
    AnyTogiStatement::TogiBogusStatement(node)
  }
}
impl From<TogiExpressionStatement> for AnyTogiStatement {
  fn from(node: TogiExpressionStatement) -> AnyTogiStatement {
    AnyTogiStatement::TogiExpressionStatement(node)
  }
}
impl From<TogiForStatement> for AnyTogiStatement {
  fn from(node: TogiForStatement) -> AnyTogiStatement {
    AnyTogiStatement::TogiForStatement(node)
  }
}
impl From<TogiLetStatement> for AnyTogiStatement {
  fn from(node: TogiLetStatement) -> AnyTogiStatement {
    AnyTogiStatement::TogiLetStatement(node)
  }
}
impl From<TogiReturnStatement> for AnyTogiStatement {
  fn from(node: TogiReturnStatement) -> AnyTogiStatement {
    AnyTogiStatement::TogiReturnStatement(node)
  }
}
impl AstNode for AnyTogiStatement {
  type Language = Language;

  const KIND_SET: SyntaxKindSet<Language> = TogiAssignmentStatement::KIND_SET
    .union(TogiBogusStatement::KIND_SET)
    .union(TogiExpressionStatement::KIND_SET)
    .union(TogiForStatement::KIND_SET)
    .union(TogiLetStatement::KIND_SET)
    .union(TogiReturnStatement::KIND_SET);

  fn can_cast(kind: SyntaxKind) -> bool {
    matches!(
      kind,
      TOGI_ASSIGNMENT_STATEMENT
        | TOGI_BOGUS_STATEMENT
        | TOGI_EXPRESSION_STATEMENT
        | TOGI_FOR_STATEMENT
        | TOGI_LET_STATEMENT
        | TOGI_RETURN_STATEMENT
    )
  }

  fn cast(syntax: SyntaxNode) -> Option<Self> {
    let res = match syntax.kind() {
      TOGI_ASSIGNMENT_STATEMENT =>
        AnyTogiStatement::TogiAssignmentStatement(TogiAssignmentStatement { syntax }),
      TOGI_BOGUS_STATEMENT => AnyTogiStatement::TogiBogusStatement(TogiBogusStatement { syntax }),
      TOGI_EXPRESSION_STATEMENT =>
        AnyTogiStatement::TogiExpressionStatement(TogiExpressionStatement { syntax }),
      TOGI_FOR_STATEMENT => AnyTogiStatement::TogiForStatement(TogiForStatement { syntax }),
      TOGI_LET_STATEMENT => AnyTogiStatement::TogiLetStatement(TogiLetStatement { syntax }),
      TOGI_RETURN_STATEMENT =>
        AnyTogiStatement::TogiReturnStatement(TogiReturnStatement { syntax }),
      _ => return None,
    };
    Some(res)
  }

  fn syntax(&self) -> &SyntaxNode {
    match self {
      AnyTogiStatement::TogiAssignmentStatement(it) => &it.syntax,
      AnyTogiStatement::TogiBogusStatement(it) => &it.syntax,
      AnyTogiStatement::TogiExpressionStatement(it) => &it.syntax,
      AnyTogiStatement::TogiForStatement(it) => &it.syntax,
      AnyTogiStatement::TogiLetStatement(it) => &it.syntax,
      AnyTogiStatement::TogiReturnStatement(it) => &it.syntax,
    }
  }

  fn into_syntax(self) -> SyntaxNode {
    match self {
      AnyTogiStatement::TogiAssignmentStatement(it) => it.syntax,
      AnyTogiStatement::TogiBogusStatement(it) => it.syntax,
      AnyTogiStatement::TogiExpressionStatement(it) => it.syntax,
      AnyTogiStatement::TogiForStatement(it) => it.syntax,
      AnyTogiStatement::TogiLetStatement(it) => it.syntax,
      AnyTogiStatement::TogiReturnStatement(it) => it.syntax,
    }
  }
}
impl std::fmt::Debug for AnyTogiStatement {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    match self {
      AnyTogiStatement::TogiAssignmentStatement(it) => std::fmt::Debug::fmt(it, f),
      AnyTogiStatement::TogiBogusStatement(it) => std::fmt::Debug::fmt(it, f),
      AnyTogiStatement::TogiExpressionStatement(it) => std::fmt::Debug::fmt(it, f),
      AnyTogiStatement::TogiForStatement(it) => std::fmt::Debug::fmt(it, f),
      AnyTogiStatement::TogiLetStatement(it) => std::fmt::Debug::fmt(it, f),
      AnyTogiStatement::TogiReturnStatement(it) => std::fmt::Debug::fmt(it, f),
    }
  }
}
impl From<AnyTogiStatement> for SyntaxNode {
  fn from(n: AnyTogiStatement) -> SyntaxNode {
    match n {
      AnyTogiStatement::TogiAssignmentStatement(it) => it.into(),
      AnyTogiStatement::TogiBogusStatement(it) => it.into(),
      AnyTogiStatement::TogiExpressionStatement(it) => it.into(),
      AnyTogiStatement::TogiForStatement(it) => it.into(),
      AnyTogiStatement::TogiLetStatement(it) => it.into(),
      AnyTogiStatement::TogiReturnStatement(it) => it.into(),
    }
  }
}
impl From<AnyTogiStatement> for SyntaxElement {
  fn from(n: AnyTogiStatement) -> SyntaxElement {
    let node: SyntaxNode = n.into();
    node.into()
  }
}
impl From<TogiBogusType> for AnyTogiType {
  fn from(node: TogiBogusType) -> AnyTogiType {
    AnyTogiType::TogiBogusType(node)
  }
}
impl From<TogiReferenceType> for AnyTogiType {
  fn from(node: TogiReferenceType) -> AnyTogiType {
    AnyTogiType::TogiReferenceType(node)
  }
}
impl AstNode for AnyTogiType {
  type Language = Language;

  const KIND_SET: SyntaxKindSet<Language> =
    TogiBogusType::KIND_SET.union(TogiReferenceType::KIND_SET);

  fn can_cast(kind: SyntaxKind) -> bool {
    matches!(kind, TOGI_BOGUS_TYPE | TOGI_REFERENCE_TYPE)
  }

  fn cast(syntax: SyntaxNode) -> Option<Self> {
    let res = match syntax.kind() {
      TOGI_BOGUS_TYPE => AnyTogiType::TogiBogusType(TogiBogusType { syntax }),
      TOGI_REFERENCE_TYPE => AnyTogiType::TogiReferenceType(TogiReferenceType { syntax }),
      _ => return None,
    };
    Some(res)
  }

  fn syntax(&self) -> &SyntaxNode {
    match self {
      AnyTogiType::TogiBogusType(it) => &it.syntax,
      AnyTogiType::TogiReferenceType(it) => &it.syntax,
    }
  }

  fn into_syntax(self) -> SyntaxNode {
    match self {
      AnyTogiType::TogiBogusType(it) => it.syntax,
      AnyTogiType::TogiReferenceType(it) => it.syntax,
    }
  }
}
impl std::fmt::Debug for AnyTogiType {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    match self {
      AnyTogiType::TogiBogusType(it) => std::fmt::Debug::fmt(it, f),
      AnyTogiType::TogiReferenceType(it) => std::fmt::Debug::fmt(it, f),
    }
  }
}
impl From<AnyTogiType> for SyntaxNode {
  fn from(n: AnyTogiType) -> SyntaxNode {
    match n {
      AnyTogiType::TogiBogusType(it) => it.into(),
      AnyTogiType::TogiReferenceType(it) => it.into(),
    }
  }
}
impl From<AnyTogiType> for SyntaxElement {
  fn from(n: AnyTogiType) -> SyntaxElement {
    let node: SyntaxNode = n.into();
    node.into()
  }
}
impl std::fmt::Display for AnyTogiArgument {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    std::fmt::Display::fmt(self.syntax(), f)
  }
}
impl std::fmt::Display for AnyTogiElseBody {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    std::fmt::Display::fmt(self.syntax(), f)
  }
}
impl std::fmt::Display for AnyTogiExpression {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    std::fmt::Display::fmt(self.syntax(), f)
  }
}
impl std::fmt::Display for AnyTogiFunctionBody {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    std::fmt::Display::fmt(self.syntax(), f)
  }
}
impl std::fmt::Display for AnyTogiIfCondition {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    std::fmt::Display::fmt(self.syntax(), f)
  }
}
impl std::fmt::Display for AnyTogiItem {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    std::fmt::Display::fmt(self.syntax(), f)
  }
}
impl std::fmt::Display for AnyTogiJsxAttribute {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    std::fmt::Display::fmt(self.syntax(), f)
  }
}
impl std::fmt::Display for AnyTogiJsxAttributeValue {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    std::fmt::Display::fmt(self.syntax(), f)
  }
}
impl std::fmt::Display for AnyTogiJsxChild {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    std::fmt::Display::fmt(self.syntax(), f)
  }
}
impl std::fmt::Display for AnyTogiJsxTagName {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    std::fmt::Display::fmt(self.syntax(), f)
  }
}
impl std::fmt::Display for AnyTogiPathSegment {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    std::fmt::Display::fmt(self.syntax(), f)
  }
}
impl std::fmt::Display for AnyTogiPattern {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    std::fmt::Display::fmt(self.syntax(), f)
  }
}
impl std::fmt::Display for AnyTogiRecordKey {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    std::fmt::Display::fmt(self.syntax(), f)
  }
}
impl std::fmt::Display for AnyTogiRecordMember {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    std::fmt::Display::fmt(self.syntax(), f)
  }
}
impl std::fmt::Display for AnyTogiStatement {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    std::fmt::Display::fmt(self.syntax(), f)
  }
}
impl std::fmt::Display for AnyTogiType {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    std::fmt::Display::fmt(self.syntax(), f)
  }
}
impl std::fmt::Display for TogiArrayExpression {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    std::fmt::Display::fmt(self.syntax(), f)
  }
}
impl std::fmt::Display for TogiAssignmentStatement {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    std::fmt::Display::fmt(self.syntax(), f)
  }
}
impl std::fmt::Display for TogiAwaitExpression {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    std::fmt::Display::fmt(self.syntax(), f)
  }
}
impl std::fmt::Display for TogiBinaryExpression {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    std::fmt::Display::fmt(self.syntax(), f)
  }
}
impl std::fmt::Display for TogiBlockExpression {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    std::fmt::Display::fmt(self.syntax(), f)
  }
}
impl std::fmt::Display for TogiBooleanLiteralExpression {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    std::fmt::Display::fmt(self.syntax(), f)
  }
}
impl std::fmt::Display for TogiCallArguments {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    std::fmt::Display::fmt(self.syntax(), f)
  }
}
impl std::fmt::Display for TogiCallExpression {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    std::fmt::Display::fmt(self.syntax(), f)
  }
}
impl std::fmt::Display for TogiClosureExpression {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    std::fmt::Display::fmt(self.syntax(), f)
  }
}
impl std::fmt::Display for TogiElseClause {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    std::fmt::Display::fmt(self.syntax(), f)
  }
}
impl std::fmt::Display for TogiExpressionBody {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    std::fmt::Display::fmt(self.syntax(), f)
  }
}
impl std::fmt::Display for TogiExpressionCondition {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    std::fmt::Display::fmt(self.syntax(), f)
  }
}
impl std::fmt::Display for TogiExpressionStatement {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    std::fmt::Display::fmt(self.syntax(), f)
  }
}
impl std::fmt::Display for TogiFnDeclaration {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    std::fmt::Display::fmt(self.syntax(), f)
  }
}
impl std::fmt::Display for TogiForStatement {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    std::fmt::Display::fmt(self.syntax(), f)
  }
}
impl std::fmt::Display for TogiIdentifierPattern {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    std::fmt::Display::fmt(self.syntax(), f)
  }
}
impl std::fmt::Display for TogiIfExpression {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    std::fmt::Display::fmt(self.syntax(), f)
  }
}
impl std::fmt::Display for TogiIndexExpression {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    std::fmt::Display::fmt(self.syntax(), f)
  }
}
impl std::fmt::Display for TogiJsxAttribute {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    std::fmt::Display::fmt(self.syntax(), f)
  }
}
impl std::fmt::Display for TogiJsxAttributeInitializerClause {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    std::fmt::Display::fmt(self.syntax(), f)
  }
}
impl std::fmt::Display for TogiJsxClosingElement {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    std::fmt::Display::fmt(self.syntax(), f)
  }
}
impl std::fmt::Display for TogiJsxClosingFragment {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    std::fmt::Display::fmt(self.syntax(), f)
  }
}
impl std::fmt::Display for TogiJsxElementExpression {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    std::fmt::Display::fmt(self.syntax(), f)
  }
}
impl std::fmt::Display for TogiJsxExpressionAttributeValue {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    std::fmt::Display::fmt(self.syntax(), f)
  }
}
impl std::fmt::Display for TogiJsxExpressionChild {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    std::fmt::Display::fmt(self.syntax(), f)
  }
}
impl std::fmt::Display for TogiJsxFragmentExpression {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    std::fmt::Display::fmt(self.syntax(), f)
  }
}
impl std::fmt::Display for TogiJsxMemberName {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    std::fmt::Display::fmt(self.syntax(), f)
  }
}
impl std::fmt::Display for TogiJsxName {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    std::fmt::Display::fmt(self.syntax(), f)
  }
}
impl std::fmt::Display for TogiJsxNamespaceName {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    std::fmt::Display::fmt(self.syntax(), f)
  }
}
impl std::fmt::Display for TogiJsxOpeningElement {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    std::fmt::Display::fmt(self.syntax(), f)
  }
}
impl std::fmt::Display for TogiJsxOpeningFragment {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    std::fmt::Display::fmt(self.syntax(), f)
  }
}
impl std::fmt::Display for TogiJsxSelfClosingElementExpression {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    std::fmt::Display::fmt(self.syntax(), f)
  }
}
impl std::fmt::Display for TogiJsxSpreadAttribute {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    std::fmt::Display::fmt(self.syntax(), f)
  }
}
impl std::fmt::Display for TogiJsxString {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    std::fmt::Display::fmt(self.syntax(), f)
  }
}
impl std::fmt::Display for TogiJsxText {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    std::fmt::Display::fmt(self.syntax(), f)
  }
}
impl std::fmt::Display for TogiLetCondition {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    std::fmt::Display::fmt(self.syntax(), f)
  }
}
impl std::fmt::Display for TogiLetElseClause {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    std::fmt::Display::fmt(self.syntax(), f)
  }
}
impl std::fmt::Display for TogiLetStatement {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    std::fmt::Display::fmt(self.syntax(), f)
  }
}
impl std::fmt::Display for TogiMemberExpression {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    std::fmt::Display::fmt(self.syntax(), f)
  }
}
impl std::fmt::Display for TogiModule {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    std::fmt::Display::fmt(self.syntax(), f)
  }
}
impl std::fmt::Display for TogiName {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    std::fmt::Display::fmt(self.syntax(), f)
  }
}
impl std::fmt::Display for TogiNamedArgument {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    std::fmt::Display::fmt(self.syntax(), f)
  }
}
impl std::fmt::Display for TogiNewExpression {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    std::fmt::Display::fmt(self.syntax(), f)
  }
}
impl std::fmt::Display for TogiNumberLiteralExpression {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    std::fmt::Display::fmt(self.syntax(), f)
  }
}
impl std::fmt::Display for TogiParameter {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    std::fmt::Display::fmt(self.syntax(), f)
  }
}
impl std::fmt::Display for TogiParameters {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    std::fmt::Display::fmt(self.syntax(), f)
  }
}
impl std::fmt::Display for TogiParenthesizedExpression {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    std::fmt::Display::fmt(self.syntax(), f)
  }
}
impl std::fmt::Display for TogiPathExpression {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    std::fmt::Display::fmt(self.syntax(), f)
  }
}
impl std::fmt::Display for TogiPipeExpression {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    std::fmt::Display::fmt(self.syntax(), f)
  }
}
impl std::fmt::Display for TogiPropagateExpression {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    std::fmt::Display::fmt(self.syntax(), f)
  }
}
impl std::fmt::Display for TogiRangeExpression {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    std::fmt::Display::fmt(self.syntax(), f)
  }
}
impl std::fmt::Display for TogiRecordExpression {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    std::fmt::Display::fmt(self.syntax(), f)
  }
}
impl std::fmt::Display for TogiRecordField {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    std::fmt::Display::fmt(self.syntax(), f)
  }
}
impl std::fmt::Display for TogiReferenceType {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    std::fmt::Display::fmt(self.syntax(), f)
  }
}
impl std::fmt::Display for TogiReturnStatement {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    std::fmt::Display::fmt(self.syntax(), f)
  }
}
impl std::fmt::Display for TogiSelf {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    std::fmt::Display::fmt(self.syntax(), f)
  }
}
impl std::fmt::Display for TogiShorthandRecordField {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    std::fmt::Display::fmt(self.syntax(), f)
  }
}
impl std::fmt::Display for TogiStringLiteralExpression {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    std::fmt::Display::fmt(self.syntax(), f)
  }
}
impl std::fmt::Display for TogiTemplateElement {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    std::fmt::Display::fmt(self.syntax(), f)
  }
}
impl std::fmt::Display for TogiTemplateExpression {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    std::fmt::Display::fmt(self.syntax(), f)
  }
}
impl std::fmt::Display for TogiTryExpression {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    std::fmt::Display::fmt(self.syntax(), f)
  }
}
impl std::fmt::Display for TogiTupleExpression {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    std::fmt::Display::fmt(self.syntax(), f)
  }
}
impl std::fmt::Display for TogiTuplePattern {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    std::fmt::Display::fmt(self.syntax(), f)
  }
}
impl std::fmt::Display for TogiTurbofish {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    std::fmt::Display::fmt(self.syntax(), f)
  }
}
impl std::fmt::Display for TogiTypeAnnotation {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    std::fmt::Display::fmt(self.syntax(), f)
  }
}
impl std::fmt::Display for TogiTypeArguments {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    std::fmt::Display::fmt(self.syntax(), f)
  }
}
impl std::fmt::Display for TogiUnaryExpression {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    std::fmt::Display::fmt(self.syntax(), f)
  }
}
impl std::fmt::Display for TogiVariantPattern {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    std::fmt::Display::fmt(self.syntax(), f)
  }
}
impl std::fmt::Display for TogiVariantPatternArguments {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    std::fmt::Display::fmt(self.syntax(), f)
  }
}
impl std::fmt::Display for TogiWildcardPattern {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    std::fmt::Display::fmt(self.syntax(), f)
  }
}
#[derive(Clone, PartialEq, Eq, Hash, Serialize)]
pub struct TogiBogus {
  syntax: SyntaxNode,
}
impl TogiBogus {
  /// Create an AstNode from a SyntaxNode without checking its kind
  ///
  /// # Safety
  /// This function must be guarded with a call to [AstNode::can_cast]
  /// or a match on [SyntaxNode::kind]
  #[inline]
  pub const fn new_unchecked(syntax: SyntaxNode) -> Self {
    Self { syntax }
  }

  pub fn items(&self) -> SyntaxElementChildren {
    support::elements(&self.syntax)
  }
}
impl AstNode for TogiBogus {
  type Language = Language;

  const KIND_SET: SyntaxKindSet<Language> =
    SyntaxKindSet::from_raw(RawSyntaxKind(TOGI_BOGUS as u16));

  fn can_cast(kind: SyntaxKind) -> bool {
    kind == TOGI_BOGUS
  }

  fn cast(syntax: SyntaxNode) -> Option<Self> {
    if Self::can_cast(syntax.kind()) {
      Some(Self { syntax })
    } else {
      None
    }
  }

  fn syntax(&self) -> &SyntaxNode {
    &self.syntax
  }

  fn into_syntax(self) -> SyntaxNode {
    self.syntax
  }
}
impl std::fmt::Debug for TogiBogus {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.debug_struct("TogiBogus")
      .field("items", &DebugSyntaxElementChildren(self.items()))
      .finish()
  }
}
impl From<TogiBogus> for SyntaxNode {
  fn from(n: TogiBogus) -> SyntaxNode {
    n.syntax
  }
}
impl From<TogiBogus> for SyntaxElement {
  fn from(n: TogiBogus) -> SyntaxElement {
    n.syntax.into()
  }
}
#[derive(Clone, PartialEq, Eq, Hash, Serialize)]
pub struct TogiBogusExpression {
  syntax: SyntaxNode,
}
impl TogiBogusExpression {
  /// Create an AstNode from a SyntaxNode without checking its kind
  ///
  /// # Safety
  /// This function must be guarded with a call to [AstNode::can_cast]
  /// or a match on [SyntaxNode::kind]
  #[inline]
  pub const fn new_unchecked(syntax: SyntaxNode) -> Self {
    Self { syntax }
  }

  pub fn items(&self) -> SyntaxElementChildren {
    support::elements(&self.syntax)
  }
}
impl AstNode for TogiBogusExpression {
  type Language = Language;

  const KIND_SET: SyntaxKindSet<Language> =
    SyntaxKindSet::from_raw(RawSyntaxKind(TOGI_BOGUS_EXPRESSION as u16));

  fn can_cast(kind: SyntaxKind) -> bool {
    kind == TOGI_BOGUS_EXPRESSION
  }

  fn cast(syntax: SyntaxNode) -> Option<Self> {
    if Self::can_cast(syntax.kind()) {
      Some(Self { syntax })
    } else {
      None
    }
  }

  fn syntax(&self) -> &SyntaxNode {
    &self.syntax
  }

  fn into_syntax(self) -> SyntaxNode {
    self.syntax
  }
}
impl std::fmt::Debug for TogiBogusExpression {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.debug_struct("TogiBogusExpression")
      .field("items", &DebugSyntaxElementChildren(self.items()))
      .finish()
  }
}
impl From<TogiBogusExpression> for SyntaxNode {
  fn from(n: TogiBogusExpression) -> SyntaxNode {
    n.syntax
  }
}
impl From<TogiBogusExpression> for SyntaxElement {
  fn from(n: TogiBogusExpression) -> SyntaxElement {
    n.syntax.into()
  }
}
#[derive(Clone, PartialEq, Eq, Hash, Serialize)]
pub struct TogiBogusItem {
  syntax: SyntaxNode,
}
impl TogiBogusItem {
  /// Create an AstNode from a SyntaxNode without checking its kind
  ///
  /// # Safety
  /// This function must be guarded with a call to [AstNode::can_cast]
  /// or a match on [SyntaxNode::kind]
  #[inline]
  pub const fn new_unchecked(syntax: SyntaxNode) -> Self {
    Self { syntax }
  }

  pub fn items(&self) -> SyntaxElementChildren {
    support::elements(&self.syntax)
  }
}
impl AstNode for TogiBogusItem {
  type Language = Language;

  const KIND_SET: SyntaxKindSet<Language> =
    SyntaxKindSet::from_raw(RawSyntaxKind(TOGI_BOGUS_ITEM as u16));

  fn can_cast(kind: SyntaxKind) -> bool {
    kind == TOGI_BOGUS_ITEM
  }

  fn cast(syntax: SyntaxNode) -> Option<Self> {
    if Self::can_cast(syntax.kind()) {
      Some(Self { syntax })
    } else {
      None
    }
  }

  fn syntax(&self) -> &SyntaxNode {
    &self.syntax
  }

  fn into_syntax(self) -> SyntaxNode {
    self.syntax
  }
}
impl std::fmt::Debug for TogiBogusItem {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.debug_struct("TogiBogusItem")
      .field("items", &DebugSyntaxElementChildren(self.items()))
      .finish()
  }
}
impl From<TogiBogusItem> for SyntaxNode {
  fn from(n: TogiBogusItem) -> SyntaxNode {
    n.syntax
  }
}
impl From<TogiBogusItem> for SyntaxElement {
  fn from(n: TogiBogusItem) -> SyntaxElement {
    n.syntax.into()
  }
}
#[derive(Clone, PartialEq, Eq, Hash, Serialize)]
pub struct TogiBogusPattern {
  syntax: SyntaxNode,
}
impl TogiBogusPattern {
  /// Create an AstNode from a SyntaxNode without checking its kind
  ///
  /// # Safety
  /// This function must be guarded with a call to [AstNode::can_cast]
  /// or a match on [SyntaxNode::kind]
  #[inline]
  pub const fn new_unchecked(syntax: SyntaxNode) -> Self {
    Self { syntax }
  }

  pub fn items(&self) -> SyntaxElementChildren {
    support::elements(&self.syntax)
  }
}
impl AstNode for TogiBogusPattern {
  type Language = Language;

  const KIND_SET: SyntaxKindSet<Language> =
    SyntaxKindSet::from_raw(RawSyntaxKind(TOGI_BOGUS_PATTERN as u16));

  fn can_cast(kind: SyntaxKind) -> bool {
    kind == TOGI_BOGUS_PATTERN
  }

  fn cast(syntax: SyntaxNode) -> Option<Self> {
    if Self::can_cast(syntax.kind()) {
      Some(Self { syntax })
    } else {
      None
    }
  }

  fn syntax(&self) -> &SyntaxNode {
    &self.syntax
  }

  fn into_syntax(self) -> SyntaxNode {
    self.syntax
  }
}
impl std::fmt::Debug for TogiBogusPattern {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.debug_struct("TogiBogusPattern")
      .field("items", &DebugSyntaxElementChildren(self.items()))
      .finish()
  }
}
impl From<TogiBogusPattern> for SyntaxNode {
  fn from(n: TogiBogusPattern) -> SyntaxNode {
    n.syntax
  }
}
impl From<TogiBogusPattern> for SyntaxElement {
  fn from(n: TogiBogusPattern) -> SyntaxElement {
    n.syntax.into()
  }
}
#[derive(Clone, PartialEq, Eq, Hash, Serialize)]
pub struct TogiBogusStatement {
  syntax: SyntaxNode,
}
impl TogiBogusStatement {
  /// Create an AstNode from a SyntaxNode without checking its kind
  ///
  /// # Safety
  /// This function must be guarded with a call to [AstNode::can_cast]
  /// or a match on [SyntaxNode::kind]
  #[inline]
  pub const fn new_unchecked(syntax: SyntaxNode) -> Self {
    Self { syntax }
  }

  pub fn items(&self) -> SyntaxElementChildren {
    support::elements(&self.syntax)
  }
}
impl AstNode for TogiBogusStatement {
  type Language = Language;

  const KIND_SET: SyntaxKindSet<Language> =
    SyntaxKindSet::from_raw(RawSyntaxKind(TOGI_BOGUS_STATEMENT as u16));

  fn can_cast(kind: SyntaxKind) -> bool {
    kind == TOGI_BOGUS_STATEMENT
  }

  fn cast(syntax: SyntaxNode) -> Option<Self> {
    if Self::can_cast(syntax.kind()) {
      Some(Self { syntax })
    } else {
      None
    }
  }

  fn syntax(&self) -> &SyntaxNode {
    &self.syntax
  }

  fn into_syntax(self) -> SyntaxNode {
    self.syntax
  }
}
impl std::fmt::Debug for TogiBogusStatement {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.debug_struct("TogiBogusStatement")
      .field("items", &DebugSyntaxElementChildren(self.items()))
      .finish()
  }
}
impl From<TogiBogusStatement> for SyntaxNode {
  fn from(n: TogiBogusStatement) -> SyntaxNode {
    n.syntax
  }
}
impl From<TogiBogusStatement> for SyntaxElement {
  fn from(n: TogiBogusStatement) -> SyntaxElement {
    n.syntax.into()
  }
}
#[derive(Clone, PartialEq, Eq, Hash, Serialize)]
pub struct TogiBogusType {
  syntax: SyntaxNode,
}
impl TogiBogusType {
  /// Create an AstNode from a SyntaxNode without checking its kind
  ///
  /// # Safety
  /// This function must be guarded with a call to [AstNode::can_cast]
  /// or a match on [SyntaxNode::kind]
  #[inline]
  pub const fn new_unchecked(syntax: SyntaxNode) -> Self {
    Self { syntax }
  }

  pub fn items(&self) -> SyntaxElementChildren {
    support::elements(&self.syntax)
  }
}
impl AstNode for TogiBogusType {
  type Language = Language;

  const KIND_SET: SyntaxKindSet<Language> =
    SyntaxKindSet::from_raw(RawSyntaxKind(TOGI_BOGUS_TYPE as u16));

  fn can_cast(kind: SyntaxKind) -> bool {
    kind == TOGI_BOGUS_TYPE
  }

  fn cast(syntax: SyntaxNode) -> Option<Self> {
    if Self::can_cast(syntax.kind()) {
      Some(Self { syntax })
    } else {
      None
    }
  }

  fn syntax(&self) -> &SyntaxNode {
    &self.syntax
  }

  fn into_syntax(self) -> SyntaxNode {
    self.syntax
  }
}
impl std::fmt::Debug for TogiBogusType {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.debug_struct("TogiBogusType")
      .field("items", &DebugSyntaxElementChildren(self.items()))
      .finish()
  }
}
impl From<TogiBogusType> for SyntaxNode {
  fn from(n: TogiBogusType) -> SyntaxNode {
    n.syntax
  }
}
impl From<TogiBogusType> for SyntaxElement {
  fn from(n: TogiBogusType) -> SyntaxElement {
    n.syntax.into()
  }
}
#[derive(Clone, Eq, PartialEq, Hash)]
pub struct TogiArgumentList {
  syntax_list: SyntaxList,
}
impl TogiArgumentList {
  /// Create an AstNode from a SyntaxNode without checking its kind
  ///
  /// # Safety
  /// This function must be guarded with a call to [AstNode::can_cast]
  /// or a match on [SyntaxNode::kind]
  #[inline]
  pub fn new_unchecked(syntax: SyntaxNode) -> Self {
    Self {
      syntax_list: syntax.into_list(),
    }
  }
}
impl AstNode for TogiArgumentList {
  type Language = Language;

  const KIND_SET: SyntaxKindSet<Language> =
    SyntaxKindSet::from_raw(RawSyntaxKind(TOGI_ARGUMENT_LIST as u16));

  fn can_cast(kind: SyntaxKind) -> bool {
    kind == TOGI_ARGUMENT_LIST
  }

  fn cast(syntax: SyntaxNode) -> Option<TogiArgumentList> {
    if Self::can_cast(syntax.kind()) {
      Some(TogiArgumentList {
        syntax_list: syntax.into_list(),
      })
    } else {
      None
    }
  }

  fn syntax(&self) -> &SyntaxNode {
    self.syntax_list.node()
  }

  fn into_syntax(self) -> SyntaxNode {
    self.syntax_list.into_node()
  }
}
impl Serialize for TogiArgumentList {
  fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
  where
    S: Serializer,
  {
    let mut seq = serializer.serialize_seq(Some(self.len()))?;
    for e in self.iter() {
      seq.serialize_element(&e)?;
    }
    seq.end()
  }
}
impl AstSeparatedList for TogiArgumentList {
  type Language = Language;
  type Node = AnyTogiArgument;

  fn syntax_list(&self) -> &SyntaxList {
    &self.syntax_list
  }

  fn into_syntax_list(self) -> SyntaxList {
    self.syntax_list
  }
}
impl Debug for TogiArgumentList {
  fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
    f.write_str("TogiArgumentList ")?;
    f.debug_list().entries(self.elements()).finish()
  }
}
impl IntoIterator for TogiArgumentList {
  type IntoIter = AstSeparatedListNodesIterator<Language, AnyTogiArgument>;
  type Item = SyntaxResult<AnyTogiArgument>;

  fn into_iter(self) -> Self::IntoIter {
    self.iter()
  }
}
impl IntoIterator for &TogiArgumentList {
  type IntoIter = AstSeparatedListNodesIterator<Language, AnyTogiArgument>;
  type Item = SyntaxResult<AnyTogiArgument>;

  fn into_iter(self) -> Self::IntoIter {
    self.iter()
  }
}
#[derive(Clone, Eq, PartialEq, Hash)]
pub struct TogiArrayElementList {
  syntax_list: SyntaxList,
}
impl TogiArrayElementList {
  /// Create an AstNode from a SyntaxNode without checking its kind
  ///
  /// # Safety
  /// This function must be guarded with a call to [AstNode::can_cast]
  /// or a match on [SyntaxNode::kind]
  #[inline]
  pub fn new_unchecked(syntax: SyntaxNode) -> Self {
    Self {
      syntax_list: syntax.into_list(),
    }
  }
}
impl AstNode for TogiArrayElementList {
  type Language = Language;

  const KIND_SET: SyntaxKindSet<Language> =
    SyntaxKindSet::from_raw(RawSyntaxKind(TOGI_ARRAY_ELEMENT_LIST as u16));

  fn can_cast(kind: SyntaxKind) -> bool {
    kind == TOGI_ARRAY_ELEMENT_LIST
  }

  fn cast(syntax: SyntaxNode) -> Option<TogiArrayElementList> {
    if Self::can_cast(syntax.kind()) {
      Some(TogiArrayElementList {
        syntax_list: syntax.into_list(),
      })
    } else {
      None
    }
  }

  fn syntax(&self) -> &SyntaxNode {
    self.syntax_list.node()
  }

  fn into_syntax(self) -> SyntaxNode {
    self.syntax_list.into_node()
  }
}
impl Serialize for TogiArrayElementList {
  fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
  where
    S: Serializer,
  {
    let mut seq = serializer.serialize_seq(Some(self.len()))?;
    for e in self.iter() {
      seq.serialize_element(&e)?;
    }
    seq.end()
  }
}
impl AstSeparatedList for TogiArrayElementList {
  type Language = Language;
  type Node = AnyTogiExpression;

  fn syntax_list(&self) -> &SyntaxList {
    &self.syntax_list
  }

  fn into_syntax_list(self) -> SyntaxList {
    self.syntax_list
  }
}
impl Debug for TogiArrayElementList {
  fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
    f.write_str("TogiArrayElementList ")?;
    f.debug_list().entries(self.elements()).finish()
  }
}
impl IntoIterator for TogiArrayElementList {
  type IntoIter = AstSeparatedListNodesIterator<Language, AnyTogiExpression>;
  type Item = SyntaxResult<AnyTogiExpression>;

  fn into_iter(self) -> Self::IntoIter {
    self.iter()
  }
}
impl IntoIterator for &TogiArrayElementList {
  type IntoIter = AstSeparatedListNodesIterator<Language, AnyTogiExpression>;
  type Item = SyntaxResult<AnyTogiExpression>;

  fn into_iter(self) -> Self::IntoIter {
    self.iter()
  }
}
#[derive(Clone, Eq, PartialEq, Hash)]
pub struct TogiItemList {
  syntax_list: SyntaxList,
}
impl TogiItemList {
  /// Create an AstNode from a SyntaxNode without checking its kind
  ///
  /// # Safety
  /// This function must be guarded with a call to [AstNode::can_cast]
  /// or a match on [SyntaxNode::kind]
  #[inline]
  pub fn new_unchecked(syntax: SyntaxNode) -> Self {
    Self {
      syntax_list: syntax.into_list(),
    }
  }
}
impl AstNode for TogiItemList {
  type Language = Language;

  const KIND_SET: SyntaxKindSet<Language> =
    SyntaxKindSet::from_raw(RawSyntaxKind(TOGI_ITEM_LIST as u16));

  fn can_cast(kind: SyntaxKind) -> bool {
    kind == TOGI_ITEM_LIST
  }

  fn cast(syntax: SyntaxNode) -> Option<TogiItemList> {
    if Self::can_cast(syntax.kind()) {
      Some(TogiItemList {
        syntax_list: syntax.into_list(),
      })
    } else {
      None
    }
  }

  fn syntax(&self) -> &SyntaxNode {
    self.syntax_list.node()
  }

  fn into_syntax(self) -> SyntaxNode {
    self.syntax_list.into_node()
  }
}
impl Serialize for TogiItemList {
  fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
  where
    S: Serializer,
  {
    let mut seq = serializer.serialize_seq(Some(self.len()))?;
    for e in self.iter() {
      seq.serialize_element(&e)?;
    }
    seq.end()
  }
}
impl AstNodeList for TogiItemList {
  type Language = Language;
  type Node = AnyTogiItem;

  fn syntax_list(&self) -> &SyntaxList {
    &self.syntax_list
  }

  fn into_syntax_list(self) -> SyntaxList {
    self.syntax_list
  }
}
impl Debug for TogiItemList {
  fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
    f.write_str("TogiItemList ")?;
    f.debug_list().entries(self.iter()).finish()
  }
}
impl IntoIterator for &TogiItemList {
  type IntoIter = AstNodeListIterator<Language, AnyTogiItem>;
  type Item = AnyTogiItem;

  fn into_iter(self) -> Self::IntoIter {
    self.iter()
  }
}
impl IntoIterator for TogiItemList {
  type IntoIter = AstNodeListIterator<Language, AnyTogiItem>;
  type Item = AnyTogiItem;

  fn into_iter(self) -> Self::IntoIter {
    self.iter()
  }
}
#[derive(Clone, Eq, PartialEq, Hash)]
pub struct TogiJsxAttributeList {
  syntax_list: SyntaxList,
}
impl TogiJsxAttributeList {
  /// Create an AstNode from a SyntaxNode without checking its kind
  ///
  /// # Safety
  /// This function must be guarded with a call to [AstNode::can_cast]
  /// or a match on [SyntaxNode::kind]
  #[inline]
  pub fn new_unchecked(syntax: SyntaxNode) -> Self {
    Self {
      syntax_list: syntax.into_list(),
    }
  }
}
impl AstNode for TogiJsxAttributeList {
  type Language = Language;

  const KIND_SET: SyntaxKindSet<Language> =
    SyntaxKindSet::from_raw(RawSyntaxKind(TOGI_JSX_ATTRIBUTE_LIST as u16));

  fn can_cast(kind: SyntaxKind) -> bool {
    kind == TOGI_JSX_ATTRIBUTE_LIST
  }

  fn cast(syntax: SyntaxNode) -> Option<TogiJsxAttributeList> {
    if Self::can_cast(syntax.kind()) {
      Some(TogiJsxAttributeList {
        syntax_list: syntax.into_list(),
      })
    } else {
      None
    }
  }

  fn syntax(&self) -> &SyntaxNode {
    self.syntax_list.node()
  }

  fn into_syntax(self) -> SyntaxNode {
    self.syntax_list.into_node()
  }
}
impl Serialize for TogiJsxAttributeList {
  fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
  where
    S: Serializer,
  {
    let mut seq = serializer.serialize_seq(Some(self.len()))?;
    for e in self.iter() {
      seq.serialize_element(&e)?;
    }
    seq.end()
  }
}
impl AstNodeList for TogiJsxAttributeList {
  type Language = Language;
  type Node = AnyTogiJsxAttribute;

  fn syntax_list(&self) -> &SyntaxList {
    &self.syntax_list
  }

  fn into_syntax_list(self) -> SyntaxList {
    self.syntax_list
  }
}
impl Debug for TogiJsxAttributeList {
  fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
    f.write_str("TogiJsxAttributeList ")?;
    f.debug_list().entries(self.iter()).finish()
  }
}
impl IntoIterator for &TogiJsxAttributeList {
  type IntoIter = AstNodeListIterator<Language, AnyTogiJsxAttribute>;
  type Item = AnyTogiJsxAttribute;

  fn into_iter(self) -> Self::IntoIter {
    self.iter()
  }
}
impl IntoIterator for TogiJsxAttributeList {
  type IntoIter = AstNodeListIterator<Language, AnyTogiJsxAttribute>;
  type Item = AnyTogiJsxAttribute;

  fn into_iter(self) -> Self::IntoIter {
    self.iter()
  }
}
#[derive(Clone, Eq, PartialEq, Hash)]
pub struct TogiJsxChildList {
  syntax_list: SyntaxList,
}
impl TogiJsxChildList {
  /// Create an AstNode from a SyntaxNode without checking its kind
  ///
  /// # Safety
  /// This function must be guarded with a call to [AstNode::can_cast]
  /// or a match on [SyntaxNode::kind]
  #[inline]
  pub fn new_unchecked(syntax: SyntaxNode) -> Self {
    Self {
      syntax_list: syntax.into_list(),
    }
  }
}
impl AstNode for TogiJsxChildList {
  type Language = Language;

  const KIND_SET: SyntaxKindSet<Language> =
    SyntaxKindSet::from_raw(RawSyntaxKind(TOGI_JSX_CHILD_LIST as u16));

  fn can_cast(kind: SyntaxKind) -> bool {
    kind == TOGI_JSX_CHILD_LIST
  }

  fn cast(syntax: SyntaxNode) -> Option<TogiJsxChildList> {
    if Self::can_cast(syntax.kind()) {
      Some(TogiJsxChildList {
        syntax_list: syntax.into_list(),
      })
    } else {
      None
    }
  }

  fn syntax(&self) -> &SyntaxNode {
    self.syntax_list.node()
  }

  fn into_syntax(self) -> SyntaxNode {
    self.syntax_list.into_node()
  }
}
impl Serialize for TogiJsxChildList {
  fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
  where
    S: Serializer,
  {
    let mut seq = serializer.serialize_seq(Some(self.len()))?;
    for e in self.iter() {
      seq.serialize_element(&e)?;
    }
    seq.end()
  }
}
impl AstNodeList for TogiJsxChildList {
  type Language = Language;
  type Node = AnyTogiJsxChild;

  fn syntax_list(&self) -> &SyntaxList {
    &self.syntax_list
  }

  fn into_syntax_list(self) -> SyntaxList {
    self.syntax_list
  }
}
impl Debug for TogiJsxChildList {
  fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
    f.write_str("TogiJsxChildList ")?;
    f.debug_list().entries(self.iter()).finish()
  }
}
impl IntoIterator for &TogiJsxChildList {
  type IntoIter = AstNodeListIterator<Language, AnyTogiJsxChild>;
  type Item = AnyTogiJsxChild;

  fn into_iter(self) -> Self::IntoIter {
    self.iter()
  }
}
impl IntoIterator for TogiJsxChildList {
  type IntoIter = AstNodeListIterator<Language, AnyTogiJsxChild>;
  type Item = AnyTogiJsxChild;

  fn into_iter(self) -> Self::IntoIter {
    self.iter()
  }
}
#[derive(Clone, Eq, PartialEq, Hash)]
pub struct TogiParameterList {
  syntax_list: SyntaxList,
}
impl TogiParameterList {
  /// Create an AstNode from a SyntaxNode without checking its kind
  ///
  /// # Safety
  /// This function must be guarded with a call to [AstNode::can_cast]
  /// or a match on [SyntaxNode::kind]
  #[inline]
  pub fn new_unchecked(syntax: SyntaxNode) -> Self {
    Self {
      syntax_list: syntax.into_list(),
    }
  }
}
impl AstNode for TogiParameterList {
  type Language = Language;

  const KIND_SET: SyntaxKindSet<Language> =
    SyntaxKindSet::from_raw(RawSyntaxKind(TOGI_PARAMETER_LIST as u16));

  fn can_cast(kind: SyntaxKind) -> bool {
    kind == TOGI_PARAMETER_LIST
  }

  fn cast(syntax: SyntaxNode) -> Option<TogiParameterList> {
    if Self::can_cast(syntax.kind()) {
      Some(TogiParameterList {
        syntax_list: syntax.into_list(),
      })
    } else {
      None
    }
  }

  fn syntax(&self) -> &SyntaxNode {
    self.syntax_list.node()
  }

  fn into_syntax(self) -> SyntaxNode {
    self.syntax_list.into_node()
  }
}
impl Serialize for TogiParameterList {
  fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
  where
    S: Serializer,
  {
    let mut seq = serializer.serialize_seq(Some(self.len()))?;
    for e in self.iter() {
      seq.serialize_element(&e)?;
    }
    seq.end()
  }
}
impl AstSeparatedList for TogiParameterList {
  type Language = Language;
  type Node = TogiParameter;

  fn syntax_list(&self) -> &SyntaxList {
    &self.syntax_list
  }

  fn into_syntax_list(self) -> SyntaxList {
    self.syntax_list
  }
}
impl Debug for TogiParameterList {
  fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
    f.write_str("TogiParameterList ")?;
    f.debug_list().entries(self.elements()).finish()
  }
}
impl IntoIterator for TogiParameterList {
  type IntoIter = AstSeparatedListNodesIterator<Language, TogiParameter>;
  type Item = SyntaxResult<TogiParameter>;

  fn into_iter(self) -> Self::IntoIter {
    self.iter()
  }
}
impl IntoIterator for &TogiParameterList {
  type IntoIter = AstSeparatedListNodesIterator<Language, TogiParameter>;
  type Item = SyntaxResult<TogiParameter>;

  fn into_iter(self) -> Self::IntoIter {
    self.iter()
  }
}
#[derive(Clone, Eq, PartialEq, Hash)]
pub struct TogiPathSegmentList {
  syntax_list: SyntaxList,
}
impl TogiPathSegmentList {
  /// Create an AstNode from a SyntaxNode without checking its kind
  ///
  /// # Safety
  /// This function must be guarded with a call to [AstNode::can_cast]
  /// or a match on [SyntaxNode::kind]
  #[inline]
  pub fn new_unchecked(syntax: SyntaxNode) -> Self {
    Self {
      syntax_list: syntax.into_list(),
    }
  }
}
impl AstNode for TogiPathSegmentList {
  type Language = Language;

  const KIND_SET: SyntaxKindSet<Language> =
    SyntaxKindSet::from_raw(RawSyntaxKind(TOGI_PATH_SEGMENT_LIST as u16));

  fn can_cast(kind: SyntaxKind) -> bool {
    kind == TOGI_PATH_SEGMENT_LIST
  }

  fn cast(syntax: SyntaxNode) -> Option<TogiPathSegmentList> {
    if Self::can_cast(syntax.kind()) {
      Some(TogiPathSegmentList {
        syntax_list: syntax.into_list(),
      })
    } else {
      None
    }
  }

  fn syntax(&self) -> &SyntaxNode {
    self.syntax_list.node()
  }

  fn into_syntax(self) -> SyntaxNode {
    self.syntax_list.into_node()
  }
}
impl Serialize for TogiPathSegmentList {
  fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
  where
    S: Serializer,
  {
    let mut seq = serializer.serialize_seq(Some(self.len()))?;
    for e in self.iter() {
      seq.serialize_element(&e)?;
    }
    seq.end()
  }
}
impl AstSeparatedList for TogiPathSegmentList {
  type Language = Language;
  type Node = AnyTogiPathSegment;

  fn syntax_list(&self) -> &SyntaxList {
    &self.syntax_list
  }

  fn into_syntax_list(self) -> SyntaxList {
    self.syntax_list
  }
}
impl Debug for TogiPathSegmentList {
  fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
    f.write_str("TogiPathSegmentList ")?;
    f.debug_list().entries(self.elements()).finish()
  }
}
impl IntoIterator for TogiPathSegmentList {
  type IntoIter = AstSeparatedListNodesIterator<Language, AnyTogiPathSegment>;
  type Item = SyntaxResult<AnyTogiPathSegment>;

  fn into_iter(self) -> Self::IntoIter {
    self.iter()
  }
}
impl IntoIterator for &TogiPathSegmentList {
  type IntoIter = AstSeparatedListNodesIterator<Language, AnyTogiPathSegment>;
  type Item = SyntaxResult<AnyTogiPathSegment>;

  fn into_iter(self) -> Self::IntoIter {
    self.iter()
  }
}
#[derive(Clone, Eq, PartialEq, Hash)]
pub struct TogiPatternList {
  syntax_list: SyntaxList,
}
impl TogiPatternList {
  /// Create an AstNode from a SyntaxNode without checking its kind
  ///
  /// # Safety
  /// This function must be guarded with a call to [AstNode::can_cast]
  /// or a match on [SyntaxNode::kind]
  #[inline]
  pub fn new_unchecked(syntax: SyntaxNode) -> Self {
    Self {
      syntax_list: syntax.into_list(),
    }
  }
}
impl AstNode for TogiPatternList {
  type Language = Language;

  const KIND_SET: SyntaxKindSet<Language> =
    SyntaxKindSet::from_raw(RawSyntaxKind(TOGI_PATTERN_LIST as u16));

  fn can_cast(kind: SyntaxKind) -> bool {
    kind == TOGI_PATTERN_LIST
  }

  fn cast(syntax: SyntaxNode) -> Option<TogiPatternList> {
    if Self::can_cast(syntax.kind()) {
      Some(TogiPatternList {
        syntax_list: syntax.into_list(),
      })
    } else {
      None
    }
  }

  fn syntax(&self) -> &SyntaxNode {
    self.syntax_list.node()
  }

  fn into_syntax(self) -> SyntaxNode {
    self.syntax_list.into_node()
  }
}
impl Serialize for TogiPatternList {
  fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
  where
    S: Serializer,
  {
    let mut seq = serializer.serialize_seq(Some(self.len()))?;
    for e in self.iter() {
      seq.serialize_element(&e)?;
    }
    seq.end()
  }
}
impl AstSeparatedList for TogiPatternList {
  type Language = Language;
  type Node = AnyTogiPattern;

  fn syntax_list(&self) -> &SyntaxList {
    &self.syntax_list
  }

  fn into_syntax_list(self) -> SyntaxList {
    self.syntax_list
  }
}
impl Debug for TogiPatternList {
  fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
    f.write_str("TogiPatternList ")?;
    f.debug_list().entries(self.elements()).finish()
  }
}
impl IntoIterator for TogiPatternList {
  type IntoIter = AstSeparatedListNodesIterator<Language, AnyTogiPattern>;
  type Item = SyntaxResult<AnyTogiPattern>;

  fn into_iter(self) -> Self::IntoIter {
    self.iter()
  }
}
impl IntoIterator for &TogiPatternList {
  type IntoIter = AstSeparatedListNodesIterator<Language, AnyTogiPattern>;
  type Item = SyntaxResult<AnyTogiPattern>;

  fn into_iter(self) -> Self::IntoIter {
    self.iter()
  }
}
#[derive(Clone, Eq, PartialEq, Hash)]
pub struct TogiRecordMemberList {
  syntax_list: SyntaxList,
}
impl TogiRecordMemberList {
  /// Create an AstNode from a SyntaxNode without checking its kind
  ///
  /// # Safety
  /// This function must be guarded with a call to [AstNode::can_cast]
  /// or a match on [SyntaxNode::kind]
  #[inline]
  pub fn new_unchecked(syntax: SyntaxNode) -> Self {
    Self {
      syntax_list: syntax.into_list(),
    }
  }
}
impl AstNode for TogiRecordMemberList {
  type Language = Language;

  const KIND_SET: SyntaxKindSet<Language> =
    SyntaxKindSet::from_raw(RawSyntaxKind(TOGI_RECORD_MEMBER_LIST as u16));

  fn can_cast(kind: SyntaxKind) -> bool {
    kind == TOGI_RECORD_MEMBER_LIST
  }

  fn cast(syntax: SyntaxNode) -> Option<TogiRecordMemberList> {
    if Self::can_cast(syntax.kind()) {
      Some(TogiRecordMemberList {
        syntax_list: syntax.into_list(),
      })
    } else {
      None
    }
  }

  fn syntax(&self) -> &SyntaxNode {
    self.syntax_list.node()
  }

  fn into_syntax(self) -> SyntaxNode {
    self.syntax_list.into_node()
  }
}
impl Serialize for TogiRecordMemberList {
  fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
  where
    S: Serializer,
  {
    let mut seq = serializer.serialize_seq(Some(self.len()))?;
    for e in self.iter() {
      seq.serialize_element(&e)?;
    }
    seq.end()
  }
}
impl AstSeparatedList for TogiRecordMemberList {
  type Language = Language;
  type Node = AnyTogiRecordMember;

  fn syntax_list(&self) -> &SyntaxList {
    &self.syntax_list
  }

  fn into_syntax_list(self) -> SyntaxList {
    self.syntax_list
  }
}
impl Debug for TogiRecordMemberList {
  fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
    f.write_str("TogiRecordMemberList ")?;
    f.debug_list().entries(self.elements()).finish()
  }
}
impl IntoIterator for TogiRecordMemberList {
  type IntoIter = AstSeparatedListNodesIterator<Language, AnyTogiRecordMember>;
  type Item = SyntaxResult<AnyTogiRecordMember>;

  fn into_iter(self) -> Self::IntoIter {
    self.iter()
  }
}
impl IntoIterator for &TogiRecordMemberList {
  type IntoIter = AstSeparatedListNodesIterator<Language, AnyTogiRecordMember>;
  type Item = SyntaxResult<AnyTogiRecordMember>;

  fn into_iter(self) -> Self::IntoIter {
    self.iter()
  }
}
#[derive(Clone, Eq, PartialEq, Hash)]
pub struct TogiStatementList {
  syntax_list: SyntaxList,
}
impl TogiStatementList {
  /// Create an AstNode from a SyntaxNode without checking its kind
  ///
  /// # Safety
  /// This function must be guarded with a call to [AstNode::can_cast]
  /// or a match on [SyntaxNode::kind]
  #[inline]
  pub fn new_unchecked(syntax: SyntaxNode) -> Self {
    Self {
      syntax_list: syntax.into_list(),
    }
  }
}
impl AstNode for TogiStatementList {
  type Language = Language;

  const KIND_SET: SyntaxKindSet<Language> =
    SyntaxKindSet::from_raw(RawSyntaxKind(TOGI_STATEMENT_LIST as u16));

  fn can_cast(kind: SyntaxKind) -> bool {
    kind == TOGI_STATEMENT_LIST
  }

  fn cast(syntax: SyntaxNode) -> Option<TogiStatementList> {
    if Self::can_cast(syntax.kind()) {
      Some(TogiStatementList {
        syntax_list: syntax.into_list(),
      })
    } else {
      None
    }
  }

  fn syntax(&self) -> &SyntaxNode {
    self.syntax_list.node()
  }

  fn into_syntax(self) -> SyntaxNode {
    self.syntax_list.into_node()
  }
}
impl Serialize for TogiStatementList {
  fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
  where
    S: Serializer,
  {
    let mut seq = serializer.serialize_seq(Some(self.len()))?;
    for e in self.iter() {
      seq.serialize_element(&e)?;
    }
    seq.end()
  }
}
impl AstNodeList for TogiStatementList {
  type Language = Language;
  type Node = AnyTogiStatement;

  fn syntax_list(&self) -> &SyntaxList {
    &self.syntax_list
  }

  fn into_syntax_list(self) -> SyntaxList {
    self.syntax_list
  }
}
impl Debug for TogiStatementList {
  fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
    f.write_str("TogiStatementList ")?;
    f.debug_list().entries(self.iter()).finish()
  }
}
impl IntoIterator for &TogiStatementList {
  type IntoIter = AstNodeListIterator<Language, AnyTogiStatement>;
  type Item = AnyTogiStatement;

  fn into_iter(self) -> Self::IntoIter {
    self.iter()
  }
}
impl IntoIterator for TogiStatementList {
  type IntoIter = AstNodeListIterator<Language, AnyTogiStatement>;
  type Item = AnyTogiStatement;

  fn into_iter(self) -> Self::IntoIter {
    self.iter()
  }
}
#[derive(Clone, Eq, PartialEq, Hash)]
pub struct TogiTemplateElementList {
  syntax_list: SyntaxList,
}
impl TogiTemplateElementList {
  /// Create an AstNode from a SyntaxNode without checking its kind
  ///
  /// # Safety
  /// This function must be guarded with a call to [AstNode::can_cast]
  /// or a match on [SyntaxNode::kind]
  #[inline]
  pub fn new_unchecked(syntax: SyntaxNode) -> Self {
    Self {
      syntax_list: syntax.into_list(),
    }
  }
}
impl AstNode for TogiTemplateElementList {
  type Language = Language;

  const KIND_SET: SyntaxKindSet<Language> =
    SyntaxKindSet::from_raw(RawSyntaxKind(TOGI_TEMPLATE_ELEMENT_LIST as u16));

  fn can_cast(kind: SyntaxKind) -> bool {
    kind == TOGI_TEMPLATE_ELEMENT_LIST
  }

  fn cast(syntax: SyntaxNode) -> Option<TogiTemplateElementList> {
    if Self::can_cast(syntax.kind()) {
      Some(TogiTemplateElementList {
        syntax_list: syntax.into_list(),
      })
    } else {
      None
    }
  }

  fn syntax(&self) -> &SyntaxNode {
    self.syntax_list.node()
  }

  fn into_syntax(self) -> SyntaxNode {
    self.syntax_list.into_node()
  }
}
impl Serialize for TogiTemplateElementList {
  fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
  where
    S: Serializer,
  {
    let mut seq = serializer.serialize_seq(Some(self.len()))?;
    for e in self.iter() {
      seq.serialize_element(&e)?;
    }
    seq.end()
  }
}
impl AstNodeList for TogiTemplateElementList {
  type Language = Language;
  type Node = TogiTemplateElement;

  fn syntax_list(&self) -> &SyntaxList {
    &self.syntax_list
  }

  fn into_syntax_list(self) -> SyntaxList {
    self.syntax_list
  }
}
impl Debug for TogiTemplateElementList {
  fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
    f.write_str("TogiTemplateElementList ")?;
    f.debug_list().entries(self.iter()).finish()
  }
}
impl IntoIterator for &TogiTemplateElementList {
  type IntoIter = AstNodeListIterator<Language, TogiTemplateElement>;
  type Item = TogiTemplateElement;

  fn into_iter(self) -> Self::IntoIter {
    self.iter()
  }
}
impl IntoIterator for TogiTemplateElementList {
  type IntoIter = AstNodeListIterator<Language, TogiTemplateElement>;
  type Item = TogiTemplateElement;

  fn into_iter(self) -> Self::IntoIter {
    self.iter()
  }
}
#[derive(Clone, Eq, PartialEq, Hash)]
pub struct TogiTupleElementList {
  syntax_list: SyntaxList,
}
impl TogiTupleElementList {
  /// Create an AstNode from a SyntaxNode without checking its kind
  ///
  /// # Safety
  /// This function must be guarded with a call to [AstNode::can_cast]
  /// or a match on [SyntaxNode::kind]
  #[inline]
  pub fn new_unchecked(syntax: SyntaxNode) -> Self {
    Self {
      syntax_list: syntax.into_list(),
    }
  }
}
impl AstNode for TogiTupleElementList {
  type Language = Language;

  const KIND_SET: SyntaxKindSet<Language> =
    SyntaxKindSet::from_raw(RawSyntaxKind(TOGI_TUPLE_ELEMENT_LIST as u16));

  fn can_cast(kind: SyntaxKind) -> bool {
    kind == TOGI_TUPLE_ELEMENT_LIST
  }

  fn cast(syntax: SyntaxNode) -> Option<TogiTupleElementList> {
    if Self::can_cast(syntax.kind()) {
      Some(TogiTupleElementList {
        syntax_list: syntax.into_list(),
      })
    } else {
      None
    }
  }

  fn syntax(&self) -> &SyntaxNode {
    self.syntax_list.node()
  }

  fn into_syntax(self) -> SyntaxNode {
    self.syntax_list.into_node()
  }
}
impl Serialize for TogiTupleElementList {
  fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
  where
    S: Serializer,
  {
    let mut seq = serializer.serialize_seq(Some(self.len()))?;
    for e in self.iter() {
      seq.serialize_element(&e)?;
    }
    seq.end()
  }
}
impl AstSeparatedList for TogiTupleElementList {
  type Language = Language;
  type Node = AnyTogiExpression;

  fn syntax_list(&self) -> &SyntaxList {
    &self.syntax_list
  }

  fn into_syntax_list(self) -> SyntaxList {
    self.syntax_list
  }
}
impl Debug for TogiTupleElementList {
  fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
    f.write_str("TogiTupleElementList ")?;
    f.debug_list().entries(self.elements()).finish()
  }
}
impl IntoIterator for TogiTupleElementList {
  type IntoIter = AstSeparatedListNodesIterator<Language, AnyTogiExpression>;
  type Item = SyntaxResult<AnyTogiExpression>;

  fn into_iter(self) -> Self::IntoIter {
    self.iter()
  }
}
impl IntoIterator for &TogiTupleElementList {
  type IntoIter = AstSeparatedListNodesIterator<Language, AnyTogiExpression>;
  type Item = SyntaxResult<AnyTogiExpression>;

  fn into_iter(self) -> Self::IntoIter {
    self.iter()
  }
}
#[derive(Clone, Eq, PartialEq, Hash)]
pub struct TogiTypeArgumentList {
  syntax_list: SyntaxList,
}
impl TogiTypeArgumentList {
  /// Create an AstNode from a SyntaxNode without checking its kind
  ///
  /// # Safety
  /// This function must be guarded with a call to [AstNode::can_cast]
  /// or a match on [SyntaxNode::kind]
  #[inline]
  pub fn new_unchecked(syntax: SyntaxNode) -> Self {
    Self {
      syntax_list: syntax.into_list(),
    }
  }
}
impl AstNode for TogiTypeArgumentList {
  type Language = Language;

  const KIND_SET: SyntaxKindSet<Language> =
    SyntaxKindSet::from_raw(RawSyntaxKind(TOGI_TYPE_ARGUMENT_LIST as u16));

  fn can_cast(kind: SyntaxKind) -> bool {
    kind == TOGI_TYPE_ARGUMENT_LIST
  }

  fn cast(syntax: SyntaxNode) -> Option<TogiTypeArgumentList> {
    if Self::can_cast(syntax.kind()) {
      Some(TogiTypeArgumentList {
        syntax_list: syntax.into_list(),
      })
    } else {
      None
    }
  }

  fn syntax(&self) -> &SyntaxNode {
    self.syntax_list.node()
  }

  fn into_syntax(self) -> SyntaxNode {
    self.syntax_list.into_node()
  }
}
impl Serialize for TogiTypeArgumentList {
  fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
  where
    S: Serializer,
  {
    let mut seq = serializer.serialize_seq(Some(self.len()))?;
    for e in self.iter() {
      seq.serialize_element(&e)?;
    }
    seq.end()
  }
}
impl AstSeparatedList for TogiTypeArgumentList {
  type Language = Language;
  type Node = AnyTogiType;

  fn syntax_list(&self) -> &SyntaxList {
    &self.syntax_list
  }

  fn into_syntax_list(self) -> SyntaxList {
    self.syntax_list
  }
}
impl Debug for TogiTypeArgumentList {
  fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
    f.write_str("TogiTypeArgumentList ")?;
    f.debug_list().entries(self.elements()).finish()
  }
}
impl IntoIterator for TogiTypeArgumentList {
  type IntoIter = AstSeparatedListNodesIterator<Language, AnyTogiType>;
  type Item = SyntaxResult<AnyTogiType>;

  fn into_iter(self) -> Self::IntoIter {
    self.iter()
  }
}
impl IntoIterator for &TogiTypeArgumentList {
  type IntoIter = AstSeparatedListNodesIterator<Language, AnyTogiType>;
  type Item = SyntaxResult<AnyTogiType>;

  fn into_iter(self) -> Self::IntoIter {
    self.iter()
  }
}
#[derive(Clone, Eq, PartialEq, Hash)]
pub struct TogiTypeNameList {
  syntax_list: SyntaxList,
}
impl TogiTypeNameList {
  /// Create an AstNode from a SyntaxNode without checking its kind
  ///
  /// # Safety
  /// This function must be guarded with a call to [AstNode::can_cast]
  /// or a match on [SyntaxNode::kind]
  #[inline]
  pub fn new_unchecked(syntax: SyntaxNode) -> Self {
    Self {
      syntax_list: syntax.into_list(),
    }
  }
}
impl AstNode for TogiTypeNameList {
  type Language = Language;

  const KIND_SET: SyntaxKindSet<Language> =
    SyntaxKindSet::from_raw(RawSyntaxKind(TOGI_TYPE_NAME_LIST as u16));

  fn can_cast(kind: SyntaxKind) -> bool {
    kind == TOGI_TYPE_NAME_LIST
  }

  fn cast(syntax: SyntaxNode) -> Option<TogiTypeNameList> {
    if Self::can_cast(syntax.kind()) {
      Some(TogiTypeNameList {
        syntax_list: syntax.into_list(),
      })
    } else {
      None
    }
  }

  fn syntax(&self) -> &SyntaxNode {
    self.syntax_list.node()
  }

  fn into_syntax(self) -> SyntaxNode {
    self.syntax_list.into_node()
  }
}
impl Serialize for TogiTypeNameList {
  fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
  where
    S: Serializer,
  {
    let mut seq = serializer.serialize_seq(Some(self.len()))?;
    for e in self.iter() {
      seq.serialize_element(&e)?;
    }
    seq.end()
  }
}
impl AstSeparatedList for TogiTypeNameList {
  type Language = Language;
  type Node = TogiName;

  fn syntax_list(&self) -> &SyntaxList {
    &self.syntax_list
  }

  fn into_syntax_list(self) -> SyntaxList {
    self.syntax_list
  }
}
impl Debug for TogiTypeNameList {
  fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
    f.write_str("TogiTypeNameList ")?;
    f.debug_list().entries(self.elements()).finish()
  }
}
impl IntoIterator for TogiTypeNameList {
  type IntoIter = AstSeparatedListNodesIterator<Language, TogiName>;
  type Item = SyntaxResult<TogiName>;

  fn into_iter(self) -> Self::IntoIter {
    self.iter()
  }
}
impl IntoIterator for &TogiTypeNameList {
  type IntoIter = AstSeparatedListNodesIterator<Language, TogiName>;
  type Item = SyntaxResult<TogiName>;

  fn into_iter(self) -> Self::IntoIter {
    self.iter()
  }
}
#[derive(Clone)]
pub struct DebugSyntaxElementChildren(pub SyntaxElementChildren);
impl Debug for DebugSyntaxElementChildren {
  fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
    f.debug_list()
      .entries(self.clone().0.map(DebugSyntaxElement))
      .finish()
  }
}
struct DebugSyntaxElement(SyntaxElement);
impl Debug for DebugSyntaxElement {
  fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
    match &self.0 {
      SyntaxElement::Node(node) => {
        map_syntax_node ! (node . clone () , node => std :: fmt :: Debug :: fmt (& node , f))
      },
      SyntaxElement::Token(token) => Debug::fmt(token, f),
    }
  }
}
