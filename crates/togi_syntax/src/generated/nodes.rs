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
      l_paren_token: self.l_paren_token(),
      r_paren_token: self.r_paren_token(),
      eq_token: self.eq_token(),
      body: self.body(),
    }
  }

  pub fn fn_token(&self) -> SyntaxResult<SyntaxToken> {
    support::required_token(&self.syntax, 0usize)
  }

  pub fn name(&self) -> SyntaxResult<TogiName> {
    support::required_node(&self.syntax, 1usize)
  }

  pub fn l_paren_token(&self) -> SyntaxResult<SyntaxToken> {
    support::required_token(&self.syntax, 2usize)
  }

  pub fn r_paren_token(&self) -> SyntaxResult<SyntaxToken> {
    support::required_token(&self.syntax, 3usize)
  }

  pub fn eq_token(&self) -> SyntaxResult<SyntaxToken> {
    support::required_token(&self.syntax, 4usize)
  }

  pub fn body(&self) -> SyntaxResult<AnyTogiExpression> {
    support::required_node(&self.syntax, 5usize)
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
  pub l_paren_token: SyntaxResult<SyntaxToken>,
  pub r_paren_token: SyntaxResult<SyntaxToken>,
  pub eq_token: SyntaxResult<SyntaxToken>,
  pub body: SyntaxResult<AnyTogiExpression>,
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
#[derive(Clone, PartialEq, Eq, Hash, Serialize)]
pub enum AnyTogiExpression {
  TogiBogusExpression(TogiBogusExpression),
  TogiNumberLiteralExpression(TogiNumberLiteralExpression),
}
impl AnyTogiExpression {
  pub fn as_togi_bogus_expression(&self) -> Option<&TogiBogusExpression> {
    match &self {
      AnyTogiExpression::TogiBogusExpression(item) => Some(item),
      _ => None,
    }
  }

  pub fn as_togi_number_literal_expression(&self) -> Option<&TogiNumberLiteralExpression> {
    match &self {
      AnyTogiExpression::TogiNumberLiteralExpression(item) => Some(item),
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
      .field(
        "l_paren_token",
        &support::DebugSyntaxResult(self.l_paren_token()),
      )
      .field(
        "r_paren_token",
        &support::DebugSyntaxResult(self.r_paren_token()),
      )
      .field("eq_token", &support::DebugSyntaxResult(self.eq_token()))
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
impl From<TogiBogusExpression> for AnyTogiExpression {
  fn from(node: TogiBogusExpression) -> AnyTogiExpression {
    AnyTogiExpression::TogiBogusExpression(node)
  }
}
impl From<TogiNumberLiteralExpression> for AnyTogiExpression {
  fn from(node: TogiNumberLiteralExpression) -> AnyTogiExpression {
    AnyTogiExpression::TogiNumberLiteralExpression(node)
  }
}
impl AstNode for AnyTogiExpression {
  type Language = Language;

  const KIND_SET: SyntaxKindSet<Language> =
    TogiBogusExpression::KIND_SET.union(TogiNumberLiteralExpression::KIND_SET);

  fn can_cast(kind: SyntaxKind) -> bool {
    matches!(kind, TOGI_BOGUS_EXPRESSION | TOGI_NUMBER_LITERAL_EXPRESSION)
  }

  fn cast(syntax: SyntaxNode) -> Option<Self> {
    let res = match syntax.kind() {
      TOGI_BOGUS_EXPRESSION =>
        AnyTogiExpression::TogiBogusExpression(TogiBogusExpression { syntax }),
      TOGI_NUMBER_LITERAL_EXPRESSION =>
        AnyTogiExpression::TogiNumberLiteralExpression(TogiNumberLiteralExpression { syntax }),
      _ => return None,
    };
    Some(res)
  }

  fn syntax(&self) -> &SyntaxNode {
    match self {
      AnyTogiExpression::TogiBogusExpression(it) => &it.syntax,
      AnyTogiExpression::TogiNumberLiteralExpression(it) => &it.syntax,
    }
  }

  fn into_syntax(self) -> SyntaxNode {
    match self {
      AnyTogiExpression::TogiBogusExpression(it) => it.syntax,
      AnyTogiExpression::TogiNumberLiteralExpression(it) => it.syntax,
    }
  }
}
impl std::fmt::Debug for AnyTogiExpression {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    match self {
      AnyTogiExpression::TogiBogusExpression(it) => std::fmt::Debug::fmt(it, f),
      AnyTogiExpression::TogiNumberLiteralExpression(it) => std::fmt::Debug::fmt(it, f),
    }
  }
}
impl From<AnyTogiExpression> for SyntaxNode {
  fn from(n: AnyTogiExpression) -> SyntaxNode {
    match n {
      AnyTogiExpression::TogiBogusExpression(it) => it.into(),
      AnyTogiExpression::TogiNumberLiteralExpression(it) => it.into(),
    }
  }
}
impl From<AnyTogiExpression> for SyntaxElement {
  fn from(n: AnyTogiExpression) -> SyntaxElement {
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
impl std::fmt::Display for AnyTogiExpression {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    std::fmt::Display::fmt(self.syntax(), f)
  }
}
impl std::fmt::Display for AnyTogiItem {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    std::fmt::Display::fmt(self.syntax(), f)
  }
}
impl std::fmt::Display for TogiFnDeclaration {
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
impl std::fmt::Display for TogiNumberLiteralExpression {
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
