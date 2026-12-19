//! TypeScript declaration (`.d.ts`) generation (ADR-0001): the plain
//! declarations a TypeScript user of the emitted JavaScript sees.
//!
//! [`emit_dts`] renders one module's exported declarations from its HIR
//! item tree and the lowered signatures in `togi_types`, mirroring the
//! runtime JavaScript `togi_codegen` emits: structs and enums are
//! erased (a one-field struct is a branded type, an enum a
//! discriminated union), methods of an exported type are exported
//! `Type$name` functions, a function whose effect row needs evidence
//! takes a trailing `handlers` parameter (the `$h` object, keyed by
//! effect name), and `Async` in a row makes the return type a
//! `Promise`. Types that togi cannot name exactly (`Extern`, an
//! unbound inference variable) become `unknown`, never `any`.
//! `Option<T>` is flat `T | undefined` and `Result<T, E>` the
//! `{ ok: true, value } | { ok: false, error }` union (ADR-0015).
//! `TSDoc` comments pass through unchanged (ADR-0010). No module with
//! diagnostics emits anything. Per ADR-0028 the file starts with
//! `/** @togi-interface 1 */` and each exported declaration's `TSDoc`
//! block ends with an `@togi` tag holding its exact togi signature.

pub mod extern_check;
pub mod shadow;

use std::collections::{BTreeMap, BTreeSet};

use togi_db::{Db, Package, SourceFile};
use togi_hir::{Item, ItemId, ModuleItemTree};
use togi_syntax::AstNode;
use togi_types::{BodyTypes, DeclKey, EffectApp, EffectRow, Type, TypeData};

pub use crate::extern_check::check_module_externs;

/// Crate name.
pub const NAME: &str = "togi_dts";

/// Returns the crate name.
#[must_use]
pub const fn name() -> &'static str {
  NAME
}

/// Returns the name of the `togi_types` dependency.
#[must_use]
pub const fn togi_types_name() -> &'static str {
  togi_types::name()
}

/// A parsed ADR-0028 `@togi` `.d.ts` interface: the interface-format
/// version from the `/** @togi-interface <n> */` header and every
/// exported declaration's `@togi` tag, in source order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TogiDtsInterface {
  /// Interface-format version (the `<n>` in `@togi-interface <n>`).
  pub version: u32,
  /// Every `@togi …` declaration tag, in source order.
  pub items: Vec<TogiDtsItem>,
}

/// One declaration recovered from an `@togi` tag: the exact togi
/// signature text after `@togi`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TogiDtsItem {
  /// An exported function or method (`fn name(…) -> …`).
  Fn {
    /// Exact togi signature.
    signature: String,
  },
  /// An exported struct (`struct Name …`).
  Struct {
    /// Exact togi signature.
    signature: String,
  },
  /// An exported enum (`enum Name …`).
  Enum {
    /// Exact togi signature.
    signature: String,
  },
  /// An exported effect (`effect Name …`).
  Effect {
    /// Exact togi signature.
    signature: String,
  },
  /// An exported type alias (`type Name = …`).
  TypeAlias {
    /// Exact togi signature.
    signature: String,
  },
}

impl TogiDtsItem {
  /// The exact togi signature text of this declaration.
  #[must_use]
  pub fn signature(&self) -> &str {
    match self {
      Self::Fn { signature }
      | Self::Struct { signature }
      | Self::Enum { signature }
      | Self::Effect { signature }
      | Self::TypeAlias { signature } => signature,
    }
  }

  /// The declaration's name (the identifier after its keyword,
  /// skipping any leading `#[…]` attributes), if parseable.
  #[must_use]
  pub fn name(&self) -> Option<&str> {
    let body = strip_togi_attributes(self.signature());
    let after_keyword = body
      .split_whitespace()
      .next()
      .and_then(|keyword| body.get(keyword.len() ..))?;
    let after_keyword = after_keyword.trim_start();
    let end = after_keyword
      .find(|ch: char| !(ch.is_alphanumeric() || ch == '_' || ch == '$'))
      .unwrap_or(after_keyword.len());
    let name = &after_keyword[.. end];
    if name.is_empty() { None } else { Some(name) }
  }

  /// The effect names in a function's `with …` row (generic
  /// arguments dropped), in written order. Empty for non-function
  /// items and for functions without a row.
  #[must_use]
  pub fn effects(&self) -> Vec<String> {
    if !matches!(self, Self::Fn { .. }) {
      return Vec::new();
    }
    let Some(row) = fn_effect_row_text(self.signature()) else {
      return Vec::new();
    };
    split_top_level(row, '+')
      .into_iter()
      .filter_map(|part| {
        let part = part.trim_start();
        let end = part
          .find(|ch: char| !(ch.is_alphanumeric() || ch == '_' || ch == '$'))
          .unwrap_or(part.len());
        let name = &part[.. end];
        if name.is_empty() {
          None
        } else {
          Some(name.to_owned())
        }
      })
      .collect()
  }
}

/// Parses an emitted `.d.ts` back into structured declarations.
///
/// Returns `None` without an `@togi-interface <n>` header;
/// otherwise every `@togi …` tag in source order. Unknown tag
/// shapes (not `fn`/`struct`/`enum`/`effect`/`type`) are skipped.
#[must_use]
pub fn parse_togi_dts_interface(dts: &str) -> Option<TogiDtsInterface> {
  let version = togi_interface_version(dts)?;
  let mut items = Vec::new();
  let mut rest = dts;
  while let Some(index) = rest.find("@togi") {
    let after = &rest[index + "@togi".len() ..];
    // The `@togi-interface <n>` header is not a declaration tag, and
    // a longer identifier starting with `@togi` is not one either.
    if after.starts_with('-')
      || after
        .chars()
        .next()
        .is_some_and(|ch| ch.is_alphanumeric() || ch == '_')
    {
      rest = after;
      continue;
    }
    let line_end = after.find('\n').unwrap_or(after.len());
    let comment_end = after.find("*/").unwrap_or(after.len());
    let end = line_end.min(comment_end);
    let text = after[.. end].trim().trim_start_matches('*').trim();
    if !text.is_empty()
      && let Some(item) = classify_togi_signature(text)
    {
      items.push(item);
    }
    rest = &after[end ..];
  }
  Some(TogiDtsInterface { version, items })
}

/// The `<n>` of the first `@togi-interface <n>` header, if any.
fn togi_interface_version(dts: &str) -> Option<u32> {
  let after = dts.split("@togi-interface").nth(1)?;
  let digits: String = after
    .trim_start()
    .chars()
    .take_while(char::is_ascii_digit)
    .collect();
  if digits.is_empty() {
    None
  } else {
    digits.parse().ok()
  }
}

/// Classifies one `@togi` tag body by its leading keyword (after any
/// `#[derive(…)]`/`#[tag(…)]` attributes).
fn classify_togi_signature(signature: &str) -> Option<TogiDtsItem> {
  let body = strip_togi_attributes(signature);
  let signature = signature.trim().to_owned();
  if starts_with_keyword(body, "fn") {
    Some(TogiDtsItem::Fn { signature })
  } else if starts_with_keyword(body, "struct") {
    Some(TogiDtsItem::Struct { signature })
  } else if starts_with_keyword(body, "enum") {
    Some(TogiDtsItem::Enum { signature })
  } else if starts_with_keyword(body, "effect") {
    Some(TogiDtsItem::Effect { signature })
  } else if starts_with_keyword(body, "type") {
    Some(TogiDtsItem::TypeAlias { signature })
  } else {
    None
  }
}

/// Whether `text` begins with `keyword` followed by whitespace.
fn starts_with_keyword(text: &str, keyword: &str) -> bool {
  text
    .strip_prefix(keyword)
    .is_some_and(|rest| rest.starts_with(char::is_whitespace))
}

/// Drops leading `#[…]` attribute groups from a signature.
fn strip_togi_attributes(signature: &str) -> &str {
  let mut body = signature.trim_start();
  while let Some(rest) = body.strip_prefix("#[")
    && let Some(end) = rest.find(']')
  {
    body = rest[end + 1 ..].trim_start();
  }
  body
}

/// Splits `text` on `separator` occurrences at bracket depth zero
/// (inside `<>`, `()`, `{}`, `[]` separators do not split).
fn split_top_level(text: &str, separator: char) -> Vec<&str> {
  let mut parts = Vec::new();
  let mut depth: i32 = 0;
  let mut start = 0_usize;
  for (index, ch) in text.char_indices() {
    match ch {
      '<' | '(' | '{' | '[' => depth += 1,
      '>' | ')' | '}' | ']' => depth -= 1,
      _ if ch == separator && depth <= 0 => {
        parts.push(&text[start .. index]);
        start = index + ch.len_utf8();
      },
      _ => {},
    }
  }
  parts.push(&text[start ..]);
  parts
}

/// The `with …` row text of a `fn` signature: the text after the
/// top-level ` with ` following the return type, if any.
fn fn_effect_row_text(signature: &str) -> Option<&str> {
  let body = strip_togi_attributes(signature);
  // Skip the parameter list so a nested function type's row in a
  // parameter is not mistaken for this function's row.
  let open = body.find('(')?;
  let mut depth: i32 = 0;
  let mut close = None;
  for (index, ch) in body[open ..].char_indices() {
    match ch {
      '(' => depth += 1,
      ')' => {
        depth -= 1;
        if depth == 0 {
          close = Some(open + index + ch.len_utf8());
          break;
        }
      },
      _ => {},
    }
  }
  let after_params = &body[close? ..];
  let arrow = after_params.find("->")?;
  let ret = &after_params[arrow + "->".len() ..];
  let mut depth: i32 = 0;
  let mut index = 0_usize;
  while index < ret.len() {
    let ch = ret[index ..].chars().next()?;
    match ch {
      '<' | '(' | '{' | '[' => depth += 1,
      '>' | ')' | '}' | ']' => depth -= 1,
      _ if depth <= 0 && ret[index ..].starts_with(" with ") => {
        return Some(ret[index + " with ".len() ..].trim());
      },
      _ => {},
    }
    index += ch.len_utf8();
  }
  None
}

/// Emits one module's `.d.ts` text, or `None` while the module has any
/// error diagnostic (the same gate as JavaScript emission).
#[must_use]
pub fn emit_dts(db: &dyn Db, package: Package, file: SourceFile) -> Option<String> {
  if togi_types::module_diagnostics(db, package, file)
    .iter()
    .any(|diagnostic| !diagnostic.is_warning())
  {
    return None;
  }
  let tree = togi_hir::module_item_tree(db, file);
  let mut ctx = Ctx::new(db, package, file, &tree);
  Some(ctx.render())
}

/// Per-emission shared state: the module being rendered and the
/// cross-module name mapping (declaration -> TypeScript name).
struct Ctx<'a> {
  db: &'a dyn Db,
  package: Package,
  file: SourceFile,
  module: String,
  tree: &'a ModuleItemTree,
  /// Foreign declaration -> the name this file imports it under.
  imports: BTreeMap<DeclKey, String>,
  /// `export { local as exported }` specifiers of this module.
  listed: BTreeMap<String, String>,
  /// Exported names a declaration item already covers.
  emitted: BTreeSet<String>,
  /// Inferred bodies, computed on demand.
  bodies: BTreeMap<ItemId, BodyTypes>,
}

impl<'a> Ctx<'a> {
  fn new(db: &'a dyn Db, package: Package, file: SourceFile, tree: &'a ModuleItemTree) -> Self {
    let module = file.path(db).to_owned();
    let mut listed = BTreeMap::new();
    for item in &tree.items {
      if let Item::ExportNamed(item) = item
        && item.source.is_none()
      {
        for specifier in &item.specifiers {
          listed.insert(specifier.name.clone(), specifier.exported().to_owned());
        }
      }
    }
    let mut ctx = Self {
      db,
      package,
      file,
      module,
      tree,
      imports: BTreeMap::new(),
      listed,
      emitted: BTreeSet::new(),
      bodies: BTreeMap::new(),
    };
    ctx.collect_imports();
    ctx.compute_emitted();
    ctx
  }

  /// The inferred body types of `item`, memoized.
  fn body_types(&mut self, item: ItemId) -> &BodyTypes {
    self
      .bodies
      .entry(item)
      .or_insert_with(|| togi_types::infer_body(self.db, self.package, self.file, item))
  }

  /// Whether `name` is exported by a local `export { … }` list.
  fn is_listed(&self, name: &str) -> bool {
    self.listed.contains_key(name)
  }

  /// The exported name a listed local `name` is exported as.
  fn listed_alias(&self, name: &str) -> Option<&str> {
    self.listed.get(name).map(String::as_str)
  }

  /// Whether a type declaration named `name` is exported (directly or
  /// through a local export list).
  fn type_exported(&self, exported: bool, name: &str) -> bool {
    exported || self.is_listed(name)
  }

  /// The exported names declaration items cover, so a local export
  /// list does not re-declare them (and a listed method or type is
  /// emitted even though its own item is not marked `export`).
  fn compute_emitted(&mut self) {
    let tree = self.tree;
    for item in &tree.items {
      let (names, covered): (Vec<String>, bool) = match item {
        Item::Function(item) => (
          vec![item.js_name()],
          item.is_exported_value(tree)
            || self.is_listed(&item.js_name())
            || self.is_listed(&item.name),
        ),
        Item::Struct(item) => (
          vec![item.name.clone()],
          self.type_exported(item.exported, &item.name),
        ),
        Item::Enum(item) => (
          vec![item.name.clone()],
          self.type_exported(item.exported, &item.name),
        ),
        Item::TypeAlias(item) => (
          vec![item.name.clone()],
          self.type_exported(item.exported, &item.name),
        ),
        Item::Effect(item) => (
          vec![item.name.clone()],
          self.type_exported(item.exported, &item.name),
        ),
        _ => (Vec::new(), false),
      };
      if covered {
        for name in names {
          if let Some(alias) = self.listed_alias(&name) {
            self.emitted.insert(alias.to_owned());
          }
          self.emitted.insert(name);
        }
      }
    }
  }

  /// Every foreign nominal/effect declaration an emitted signature
  /// mentions, in encounter order.
  #[allow(
    clippy::too_many_lines,
    reason = "one arm per item kind, each walking the types that item emits"
  )]
  fn collect_imports(&mut self) {
    let mut decls: Vec<DeclKey> = Vec::new();
    let tree_items: Vec<Item> = self.tree.items.clone();
    for item in &tree_items {
      match item {
        Item::Function(item) =>
          if item.is_exported_value(self.tree) || self.is_listed(&item.name) {
            let signature = togi_types::item_signature(self.db, self.package, self.file, item.id);
            for param in &signature.params {
              if let Some(ty) = &param.ty {
                collect_type(ty, &mut decls, 0);
              }
            }
            let ret = signature
              .return_type
              .clone()
              .or_else(|| togi_types::fn_return_type(self.db, self.package, self.file, item.id));
            if let Some(ret) = &ret {
              collect_type(ret, &mut decls, 0);
            }
            collect_row(
              &togi_types::fn_effect_row(self.db, self.package, self.file, item.id),
              &mut decls,
              0,
            );
            let body = togi_types::infer_body(self.db, self.package, self.file, item.id);
            for ty in &body.param_types {
              collect_type(ty, &mut decls, 0);
            }
            if let Some(ret) = &body.return_type {
              collect_type(ret, &mut decls, 0);
            }
          },
        Item::Struct(item) if self.type_exported(item.exported, &item.name) => {
          let fields = togi_types::struct_fields(self.db, self.package, self.file, item.id);
          for field in &fields.fields {
            collect_type(&field.ty, &mut decls, 0);
          }
        },
        Item::Enum(item) if self.type_exported(item.exported, &item.name) => {
          let variants = togi_types::enum_variants(self.db, self.package, self.file, item.id);
          for variant in &variants.variants {
            for field in &variant.fields {
              collect_type(&field.ty, &mut decls, 0);
            }
          }
        },
        Item::TypeAlias(item) if self.type_exported(item.exported, &item.name) => {
          let target = togi_types::type_alias_target(self.db, self.package, self.file, item.id);
          if let Some(ty) = &target.ty {
            collect_type(ty, &mut decls, 0);
          }
        },
        Item::Effect(item) => {
          let decl = togi_types::effect_decl(self.db, self.package, self.file, item.id);
          for operation in &decl.operations {
            for ty in &operation.params {
              collect_type(ty, &mut decls, 0);
            }
            collect_type(&operation.ret, &mut decls, 0);
          }
        },
        Item::TopLevel(item) => {
          let body = togi_types::infer_body(self.db, self.package, self.file, item.id);
          let listed = body
            .bindings
            .iter()
            .any(|binding| self.is_listed(&binding.name));
          if listed {
            for binding in &body.bindings {
              collect_type(&binding.ty, &mut decls, 0);
            }
          }
        },
        Item::ExportDefault(item) => {
          let ty = self.default_type(item.id);
          collect_type(&ty, &mut decls, 0);
        },
        _ => {},
      }
    }
    // Assign TypeScript names, aliasing on collision with a local
    // declaration name or an earlier import of the same spelling.
    let mut taken: BTreeSet<String> = self
      .tree
      .items
      .iter()
      .filter_map(|item| match item {
        Item::Struct(item) => Some(item.name.clone()),
        Item::Enum(item) => Some(item.name.clone()),
        Item::TypeAlias(item) => Some(item.name.clone()),
        Item::Effect(item) => Some(item.name.clone()),
        Item::EffectAlias(item) => Some(item.name.clone()),
        _ => None,
      })
      .collect();
    for decl in decls {
      if decl.module == self.module || decl.module == "core" || self.imports.contains_key(&decl) {
        continue;
      }
      let mut candidate = decl.name.clone();
      let mut suffix = 2_u32;
      while taken.contains(&candidate) {
        candidate = format!("{}${suffix}", decl.name);
        suffix += 1;
      }
      taken.insert(candidate.clone());
      self.imports.insert(decl, candidate);
    }
  }

  /// The type of an `export default` item's expression.
  fn default_type(&mut self, item: ItemId) -> Type {
    let body_hir = togi_hir::function_body(self.db, self.file, item);
    let tail = body_hir.tail;
    let types = self.body_types(item).clone();
    tail
      .and_then(|tail| types.expr_type(tail).cloned())
      .unwrap_or_else(|| types.return_type.clone().unwrap_or_else(Type::unknown))
  }

  /// The import lines for every foreign declaration used, grouped by
  /// module specifier.
  fn import_lines(&self) -> Vec<String> {
    let mut by_specifier: BTreeMap<String, Vec<(String, String)>> = BTreeMap::new();
    for (decl, ts_name) in &self.imports {
      let specifier = relative_js_specifier(&self.module, &decl.module);
      let member = if *ts_name == decl.name {
        ts_name.clone()
      } else {
        format!("{} as {ts_name}", decl.name)
      };
      by_specifier
        .entry(specifier)
        .or_default()
        .push((ts_name.clone(), member));
    }
    by_specifier
      .into_iter()
      .map(|(specifier, mut members)| {
        members.sort();
        let members: Vec<String> = members.into_iter().map(|(_, member)| member).collect();
        format!(
          "import type {{ {} }} from {};",
          members.join(", "),
          json_quote(&specifier)
        )
      })
      .collect()
  }

  /// The TypeScript name of a declaration used in this module.
  fn ts_name(&self, decl: &DeclKey) -> String {
    if decl.module == self.module {
      decl.name.clone()
    } else {
      self
        .imports
        .get(decl)
        .cloned()
        .unwrap_or_else(|| decl.name.clone())
    }
  }
}

/// Every foreign declaration `ty` (transitively) mentions, in
/// encounter order. Depth is capped against cyclic shapes.
fn collect_type(ty: &Type, out: &mut Vec<DeclKey>, depth: usize) {
  if depth > 64 {
    return;
  }
  match ty.data() {
    TypeData::Nominal { decl, args, .. } => {
      out.push(decl.clone());
      for arg in args {
        collect_type(arg, out, depth + 1);
      }
    },
    TypeData::Array(elem) | TypeData::Set(elem) | TypeData::Promise(elem) => {
      collect_type(elem, out, depth + 1);
    },
    TypeData::Map(key, value) => {
      collect_type(key, out, depth + 1);
      collect_type(value, out, depth + 1);
    },
    TypeData::Tuple(elems) =>
      for elem in elems {
        collect_type(elem, out, depth + 1);
      },
    TypeData::Function {
      params,
      ret,
      effects,
    } => {
      for param in params {
        collect_type(param, out, depth + 1);
      }
      collect_type(ret, out, depth + 1);
      collect_row(effects, out, depth + 1);
    },
    TypeData::Record { fields, .. } =>
      for (_, field_ty) in fields {
        collect_type(field_ty, out, depth + 1);
      },
    TypeData::Union(members) =>
      for member in members {
        collect_type(member, out, depth + 1);
      },
    _ => {},
  }
}

/// Every foreign effect declaration in `row` (and its arguments).
fn collect_row(row: &EffectRow, out: &mut Vec<DeclKey>, depth: usize) {
  for app in &row.effects {
    collect_app(app, out, depth);
  }
}

/// One effect application: its declaration plus its type arguments.
fn collect_app(app: &EffectApp, out: &mut Vec<DeclKey>, depth: usize) {
  out.push(app.decl.clone());
  for arg in &app.args {
    collect_type(arg, out, depth + 1);
  }
}

impl Ctx<'_> {
  /// Renders the whole module: type imports first, then one block per
  /// exported declaration in source order.
  fn render(&mut self) -> String {
    let docs = doc_comments(self.db, self.file);
    // ADR-0028: the interface-format version header comes first.
    let mut blocks: Vec<String> = vec!["/** @togi-interface 1 */".to_owned()];
    let imports = self.import_lines();
    if !imports.is_empty() {
      blocks.push(imports.join("\n"));
    }
    let items: Vec<Item> = self.tree.items.clone();
    for (index, item) in items.iter().enumerate() {
      let doc = docs.get(index).cloned().unwrap_or_default();
      blocks.extend(self.render_item(item, &doc));
    }
    if blocks.len() == 1 {
      // No exported declarations: still a module, not a global script.
      format!("{}\nexport {{}};\n", blocks[0])
    } else {
      format!("{}\n", blocks.join("\n\n"))
    }
  }

  /// Renders one item, prefixing its doc comments to the first block.
  fn render_item(&mut self, item: &Item, doc: &str) -> Vec<String> {
    let mut blocks = match item {
      Item::Function(item) => self.fn_blocks(item),
      Item::Struct(item) =>
        if self.type_exported(item.exported, &item.name) {
          self.struct_blocks(item)
        } else {
          Vec::new()
        },
      Item::Enum(item) =>
        if self.type_exported(item.exported, &item.name) {
          self.enum_blocks(item)
        } else {
          Vec::new()
        },
      Item::TypeAlias(item) =>
        if self.type_exported(item.exported, &item.name) {
          self.alias_blocks(item)
        } else {
          Vec::new()
        },
      Item::Effect(item) => self.effect_blocks(item),
      Item::ExportNamed(item) =>
        if item.source.is_none() {
          self.export_named_local(item)
        } else {
          self.export_named_from(item)
        },
      Item::ExportAll(item) => Self::export_all_block(item).into_iter().collect(),
      Item::ExportDefault(item) => {
        let ty = self.default_type(item.id);
        vec![format!(
          "declare const _default: {};\nexport default _default;",
          self.ty(&ty, false)
        )]
      },
      _ => Vec::new(),
    };
    // ADR-0028: end the first block's TSDoc with its `@togi` tag.
    let doc = match self.togi_tag(item) {
      Some(tag) if !blocks.is_empty() => togi_doc_block(doc, &tag),
      _ => doc.to_owned(),
    };
    if !doc.is_empty()
      && let Some(first) = blocks.first_mut()
    {
      *first = format!("{doc}\n{first}");
    }
    blocks
  }

  /// The ADR-0028 `@togi` signature tag for an exported declaration
  /// item, in togi syntax (types render via their `Display`).
  #[allow(clippy::too_many_lines, reason = "one arm per declaration kind")]
  fn togi_tag(&self, item: &Item) -> Option<String> {
    match item {
      Item::Function(item) => {
        if item.is_test
          || !(item.is_exported_value(self.tree)
            || self.is_listed(&item.js_name())
            || self.is_listed(&item.name))
        {
          return None;
        }
        let signature = togi_types::item_signature(self.db, self.package, self.file, item.id);
        let inferred = togi_types::infer_body(self.db, self.package, self.file, item.id);
        let mut generics: Vec<String> = Vec::new();
        for name in signature
          .type_generic_params
          .iter()
          .chain(&signature.generic_params)
        {
          if !generics.contains(name) {
            generics.push(name.clone());
          }
        }
        let params: Vec<String> = signature
          .params
          .iter()
          .enumerate()
          .map(|(index, param)| {
            let ty = param
              .ty
              .clone()
              .or_else(|| inferred.param_types.get(index).cloned())
              .unwrap_or_else(Type::unknown);
            format!("{}: {ty}", param_name(&param.name, index))
          })
          .collect();
        let ret = signature
          .return_type
          .or_else(|| togi_types::fn_return_type(self.db, self.package, self.file, item.id))
          .or_else(|| inferred.return_type.clone())
          .unwrap_or_else(Type::unknown);
        let row = togi_types::fn_effect_row(self.db, self.package, self.file, item.id);
        let with = if row.is_empty() {
          String::new()
        } else {
          format!(" with {}", row.display())
        };
        let generics = generics_str(&generics);
        Some(format!(
          "fn {}{generics}({}) -> {ret}{with}",
          item.name,
          params.join(", ")
        ))
      },
      Item::Struct(item) if self.type_exported(item.exported, &item.name) => {
        let fields = togi_types::struct_fields(self.db, self.package, self.file, item.id);
        let body = if fields.fields.len() == 1 && fields.fields[0].name.is_none() {
          // Newtype: `UserId(String)`, no space before the parens.
          let generics = generics_str(&item.generic_params);
          return Some(format!(
            "{}struct {}{generics}({})",
            derives_prefix(item.derives),
            item.name,
            fields.fields[0].ty
          ));
        } else if fields.fields.is_empty() {
          "{}".to_owned()
        } else {
          let members: Vec<String> = fields
            .fields
            .iter()
            .enumerate()
            .map(|(index, field)| {
              let name = field
                .name
                .clone()
                .unwrap_or_else(|| format!("field{index}"));
              format!("{name}: {}", field.ty)
            })
            .collect();
          format!("{{ {} }}", members.join(", "))
        };
        let generics = generics_str(&item.generic_params);
        Some(format!(
          "{}struct {}{generics} {body}",
          derives_prefix(item.derives),
          item.name
        ))
      },
      Item::Enum(item) if self.type_exported(item.exported, &item.name) => {
        let variants = togi_types::enum_variants(self.db, self.package, self.file, item.id);
        let members: Vec<String> = variants
          .variants
          .iter()
          .map(|variant| {
            if variant.fields.is_empty() {
              variant.name.clone()
            } else if variant.fields.iter().all(|field| field.name.is_none()) {
              let tys: Vec<String> = variant
                .fields
                .iter()
                .map(|field| field.ty.to_string())
                .collect();
              format!("{}({})", variant.name, tys.join(", "))
            } else {
              let parts: Vec<String> = variant
                .fields
                .iter()
                .map(|field| {
                  field.name.as_ref().map_or_else(
                    || field.ty.to_string(),
                    |name| format!("{name}: {}", field.ty),
                  )
                })
                .collect();
              format!("{} {{ {} }}", variant.name, parts.join(", "))
            }
          })
          .collect();
        let tag_attr = if variants.tag.is_empty() || variants.tag == "type" {
          String::new()
        } else {
          format!("#[tag('{}')] ", variants.tag.replace('\'', "\\'"))
        };
        let generics = generics_str(&item.generic_params);
        Some(format!(
          "{}{tag_attr}enum {}{generics} {{ {} }}",
          derives_prefix(item.derives),
          item.name,
          members.join(", ")
        ))
      },
      Item::TypeAlias(item) if self.type_exported(item.exported, &item.name) => {
        let target = togi_types::type_alias_target(self.db, self.package, self.file, item.id);
        let ty = target.ty.unwrap_or_else(Type::unknown);
        let generics = generics_str(&item.generic_params);
        Some(format!("type {}{generics} = {ty}", item.name))
      },
      Item::Effect(item) if self.type_exported(item.exported, &item.name) => {
        let decl = togi_types::effect_decl(self.db, self.package, self.file, item.id);
        let ops: Vec<String> = decl
          .operations
          .iter()
          .enumerate()
          .map(|(op_index, operation)| {
            let hir_op = item.operations.get(op_index);
            let params: Vec<String> = operation
              .params
              .iter()
              .enumerate()
              .map(|(index, ty)| {
                let name = hir_op.and_then(|op| op.params.get(index)).map_or_else(
                  || format!("arg{index}"),
                  |param| param_name(&param.name, index),
                );
                format!("{name}: {ty}")
              })
              .collect();
            format!(
              "fn {}({}) -> {}",
              operation.name,
              params.join(", "),
              operation.ret
            )
          })
          .collect();
        let generics = generics_str(&item.generic_params);
        let body = if ops.is_empty() {
          "{}".to_owned()
        } else {
          format!("{{ {} }}", ops.join(", "))
        };
        Some(format!("effect {}{generics} {body}", item.name))
      },
      _ => None,
    }
  }

  /// Declarations for a type's derived functions (ADR-0009):
  /// `Type$encode` / `Type$decode` / `Type$inspect` for each trait
  /// the type derives.
  fn derived_blocks(
    &self,
    name: &str,
    generic_params: &[String],
    derives: togi_hir::DeriveFlags,
  ) -> Vec<String> {
    let owner = format!("{}#{name}", self.module);
    let args: Vec<Type> = generic_params
      .iter()
      .enumerate()
      .map(|(index, generic)| {
        Type::param(
          owner.clone(),
          u32::try_from(index).unwrap_or(u32::MAX),
          generic.clone(),
        )
      })
      .collect();
    let nominal = Type::nominal(DeclKey::new(self.module.clone(), name.to_owned()), args);
    let generics = generics_str(generic_params);
    let nominal_text = self.ty(&nominal, false);
    let mut blocks = Vec::new();
    if derives.encode {
      blocks.push(format!(
        "export function {name}$encode{generics}(value: {nominal_text}): unknown;"
      ));
    }
    if derives.decode {
      let result = self.ty(&Type::result(nominal, Type::string()), false);
      blocks.push(format!(
        "export function {name}$decode{generics}(raw: unknown): {result};"
      ));
    }
    if derives.inspect {
      blocks.push(format!(
        "export function {name}$inspect{generics}(value: {nominal_text}): string;"
      ));
    }
    blocks
  }

  /// Renders an exported `fn` (plain name, or `Type$name` for a method).
  fn fn_blocks(&self, item: &togi_hir::FnItem) -> Vec<String> {
    // `#[test]` functions are omitted from declarations (ADR-0032).
    if item.is_test {
      return Vec::new();
    }
    let exported = item.is_exported_value(self.tree)
      || self.is_listed(&item.js_name())
      || self.is_listed(&item.name);
    if !exported {
      return Vec::new();
    }
    let exported_name = self
      .listed_alias(&item.js_name())
      .or_else(|| self.listed_alias(&item.name))
      .map_or_else(|| item.js_name(), str::to_owned);
    vec![self.fn_decl(item, &exported_name)]
  }

  /// One exported function/method declaration.
  fn fn_decl(&self, item: &togi_hir::FnItem, exported_name: &str) -> String {
    let signature = togi_types::item_signature(self.db, self.package, self.file, item.id);
    let inferred = togi_types::infer_body(self.db, self.package, self.file, item.id);
    let mut generics: Vec<String> = Vec::new();
    for name in signature
      .type_generic_params
      .iter()
      .chain(&signature.generic_params)
    {
      if !generics.contains(name) {
        generics.push(name.clone());
      }
    }
    let mut param_text: Vec<String> = Vec::new();
    for (index, param) in signature.params.iter().enumerate() {
      let ty = param
        .ty
        .clone()
        .or_else(|| inferred.param_types.get(index).cloned())
        .unwrap_or_else(Type::unknown);
      let name = param_name(&param.name, index);
      param_text.push(format!("{}: {}", name, self.ty(&ty, false)));
    }
    let row = togi_types::fn_effect_row(self.db, self.package, self.file, item.id);
    if let Some(handlers) = self.handlers_type(&row) {
      let handlers_name = if param_text.iter().any(|text| text.starts_with("handlers:")) {
        "$handlers"
      } else {
        "handlers"
      };
      param_text.push(format!("{handlers_name}: {handlers}"));
    }
    let ret = signature
      .return_type
      .or_else(|| togi_types::fn_return_type(self.db, self.package, self.file, item.id))
      .or_else(|| inferred.return_type.clone())
      .unwrap_or_else(Type::unknown);
    let ret = self.promise_ret(&ret, &row);
    format!(
      "export function {exported_name}{}({}): {ret};",
      generics_str(&generics),
      param_text.join(", ")
    )
  }

  /// Renders an exported struct: a branded type for a one-field
  /// newtype, an interface otherwise (ADR-0021).
  fn struct_blocks(&self, item: &togi_hir::StructItem) -> Vec<String> {
    let fields = togi_types::struct_fields(self.db, self.package, self.file, item.id);
    let generics = generics_str(&item.generic_params);
    let decl = if fields.fields.len() == 1 && fields.fields[0].name.is_none() {
      let inner_ty = &fields.fields[0].ty;
      let inner = self.ty(inner_ty, true);
      let inner = if needs_parens(inner_ty) {
        format!("({inner})")
      } else {
        inner
      };
      format!(
        "export type {}{} = {inner} & {{ readonly __togi_brand: {} }};",
        item.name,
        generics,
        json_quote(&item.name)
      )
    } else {
      let mut members: Vec<String> = Vec::new();
      for (index, field) in fields.fields.iter().enumerate() {
        let name = field
          .name
          .clone()
          .unwrap_or_else(|| format!("field{index}"));
        members.push(format!("{}: {}", key(&name), self.ty(&field.ty, false)));
      }
      if members.is_empty() {
        format!("export interface {}{generics} {{}}", item.name)
      } else {
        format!(
          "export interface {}{generics} {{\n  {};\n}}",
          item.name,
          members.join(";\n  ")
        )
      }
    };
    let mut blocks = vec![decl];
    blocks.extend(self.derived_blocks(&item.name, &item.generic_params, item.derives));
    if let Some(alias) = self.listed_alias(&item.name)
      && alias != item.name
    {
      let call = if item.generic_params.is_empty() {
        item.name.clone()
      } else {
        format!("{}<{}>", item.name, item.generic_params.join(", "))
      };
      blocks.push(format!("export type {alias}{generics} = {call};"));
    }
    blocks
  }

  /// Renders an exported enum as a discriminated union (ADR-0020).
  fn enum_blocks(&self, item: &togi_hir::EnumItem) -> Vec<String> {
    let variants = togi_types::enum_variants(self.db, self.package, self.file, item.id);
    let generics = generics_str(&item.generic_params);
    let mut members: Vec<String> = Vec::new();
    for variant in &variants.variants {
      if variant.fields.is_empty() {
        members.push(json_quote(&variant.name));
        continue;
      }
      let mut parts = vec![format!(
        "{}: {}",
        key(&variants.tag),
        json_quote(&variant.name)
      )];
      for field in &variant.fields {
        let name = field.name.clone().unwrap_or_else(|| "value".to_owned());
        parts.push(format!("{}: {}", key(&name), self.ty(&field.ty, false)));
      }
      members.push(format!("{{ {} }}", parts.join("; ")));
    }
    let body = if members.is_empty() {
      "never".to_owned()
    } else {
      members.join(" | ")
    };
    let mut blocks = vec![format!("export type {}{generics} = {body};", item.name)];
    blocks.extend(self.derived_blocks(&item.name, &item.generic_params, item.derives));
    if let Some(alias) = self.listed_alias(&item.name)
      && alias != item.name
    {
      let call = if item.generic_params.is_empty() {
        item.name.clone()
      } else {
        format!("{}<{}>", item.name, item.generic_params.join(", "))
      };
      blocks.push(format!("export type {alias}{generics} = {call};"));
    }
    blocks
  }

  /// Renders an exported `type` alias.
  fn alias_blocks(&self, item: &togi_hir::TypeAliasItem) -> Vec<String> {
    let target = togi_types::type_alias_target(self.db, self.package, self.file, item.id);
    let ty = target.ty.unwrap_or_else(Type::unknown);
    let generics = generics_str(&item.generic_params);
    let mut blocks = vec![format!(
      "export type {}{generics} = {};",
      item.name,
      self.ty(&ty, false)
    )];
    if let Some(alias) = self.listed_alias(&item.name)
      && alias != item.name
    {
      let call = if item.generic_params.is_empty() {
        item.name.clone()
      } else {
        format!("{}<{}>", item.name, item.generic_params.join(", "))
      };
      blocks.push(format!("export type {alias}{generics} = {call};"));
    }
    blocks
  }

  /// Renders an effect declaration as an interface whose members are
  /// its operations (the handler shape, ADR-0016).
  fn effect_blocks(&self, item: &togi_hir::EffectItem) -> Vec<String> {
    let decl = togi_types::effect_decl(self.db, self.package, self.file, item.id);
    let generics = generics_str(&item.generic_params);
    let prefix = if self.type_exported(item.exported, &item.name) {
      "export "
    } else {
      ""
    };
    let mut members: Vec<String> = Vec::new();
    for (op_index, operation) in decl.operations.iter().enumerate() {
      let hir_op = item.operations.get(op_index);
      let mut params: Vec<String> = Vec::new();
      for (index, ty) in operation.params.iter().enumerate() {
        let name = hir_op.and_then(|op| op.params.get(index)).map_or_else(
          || format!("arg{index}"),
          |param| param_name(&param.name, index),
        );
        params.push(format!("{name}: {}", self.ty(ty, false)));
      }
      members.push(format!(
        "{}({}): {};",
        operation.name,
        params.join(", "),
        self.ty(&operation.ret, false)
      ));
    }
    let body = if members.is_empty() {
      format!("{prefix}interface {}{generics} {{}}", item.name)
    } else {
      format!(
        "{prefix}interface {}{generics} {{\n  {}\n}}",
        item.name,
        members.join("\n  ")
      )
    };
    let mut blocks = vec![body];
    if let Some(alias) = self.listed_alias(&item.name)
      && alias != item.name
    {
      let call = if item.generic_params.is_empty() {
        item.name.clone()
      } else {
        format!("{}<{}>", item.name, item.generic_params.join(", "))
      };
      blocks.push(format!("export type {alias}{generics} = {call};"));
    }
    blocks
  }

  /// Whether `name` exported by the togi module `source` names is
  /// type-only there (a `struct`/`enum`/`type`/`effect` with no
  /// JavaScript runtime export), so a re-export of it must use
  /// `export type`.
  fn target_is_type_only(&self, source: &str, name: &str) -> bool {
    let Some(target_path) = togi_hir::resolve_togi_specifier(&self.module, source) else {
      return false;
    };
    let Some(target) = togi_db::package_file(self.db, self.package, target_path) else {
      return false;
    };
    let exports = togi_hir::module_exports(self.db, self.package, target);
    exports.type_names.iter().any(|ty| ty == name) && !exports.exports_value(name)
  }

  /// Renders a local `export { … }` list: a `const` for each exported
  /// top-level `let` (inferred type), a re-export for each exported
  /// import; declarations are already covered by their items.
  fn export_named_local(&mut self, item: &togi_hir::ExportNamedItem) -> Vec<String> {
    let mut blocks: Vec<String> = Vec::new();
    for specifier in &item.specifiers {
      let exported = specifier.exported().to_owned();
      if self.emitted.contains(&exported) {
        continue;
      }
      if let Some((source, imported, kind)) = self.import_binding(&specifier.name) {
        let rewritten = togi_hir::rewrite_specifier(&source);
        let type_only = kind != togi_hir::ImportBindingKind::Namespace
          && self.target_is_type_only(&source, &imported);
        let type_keyword = if type_only { "type " } else { "" };
        let block = if kind == togi_hir::ImportBindingKind::Namespace {
          format!("export * as {exported} from {};", json_quote(&rewritten))
        } else if imported == exported {
          format!(
            "export {type_keyword}{{ {imported} }} from {};",
            json_quote(&rewritten)
          )
        } else {
          format!(
            "export {type_keyword}{{ {imported} as {exported} }} from {};",
            json_quote(&rewritten)
          )
        };
        blocks.push(block);
        self.emitted.insert(exported);
        continue;
      }
      if let Some(ty) = self.let_binding_type(&specifier.name) {
        blocks.push(format!("export const {exported}: {};", self.ty(&ty, false)));
        self.emitted.insert(exported);
      }
    }
    blocks
  }

  /// Renders `export { … } from '…'`, rewriting `.tg` to `.js`.
  /// Specifiers that are type-only in the target module (a
  /// `struct`/`enum`/`type`/`effect` with no JavaScript runtime
  /// export) go in an `export type { … }` statement; the rest keep
  /// the value form.
  fn export_named_from(&self, item: &togi_hir::ExportNamedItem) -> Vec<String> {
    let Some(source) = &item.source else {
      return Vec::new();
    };
    let render = |specifiers: &[String]| {
      format!(
        "export {{ {} }} from {};",
        specifiers.join(", "),
        json_quote(&togi_hir::rewrite_specifier(source))
      )
    };
    let mut values: Vec<String> = Vec::new();
    let mut types: Vec<String> = Vec::new();
    for specifier in &item.specifiers {
      let text = specifier.alias.as_ref().map_or_else(
        || specifier.name.clone(),
        |alias| format!("{} as {alias}", specifier.name),
      );
      if self.target_is_type_only(source, &specifier.name) {
        types.push(text);
      } else {
        values.push(text);
      }
    }
    let mut blocks = Vec::new();
    if !values.is_empty() {
      blocks.push(render(&values));
    }
    if !types.is_empty() {
      blocks.push(format!(
        "export type {{ {} }} from {};",
        types.join(", "),
        json_quote(&togi_hir::rewrite_specifier(source))
      ));
    }
    blocks
  }

  /// Renders `export * … from '…'`, rewriting `.tg` to `.js`.
  fn export_all_block(item: &togi_hir::ExportAllItem) -> Option<String> {
    let source = item.source.as_ref()?;
    let rewritten = json_quote(&togi_hir::rewrite_specifier(source));
    Some(item.name.as_ref().map_or_else(
      || format!("export * from {rewritten};"),
      |name| format!("export * as {name} from {rewritten};"),
    ))
  }

  /// The import binding introducing local `name`, if any: its source,
  /// the imported name, and its kind.
  fn import_binding(&self, name: &str) -> Option<(String, String, togi_hir::ImportBindingKind)> {
    for item in &self.tree.items {
      if let Item::Import(item) = item
        && let Some(binding) = item.bindings.iter().find(|binding| binding.local == name)
      {
        return Some((
          item.source.clone().unwrap_or_default(),
          binding.imported.clone(),
          binding.kind,
        ));
      }
    }
    None
  }

  /// The inferred type of a top-level binding named `name` (the last
  /// binding wins, as in togi shadowing).
  fn let_binding_type(&mut self, name: &str) -> Option<Type> {
    let top_level_ids: Vec<ItemId> = self
      .tree
      .items
      .iter()
      .filter_map(|item| match item {
        Item::TopLevel(item) => Some(item.id),
        _ => None,
      })
      .collect();
    let mut found: Option<Type> = None;
    for id in top_level_ids {
      let bindings = self.body_types(id).bindings.clone();
      for binding in bindings {
        if binding.name == name {
          found = Some(binding.ty);
        }
      }
    }
    found
  }
}

impl Ctx<'_> {
  /// Renders a lowered type as TypeScript. `nested` parenthesizes
  /// function types (generic arguments, union members).
  fn ty(&self, ty: &Type, nested: bool) -> String {
    match ty.data() {
      TypeData::Never => "never".to_owned(),
      TypeData::Unknown | TypeData::Extern | TypeData::Var(_) => "unknown".to_owned(),
      TypeData::Unit => "void".to_owned(),
      TypeData::Bool => "boolean".to_owned(),
      TypeData::Number | TypeData::Int => "number".to_owned(),
      TypeData::BigInt => "bigint".to_owned(),
      TypeData::Str => "string".to_owned(),
      TypeData::Array(elem) => format!("Array<{}>", self.ty(elem, true)),
      TypeData::Map(key, value) => {
        format!("Map<{}, {}>", self.ty(key, true), self.ty(value, true))
      },
      TypeData::Set(elem) => format!("Set<{}>", self.ty(elem, true)),
      TypeData::Promise(inner) => format!("Promise<{}>", self.ty(inner, true)),
      TypeData::Tuple(elems) => {
        let elems: Vec<String> = elems.iter().map(|elem| self.ty(elem, true)).collect();
        format!("[{}]", elems.join(", "))
      },
      TypeData::Function {
        params,
        ret,
        effects,
      } => {
        let mut texts: Vec<String> = params
          .iter()
          .enumerate()
          .map(|(index, param)| format!("arg{index}: {}", self.ty(param, true)))
          .collect();
        if let Some(handlers) = self.handlers_type(effects) {
          texts.push(format!("handlers: {handlers}"));
        }
        let rendered = format!(
          "({}) => {}",
          texts.join(", "),
          self.promise_ret(ret, effects)
        );
        if nested {
          format!("({rendered})")
        } else {
          rendered
        }
      },
      TypeData::Record { fields, .. } =>
        if fields.is_empty() {
          "{}".to_owned()
        } else {
          let members: Vec<String> = fields
            .iter()
            .map(|(name, field_ty)| format!("{}: {}", key(name), self.ty(field_ty, false)))
            .collect();
          format!("{{ {} }}", members.join("; "))
        },
      TypeData::Nominal { decl, args, .. } => self.nominal(decl, args),
      TypeData::Param { name, .. } => name.clone(),
      TypeData::Literal(text) => text.trim().to_owned(),
      TypeData::Union(members) => {
        let mut parts: Vec<String> = Vec::new();
        for member in members {
          let part = self.ty(member, true);
          if !parts.contains(&part) {
            parts.push(part);
          }
        }
        parts.join(" | ")
      },
    }
  }

  /// A nominal application: `Option`/`Result` get their ADR-0015
  /// shapes, everything else is its (possibly imported) name.
  fn nominal(&self, decl: &DeclKey, args: &[Type]) -> String {
    if decl.module == "core" && decl.name == "Jsx" {
      // `Jsx` is the configured JSX runtime's element type (ADR-0018).
      // Rendering it self-contained as `unknown` keeps the declaration
      // file valid under `tsc --strict` with no React types installed
      // (never `any`, like `Extern`), instead of naming a
      // `JSX.Element` type that only exists when the consumer has the
      // JSX runtime's own types.
      return "unknown".to_owned();
    }
    if decl.module == "core" && decl.name == "Option" {
      let inner = args.first().cloned().unwrap_or_else(Type::unknown);
      let mut parts = self.option_parts(&inner);
      if !parts.iter().any(|part| part == "undefined") {
        parts.push("undefined".to_owned());
      }
      return parts.join(" | ");
    }
    if decl.module == "core" && decl.name == "Result" {
      let ok = args.first().cloned().unwrap_or_else(Type::unknown);
      let err = args.get(1).cloned().unwrap_or_else(Type::unknown);
      return format!(
        "{{ readonly ok: true; readonly value: {} }} | {{ readonly ok: false; readonly error: {} }}",
        self.ty(&ok, true),
        self.ty(&err, true)
      );
    }
    let name = self.ts_name(decl);
    if args.is_empty() {
      name
    } else {
      let args: Vec<String> = args.iter().map(|arg| self.ty(arg, true)).collect();
      format!("{name}<{}>", args.join(", "))
    }
  }

  /// The union parts of an `Option<T>` payload. When `T` may itself
  /// be empty (a nested `Option` or `()`), `Some(None)` is the
  /// `Symbol.for('togi.none:1')` marker at runtime (ADR-0015), so
  /// the union must include `symbol` — flattening to `T | undefined`
  /// would let a strict consumer narrow that symbol to `T`.
  fn option_parts(&self, ty: &Type) -> Vec<String> {
    if let TypeData::Nominal { decl, args, .. } = ty.data()
      && decl.module == "core"
      && decl.name == "Option"
    {
      let inner = args.first().cloned().unwrap_or_else(Type::unknown);
      let mut parts = self.option_parts(&inner);
      if !parts.iter().any(|part| part == "symbol") {
        parts.push("symbol".to_owned());
      }
      if !parts.iter().any(|part| part == "undefined") {
        parts.push("undefined".to_owned());
      }
      return parts;
    }
    if matches!(ty.data(), TypeData::Unit) {
      // `Option<()>` (and any other empty-carrying payload): `()` is
      // `void` here, but `Some(())` is the marker symbol, not
      // `undefined`, so include `symbol` alongside.
      let mut parts = vec![self.ty(ty, true)];
      if !parts.iter().any(|part| part == "symbol") {
        parts.push("symbol".to_owned());
      }
      return parts;
    }
    vec![self.ty(ty, true)]
  }

  /// The trailing `handlers` parameter type for a row needing
  /// evidence (a handled effect or an effect variable), or `None`
  /// for a pure/native row. Keyed by effect name, as emitted `$h`.
  fn handlers_type(&self, row: &EffectRow) -> Option<String> {
    let mut parts: Vec<String> = Vec::new();
    for app in row.sorted_effects() {
      if app.is_native() {
        continue;
      }
      parts.push(format!(
        "{}: {}",
        key(&app.decl.name),
        self.effect_app_type(&app)
      ));
    }
    if !row.vars.is_empty() {
      parts.push("[effect: string]: unknown".to_owned());
    }
    if parts.is_empty() {
      None
    } else {
      Some(format!("{{ {} }}", parts.join("; ")))
    }
  }

  /// One effect application as a type (`Log`, `State<string>`).
  /// A local effect that is not exported has no name a consumer can
  /// refer to, so its handler object shape is inlined instead
  /// (`handlers: { Log: { log(message: string): void } }`).
  fn effect_app_type(&self, app: &EffectApp) -> String {
    if let Some(shape) = self.inline_effect_shape(app) {
      return shape;
    }
    let name = self.ts_name(&app.decl);
    if app.args.is_empty() {
      name
    } else {
      let args: Vec<String> = app.args.iter().map(|arg| self.ty(arg, true)).collect();
      format!("{name}<{}>", args.join(", "))
    }
  }

  /// The inlined handler shape of a local, unexported effect
  /// application, or `None` when the effect's interface name is
  /// usable (exported here, or imported from another module).
  fn inline_effect_shape(&self, app: &EffectApp) -> Option<String> {
    if app.decl.module != self.module {
      return None;
    }
    let item = self.tree.items.iter().find_map(|item| {
      if let Item::Effect(item) = item
        && item.name == app.decl.name
      {
        Some(item)
      } else {
        None
      }
    })?;
    if self.type_exported(item.exported, &item.name) {
      return None;
    }
    let decl = togi_types::effect_decl(self.db, self.package, self.file, item.id);
    let mut members: Vec<String> = Vec::new();
    for (op_index, operation) in decl.operations.iter().enumerate() {
      let hir_op = item.operations.get(op_index);
      let mut params: Vec<String> = Vec::new();
      for (index, ty) in operation.params.iter().enumerate() {
        let name = hir_op.and_then(|op| op.params.get(index)).map_or_else(
          || format!("arg{index}"),
          |param| param_name(&param.name, index),
        );
        let substituted = substitute_effect_args(ty, &item.generic_params, &app.args, 0);
        params.push(format!("{name}: {}", self.ty(&substituted, false)));
      }
      let ret = substitute_effect_args(&operation.ret, &item.generic_params, &app.args, 0);
      members.push(format!(
        "{}({}): {};",
        operation.name,
        params.join(", "),
        self.ty(&ret, false)
      ));
    }
    if members.is_empty() {
      Some("{}".to_owned())
    } else {
      Some(format!("{{ {} }}", members.join(" ")))
    }
  }

  /// The return type under `Async`: `Promise<R>`, unless the written
  /// return type already is a promise.
  fn promise_ret(&self, ret: &Type, row: &EffectRow) -> String {
    let is_async = row
      .effects
      .iter()
      .any(|app| app.decl.module == "core" && app.decl.name == "Async");
    if is_async && !matches!(ret.data(), TypeData::Promise(_)) {
      format!("Promise<{}>", self.ty(ret, true))
    } else {
      self.ty(ret, false)
    }
  }
}

/// Replaces an effect declaration's generic parameters with one
/// application's arguments, for inlining its handler shape.
fn substitute_effect_args(
  ty: &Type,
  generic_params: &[String],
  args: &[Type],
  depth: usize,
) -> Type {
  if depth > 64 {
    return ty.clone();
  }
  match ty.data() {
    TypeData::Param { name, .. } => generic_params
      .iter()
      .position(|param| param == name)
      .and_then(|index| args.get(index))
      .cloned()
      .unwrap_or_else(|| ty.clone()),
    TypeData::Array(elem) => Type::array(substitute_effect_args(
      elem,
      generic_params,
      args,
      depth + 1,
    )),
    TypeData::Set(elem) => Type::set(substitute_effect_args(
      elem,
      generic_params,
      args,
      depth + 1,
    )),
    TypeData::Promise(elem) => Type::promise(substitute_effect_args(
      elem,
      generic_params,
      args,
      depth + 1,
    )),
    TypeData::Map(key, value) => Type::map(
      substitute_effect_args(key, generic_params, args, depth + 1),
      substitute_effect_args(value, generic_params, args, depth + 1),
    ),
    TypeData::Tuple(elems) => Type::tuple(
      elems
        .iter()
        .map(|elem| substitute_effect_args(elem, generic_params, args, depth + 1))
        .collect(),
    ),
    TypeData::Nominal {
      decl,
      args: ty_args,
      ..
    } => Type::nominal(
      decl.clone(),
      ty_args
        .iter()
        .map(|arg| substitute_effect_args(arg, generic_params, args, depth + 1))
        .collect(),
    ),
    TypeData::Record { fields, .. } => Type::record(
      fields
        .iter()
        .map(|(name, field_ty)| {
          (
            name.clone(),
            substitute_effect_args(field_ty, generic_params, args, depth + 1),
          )
        })
        .collect(),
    ),
    TypeData::Function {
      params,
      ret,
      effects,
    } => Type::function_with_effects(
      params
        .iter()
        .map(|param| substitute_effect_args(param, generic_params, args, depth + 1))
        .collect(),
      substitute_effect_args(ret, generic_params, args, depth + 1),
      EffectRow {
        effects: effects
          .effects
          .iter()
          .map(|app| EffectApp {
            decl: app.decl.clone(),
            name: app.name.clone(),
            args: app
              .args
              .iter()
              .map(|arg| substitute_effect_args(arg, generic_params, args, depth + 1))
              .collect(),
          })
          .collect(),
        vars: effects.vars.clone(),
      },
    ),
    TypeData::Union(members) => Type::new(TypeData::Union(
      members
        .iter()
        .map(|member| substitute_effect_args(member, generic_params, args, depth + 1))
        .collect(),
    )),
    _ => ty.clone(),
  }
}

/// Whether `ty` needs parentheses before an intersection (`& brand`).
fn needs_parens(ty: &Type) -> bool {
  match ty.data() {
    TypeData::Union(_) | TypeData::Function { .. } => true,
    TypeData::Nominal { decl, .. } => decl.module == "core" && decl.name == "Option",
    _ => false,
  }
}

/// Whether `name` is a plain TypeScript identifier.
fn is_ident(name: &str) -> bool {
  let mut chars = name.chars();
  chars.next().is_some_and(|first| {
    (first.is_alphabetic() || first == '_' || first == '$')
      && chars.all(|ch| ch.is_alphanumeric() || ch == '_' || ch == '$')
  })
}

/// A record/interface field key: bare when an identifier, quoted
/// otherwise.
fn key(name: &str) -> String {
  if is_ident(name) {
    name.to_owned()
  } else {
    json_quote(name)
  }
}

/// A double-quoted, escaped string literal.
fn json_quote(text: &str) -> String {
  let mut out = String::from("\"");
  for ch in text.chars() {
    match ch {
      '"' => out.push_str("\\\""),
      '\\' => out.push_str("\\\\"),
      '\n' => out.push_str("\\n"),
      '\r' => out.push_str("\\r"),
      '\t' => out.push_str("\\t"),
      ch if ch.is_control() => {
        use std::fmt::Write as _;
        let _ = write!(out, "\\u{:04x}", u32::from(ch));
      },
      ch => out.push(ch),
    }
  }
  out.push('"');
  out
}

/// `#[derive(Eq, Inspect)] ` for the derived traits, empty when none.
fn derives_prefix(derives: togi_hir::DeriveFlags) -> String {
  let mut traits: Vec<&str> = Vec::new();
  if derives.eq {
    traits.push("Eq");
  }
  if derives.inspect {
    traits.push("Inspect");
  }
  if derives.decode {
    traits.push("Decode");
  }
  if derives.encode {
    traits.push("Encode");
  }
  if traits.is_empty() {
    String::new()
  } else {
    format!("#[derive({})] ", traits.join(", "))
  }
}

/// The `TSDoc` block for a declaration (ADR-0028): the existing doc
/// text (when any) followed by an `@togi <tag>` line, in one valid
/// `/** … */` block. A single existing block is re-emitted in
/// canonical multiline form; anything else keeps its text and gains
/// a second tag block.
fn togi_doc_block(doc: &str, tag: &str) -> String {
  let tag = format!(
    "@togi {}",
    tag.replace("*/", "* /").replace('\n', " ").trim()
  );
  if doc.is_empty() {
    return format!("/** {tag} */");
  }
  let trimmed = doc.trim();
  let single =
    trimmed.starts_with("/**") && trimmed.ends_with("*/") && trimmed.matches("/**").count() == 1;
  if !single {
    return format!("{doc}\n/** {tag} */");
  }
  let inner = trimmed[3 .. trimmed.len() - 2].trim();
  if inner.is_empty() {
    return format!("/** {tag} */");
  }
  let mut out = String::from("/**");
  for line in inner.lines() {
    let text = line.trim_start();
    let text = text
      .strip_prefix('*')
      .map_or(text, |rest| rest.strip_prefix(' ').unwrap_or(rest));
    let text = text.trim_end();
    if text.is_empty() {
      out.push_str("\n *");
    } else {
      out.push_str("\n * ");
      out.push_str(text);
    }
  }
  out.push_str("\n * ");
  out.push_str(&tag);
  out.push_str("\n */");
  out
}

/// `<T, U>` for generic parameter names, empty when there are none.
fn generics_str(names: &[String]) -> String {
  if names.is_empty() {
    String::new()
  } else {
    format!("<{}>", names.join(", "))
  }
}

/// A parameter's TypeScript name: the written name, or `arg<index>`
/// for pattern placeholders (`$param<index>`, unwritable in source).
fn param_name(name: &str, index: usize) -> String {
  if name.starts_with('$') || !is_ident(name) {
    format!("arg{index}")
  } else {
    name.to_owned()
  }
}

/// The relative `.js` specifier naming module `to` from a module at
/// `from` (both package-relative `.tg` paths).
fn relative_js_specifier(from: &str, to: &str) -> String {
  let to_js = togi_hir::rewrite_specifier(to);
  let from_dir: Vec<&str> = from
    .rsplit_once('/')
    .map_or_else(Vec::new, |(dir, _)| dir.split('/').collect());
  let to_parts: Vec<&str> = to_js.split('/').collect();
  let mut common = 0_usize;
  while common < from_dir.len() && common < to_parts.len() && from_dir[common] == to_parts[common] {
    common += 1;
  }
  let mut specifier = String::new();
  for _ in common .. from_dir.len() {
    specifier.push_str("../");
  }
  specifier.push_str(&to_parts[common ..].join("/"));
  if specifier.starts_with('.') {
    specifier
  } else {
    format!("./{specifier}")
  }
}

/// The doc comments of every item of `file`, in item order (the
/// `/** … */` trivia pieces leading each item's first token, ADR-0010).
fn doc_comments(db: &dyn Db, file: SourceFile) -> Vec<String> {
  let parsed = togi_db::parse(db, file);
  let Some(module) = parsed.module() else {
    return Vec::new();
  };
  let list = module.items();
  let mut docs: Vec<String> = Vec::new();
  for item in &list {
    let node = item.syntax();
    let Some(first) = node.first_token() else {
      docs.push(String::new());
      continue;
    };
    let comments: Vec<String> = first
      .leading_trivia()
      .pieces()
      .filter(|piece| piece.kind().is_comment() && piece.text().starts_with("/**"))
      .map(|piece| piece.text().to_owned())
      .collect();
    docs.push(comments.join("\n"));
  }
  docs
}

#[cfg(test)]
mod tests {
  use togi_db::{Database, Package, SourceFile};
  use togi_syntax::FileKind;

  use super::{TogiDtsItem, emit_dts, name, parse_togi_dts_interface};

  #[test]
  fn name_is_stable() {
    assert_eq!(name(), "togi_dts");
  }

  /// Emits the `.d.ts` of a one-file package whose module is `main.tg`
  /// (plus any extra `path -> source` modules).
  fn emit(source: &str, extra: &[(&str, &str)]) -> Option<String> {
    let db = Database::default();
    let mut files = vec![SourceFile::new(
      &db,
      "main.tg".to_owned(),
      source.to_owned(),
      FileKind::Tg,
    )];
    for (path, text) in extra {
      files.push(SourceFile::new(
        &db,
        (*path).to_owned(),
        (*text).to_owned(),
        FileKind::Tg,
      ));
    }
    let package = Package::new(&db, String::new(), files.clone());
    emit_dts(&db, package, files[0])
  }

  #[test]
  fn emits_structs_newtypes_and_enums() {
    let dts = emit(
      "export struct Point<T> { x: T, y: T }\n\
       export struct UserId(String)\n\
       export enum Shape { Circle(Number), Rect { width: Number, height: Number }, Empty }\n\
       #[tag('kind')]\n\
       export enum Asset { Image { type: String, src: String } }\n",
      &[],
    )
    .unwrap();
    assert!(
      dts.contains("export interface Point<T> {\n  x: T;\n  y: T;\n}"),
      "{dts}"
    );
    assert!(
      dts.contains("export type UserId = string & { readonly __togi_brand: \"UserId\" };"),
      "{dts}"
    );
    assert!(
      dts.contains(
        "export type Shape = { type: \"Circle\"; value: number } | { type: \"Rect\"; width: number; height: number } | \"Empty\";"
      ),
      "{dts}"
    );
    assert!(
      dts.contains("export type Asset = { kind: \"Image\"; type: string; src: string };"),
      "{dts}"
    );
  }

  #[test]
  fn emits_aliases_option_result_and_primitives() {
    let dts = emit(
      "export type Align = 'left' | 'center'\n\
       export fn f(a: Int, b: BigInt, c: Bool, d: (), e: Never, g: Unknown, h: Option<Option<Int>>, i: Result<Int, String>, j: (Int, String), k: Array<Map<String, Set<Int>>>) -> Option<Int> = None\n",
      &[],
    )
    .unwrap();
    assert!(
      dts.contains("export type Align = 'left' | 'center';"),
      "{dts}"
    );
    assert!(dts.contains("a: number"), "{dts}");
    assert!(dts.contains("b: bigint"), "{dts}");
    assert!(dts.contains("c: boolean"), "{dts}");
    assert!(dts.contains("d: void"), "{dts}");
    assert!(dts.contains("e: never"), "{dts}");
    assert!(dts.contains("g: unknown"), "{dts}");
    // Nested `Option<Option<Int>>`: `Some(None)` is the marker
    // symbol at runtime (ADR-0015), so the union names `symbol`.
    assert!(dts.contains("h: number | symbol | undefined"), "{dts}");
    assert!(
      dts.contains("i: { readonly ok: true; readonly value: number } | { readonly ok: false; readonly error: string }"),
      "{dts}"
    );
    assert!(dts.contains("j: [number, string]"), "{dts}");
    assert!(dts.contains("k: Array<Map<string, Set<number>>>"), "{dts}");
    assert!(!dts.contains("any"), "{dts}");
  }

  #[test]
  fn emits_jsx_as_unknown() {
    // `Jsx` (ADR-0018) renders self-contained: `unknown`, never `any`
    // and never a `JSX.Element` name that needs React's types.
    let dts = emit("export fn passthrough(element: Jsx) -> Jsx = element\n", &[
    ])
    .unwrap();
    assert!(
      dts.contains("export function passthrough(element: unknown): unknown;"),
      "{dts}"
    );
    assert!(!dts.contains("any"), "{dts}");
    assert!(!dts.contains("JSX"), "{dts}");
  }

  #[test]
  fn emits_async_effects_and_function_types() {
    let dts = emit(
      "export effect Log { fn log(message: String) -> () }\n\
       export fn greet(name: String) -> String with Log {\n\
         log('hi {name}')\n\
         'hi {name}'\n\
       }\n\
       export fn fetchIt(url: String) -> String with Async + Js = fetch(url).await\n\
       export fn call(f: fn(Int) -> String with Log) -> String with Log = f(1)\n\
       export fn plain(f: fn(Int) -> String) -> fn(Int) -> String = f\n",
      &[],
    )
    .unwrap();
    assert!(
      dts.contains("export interface Log {\n  log(message: string): void;\n}"),
      "{dts}"
    );
    assert!(
      dts.contains("export function greet(name: string, handlers: { Log: Log }): string;"),
      "{dts}"
    );
    assert!(
      dts.contains("export function fetchIt(url: string): Promise<string>;"),
      "{dts}"
    );
    assert!(
      dts.contains("f: (arg0: number, handlers: { Log: Log }) => string"),
      "{dts}"
    );
    assert!(dts.contains("f: (arg0: number) => string"), "{dts}");
  }

  #[test]
  fn inlines_unexported_effect_in_exported_signature() {
    // An exported function using a non-exported effect must not
    // reference the unexported interface name in its signature.
    let dts = emit(
      "effect PrivateLog { fn log(message: String) -> () }\n\
       export fn greet(name: String) -> String with PrivateLog {\n\
         log('hi {name}')\n\
         'hi {name}'\n\
       }\n",
      &[],
    )
    .unwrap();
    assert!(
      dts.contains("handlers: { PrivateLog: { log(message: string): void; } }"),
      "{dts}"
    );
    assert!(!dts.contains("PrivateLog: PrivateLog"), "{dts}");
  }

  #[test]
  fn emits_methods_generics_and_tsdoc() {
    let dts = emit(
      "/** A point. */\n\
       export struct Point<T> { x: T, y: T }\n\
       fn Point::swap(self) -> Point<T> = Point { x: self.y, y: self.x }\n\
       export fn identity<T>(value: T) -> T = value\n",
      &[],
    )
    .unwrap();
    assert!(
      dts.contains(
        "/**\n * A point.\n * @togi struct Point<T> { x: T, y: T }\n */\nexport interface Point<T>"
      ),
      "{dts}"
    );
    assert!(dts.contains("@togi fn swap"), "{dts}");
    assert!(
      dts.contains("export function Point$swap<T>(self: Point<T>): Point<T>;"),
      "{dts}"
    );
    assert!(
      dts.contains("export function identity<T>(value: T): T;"),
      "{dts}"
    );
  }

  #[test]
  fn emits_reexports_and_imports() {
    let main = emit(
      "import { Point } from './shapes.tg'\n\
       export fn origin() -> Point<Number> = Point { x: 0, y: 0 }\n\
       export { Size } from './shapes.tg'\n\
       export * from './shapes.tg'\n\
       export * as shapes from './shapes.tg'\n",
      &[(
        "shapes.tg",
        "export struct Point<T> { x: T, y: T }\nexport struct Size { width: Number }\n",
      )],
    )
    .unwrap();
    assert!(
      main.contains("import type { Point } from \"./shapes.js\";"),
      "{main}"
    );
    assert!(
      main.contains("export function origin(): Point<number>;"),
      "{main}"
    );
    // `Size` is a type-only declaration in `shapes.tg` (no runtime
    // export), so the re-export must be `export type`.
    assert!(
      main.contains("export type { Size } from \"./shapes.js\";"),
      "{main}"
    );
    assert!(main.contains("export * from \"./shapes.js\";"), "{main}");
    assert!(
      main.contains("export * as shapes from \"./shapes.js\";"),
      "{main}"
    );
  }

  #[test]
  fn emits_type_only_export_lists() {
    // A local `export { … }` naming type-only declarations: each
    // declaration is emitted as an exported type (never a bare
    // value `export { Foo };`, which would name a runtime export
    // that does not exist).
    let dts = emit(
      "struct Foo { x: Int }\n\
       enum Bar { A, B }\n\
       type Baz = String\n\
       effect Log { fn log(message: String) -> () }\n\
       export { Foo }\n\
       export { Bar }\n\
       export { Baz }\n\
       export { Log }\n",
      &[],
    )
    .unwrap();
    assert!(dts.contains("export interface Foo"), "{dts}");
    assert!(dts.contains("export type Bar"), "{dts}");
    assert!(dts.contains("export type Baz = string;"), "{dts}");
    assert!(dts.contains("export interface Log"), "{dts}");
    assert!(!dts.contains("export { Foo };"), "{dts}");
    assert!(!dts.contains("export { Bar };"), "{dts}");
    assert!(!dts.contains("export { Baz };"), "{dts}");
    assert!(!dts.contains("export { Log };"), "{dts}");

    // Importing a type-only name and re-exporting it locally is an
    // `export type … from …`, matching the target's erased runtime.
    let main = emit(
      "import { Size } from './shapes.tg'\n\
       export { Size }\n\
       export fn area(s: Size) -> Int = s.w\n",
      &[("shapes.tg", "export struct Size { w: Int }\n")],
    )
    .unwrap();
    assert!(
      main.contains("export type { Size } from \"./shapes.js\";"),
      "{main}"
    );
    assert!(!main.contains("export { Size } from"), "{main}");
  }

  #[test]
  fn emits_exported_lets_and_default() {
    let dts = emit(
      "let version = '1'\nexport { version }\nexport default 42\n",
      &[],
    )
    .unwrap();
    assert!(dts.contains("export const version: string;"), "{dts}");
    assert!(dts.contains("declare const _default: number;"), "{dts}");
    assert!(dts.contains("export default _default;"), "{dts}");
  }

  #[test]
  fn emits_togi_interface_tags() {
    let dts = emit(
      "export struct Point<T> { x: T, y: T }\n\
       export struct UserId(String)\n\
       export enum Shape { Circle(Number), Rect { width: Number }, Empty }\n\
       export effect Log { fn log(message: String) -> () }\n\
       export type Align = 'left' | 'center'\n\
       export fn greet(name: String) -> String with Log {\n\
         log('hi {name}')\n\
         'hi {name}'\n\
       }\n",
      &[],
    )
    .unwrap();
    assert!(
      dts.starts_with("/** @togi-interface 1 */\n"),
      "interface header must come first: {dts}"
    );
    assert!(
      dts.contains("/** @togi struct Point<T> { x: T, y: T } */"),
      "{dts}"
    );
    assert!(dts.contains("/** @togi struct UserId(String) */"), "{dts}");
    assert!(
      dts.contains("/** @togi enum Shape { Circle(Number), Rect { width: Number }, Empty } */"),
      "{dts}"
    );
    assert!(
      dts.contains("/** @togi effect Log { fn log(message: String) -> () } */"),
      "{dts}"
    );
    assert!(
      dts.contains("/** @togi type Align = 'left' | 'center' */"),
      "{dts}"
    );
    assert!(
      dts.contains("/** @togi fn greet(name: String) -> String with Log */\nexport function greet"),
      "{dts}"
    );
  }

  #[test]
  fn togi_tags_keep_dts_valid_typescript() {
    // The tagged `.d.ts` must still check cleanly as strict TS.
    let dts = emit(
      "/** A point. */\n\
       export struct Point<T> { x: T, y: T }\n\
       export fn origin() -> Point<Number> = Point { x: 0, y: 0 }\n",
      &[],
    )
    .unwrap();
    let result = crate::shadow::check_shadow_ts(&crate::shadow::ShadowCheckRequest {
      project_root: &std::env::temp_dir(),
      virtual_file_name: "__togi_shadow__.d.ts",
      source: &dts,
      probes: &[],
      sibling_files: &[],
    });
    assert!(
      result.diagnostics.is_empty(),
      "tagged .d.ts must be valid TypeScript: {:?}\n{dts}",
      result.diagnostics
    );
  }

  #[test]
  fn togi_interface_round_trips_every_exported_item() {
    let dts = emit(
      "/** A point. */\n\
       export struct Point<T> { x: T, y: T }\n\
       export enum Shape { Circle(Number), Empty }\n\
       export effect Log { fn log(message: String) -> () }\n\
       export type Align = 'left' | 'center'\n\
       export fn greet(name: String) -> String with Log {\n\
         log('hi {name}')\n\
         'hi {name}'\n\
       }\n",
      &[],
    )
    .unwrap();
    let interface = parse_togi_dts_interface(&dts).expect("emitted .d.ts carries the header");
    assert_eq!(interface.version, 1);
    assert_eq!(
      interface.items,
      vec![
        TogiDtsItem::Struct {
          signature: "struct Point<T> { x: T, y: T }".to_owned(),
        },
        TogiDtsItem::Enum {
          signature: "enum Shape { Circle(Number), Empty }".to_owned(),
        },
        TogiDtsItem::Effect {
          signature: "effect Log { fn log(message: String) -> () }".to_owned(),
        },
        TogiDtsItem::TypeAlias {
          signature: "type Align = 'left' | 'center'".to_owned(),
        },
        TogiDtsItem::Fn {
          signature: "fn greet(name: String) -> String with Log".to_owned(),
        },
      ],
      "{dts}"
    );
    let names: Vec<Option<&str>> = interface.items.iter().map(TogiDtsItem::name).collect();
    assert_eq!(names, vec![
      Some("Point"),
      Some("Shape"),
      Some("Log"),
      Some("Align"),
      Some("greet")
    ]);
    assert_eq!(interface.items[4].effects(), vec!["Log".to_owned()]);
    assert!(
      interface.items[.. 4]
        .iter()
        .all(|item| item.effects().is_empty())
    );
  }

  #[test]
  fn togi_interface_is_none_without_header() {
    assert!(parse_togi_dts_interface("export declare function f(): void;\n").is_none());
    // Tags alone do not make an interface: the header is required.
    assert!(parse_togi_dts_interface("/** @togi fn f() -> Int */\n").is_none());
    assert!(parse_togi_dts_interface("").is_none());
  }

  #[test]
  fn emits_nothing_on_errors() {
    assert!(
      emit("export fn bad(x: Nope) -> Int = 1\n", &[]).is_none(),
      "a broken module emits no declarations"
    );
  }
}
