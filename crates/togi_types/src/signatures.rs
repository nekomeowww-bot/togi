//! Signature lowering (ADR-0003): HIR type annotations become [`Type`]s.
//!
//! The queries here are *position-free*: they read only the plain
//! (source-map-free) item trees, so editing a function body — which never
//! reaches the item tree — cannot re-run them, and a comment-only edit
//! backdates them. Problems found while lowering (a missing parameter
//! annotation, a missing exported return type, a cyclic alias) are
//! recorded as [`TypeIssue`]s with position-free locations; the rangeful
//! diagnostic queries in [`crate::infer`] map them onto CST ranges.
//!
//! Lowering resolves a type name the way resolution does (ADR-0023):
//! generic parameters of the owning item, then local `struct`/`enum`/
//! `type` declarations, then an imported declaration traced through
//! re-exports to its origin, then the built-in type names. A dotted
//! name whose first segment is a namespace import names a declaration
//! of that module; any other dotted name (`THREE.Mesh`) is `Extern`.
//! Aliases expand (with generic substitution and cycle detection);
//! parameters' record types are open, every other record is closed.

use std::collections::{BTreeMap, BTreeSet};

use togi_db::{
  CYCLIC_ALIAS_CODE,
  Db,
  INVALID_METHOD_RECEIVER_CODE,
  MISSING_ANNOTATION_CODE,
  MISSING_RETURN_TYPE_CODE,
  Package,
  SourceFile,
};
use togi_hir::{
  self,
  ExprId,
  ImportBindingKind,
  Item,
  ItemId,
  ModuleItemTree,
  PatternId,
  StructItem,
  Type as HirType,
  TypeAliasItem,
  TypeField,
  TypeId,
};

use crate::ty::{DeclKey, EffectApp, EffectRow, EffectVar, RowTail, Type, TypeData};

/// Where a [`TypeIssue`] happened, without any CST range (ranges live in
/// the rangeful diagnostic queries).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum IssueAt {
  /// An expression in a body arena.
  Expr(ExprId),
  /// A pattern in a body arena.
  Pattern(PatternId),
  /// The `index`-th parameter of the named function whose signature is
  /// being lowered.
  Param(u16),
  /// A parameter of a closure expression.
  ClosureParam {
    /// The closure expression.
    expr: ExprId,
    /// The parameter index.
    index: u16,
  },
  /// A type annotation in a body arena (a `let`/closure annotation).
  BodyType(TypeId),
  /// The `Type` of a method receiver (`fn Type::name`).
  Receiver,
  /// The item being lowered as a whole (its name range is used).
  Item,
}

/// One problem found by signature lowering or body inference, carrying a
/// position-free location (see [`IssueAt`]).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct TypeIssue {
  /// The stable diagnostic code (`togi/type-mismatch`, …).
  pub code: String,
  /// The diagnostic message (without the code).
  pub message: String,
  /// Where it happened.
  pub at: IssueAt,
  /// Whether the issue is a warning (does not stop emission), rather
  /// than an error.
  pub warning: bool,
}

impl TypeIssue {
  /// Builds an issue.
  #[must_use]
  pub fn new(code: impl Into<String>, message: impl Into<String>, at: IssueAt) -> Self {
    Self {
      code: code.into(),
      message: message.into(),
      at,
      warning: false,
    }
  }

  /// Builds a warning issue.
  #[must_use]
  pub fn warning(code: impl Into<String>, message: impl Into<String>, at: IssueAt) -> Self {
    Self {
      warning: true,
      ..Self::new(code, message, at)
    }
  }
}

/// One lowered function parameter.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ParamSig {
  /// The parameter name (a fresh `$param<index>` placeholder for a
  /// pattern parameter; see `togi_hir::Param`).
  pub name: String,
  /// Its annotation, lowered; `None` when the parameter is unannotated
  /// (a `togi/missing-annotation` issue is recorded alongside).
  pub ty: Option<Type>,
  /// Whether declared `mut`.
  pub mutable: bool,
  /// The written pattern text for a pattern parameter (diagnostics and
  /// dumps); `None` for a plain name.
  pub pattern_text: Option<String>,
}

/// A lowered function signature.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct FnSignature {
  /// The function name (empty for a non-function item; the method
  /// name for a method).
  pub name: String,
  /// Whether declared `export`.
  pub exported: bool,
  /// The receiver type's name for a method (`Shape` in
  /// `fn Shape::area`); `None` for a plain function.
  pub receiver_type_name: Option<String>,
  /// Whether this method takes `self` as its first parameter.
  pub has_self: bool,
  /// The receiver type's generic parameter names, in scope for the
  /// whole declaration (empty for plain functions and non-generic
  /// receiver types).
  pub type_generic_params: Vec<String>,
  /// The owner key the receiver type's generic parameters carry
  /// (`module path#type name`); empty for plain functions.
  pub type_owner: String,
  /// Generic parameter names, in order (the method's own `<…>`, for a
  /// method).
  pub generic_params: Vec<String>,
  /// The owner key generic parameters of this function carry
  /// (`module path#function name`).
  pub owner: String,
  /// Parameters, in order.
  pub params: Vec<ParamSig>,
  /// The `->` return type, if annotated. An exported function without
  /// one records a `togi/missing-return-type` issue; a private one has
  /// its return type inferred by `infer_body`.
  pub return_type: Option<Type>,
  /// The declared effect row (`with …`), if written. `None` means the
  /// row is inferred (private) or a missing-effects problem (exported,
  /// reported by body inference, which knows the performed row).
  pub effects: Option<crate::ty::EffectRow>,
  /// Signature problems, in source order.
  pub issues: Vec<TypeIssue>,
}

/// One lowered `struct`/variant field.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct FieldSig {
  /// The field name, if written (a bare field type has none).
  pub name: Option<String>,
  /// The field's type, lowered in the declaring module.
  pub ty: Type,
}

/// A lowered `struct` declaration's fields.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct StructFields {
  /// The struct name (empty for a non-struct item).
  pub name: String,
  /// Generic parameter names, in order.
  pub generic_params: Vec<String>,
  /// The owner key for this declaration's generic parameters.
  pub owner: String,
  /// Fields, in declaration order.
  pub fields: Vec<FieldSig>,
  /// Lowering problems, in source order.
  pub issues: Vec<TypeIssue>,
}

/// One lowered enum variant.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct VariantSig {
  /// The variant name.
  pub name: String,
  /// Fields, in declaration order.
  pub fields: Vec<FieldSig>,
}

/// A lowered `enum` declaration.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct EnumVariants {
  /// The enum name (empty for a non-enum item).
  pub name: String,
  /// The discriminant key for variants with data.
  pub tag: String,
  /// Generic parameter names, in order.
  pub generic_params: Vec<String>,
  /// The owner key for this declaration's generic parameters.
  pub owner: String,
  /// Variants, in declaration order.
  pub variants: Vec<VariantSig>,
  /// Lowering problems, in source order.
  pub issues: Vec<TypeIssue>,
}

/// A lowered `type` alias declaration (target expanded).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct AliasTarget {
  /// The alias name (empty for a non-alias item).
  pub name: String,
  /// Generic parameter names, in order.
  pub generic_params: Vec<String>,
  /// The owner key for this declaration's generic parameters.
  pub owner: String,
  /// The expanded target type.
  pub ty: Option<Type>,
  /// Lowering problems, in source order.
  pub issues: Vec<TypeIssue>,
}

/// The owner key generic parameters declared by `item_name` in `module`
/// carry.
#[must_use]
pub fn owner_key(module: &str, item_name: &str) -> String {
  format!("{module}#{item_name}")
}

/// The generic-parameter map for a declaration with `owner`.
fn generic_map(owner: &str, names: &[String]) -> BTreeMap<String, Type> {
  names
    .iter()
    .enumerate()
    .map(|(index, name)| {
      (
        name.clone(),
        Type::param(
          owner.to_owned(),
          u32::try_from(index).unwrap_or(u32::MAX),
          name.clone(),
        ),
      )
    })
    .collect()
}

/// Lowers the signature of the `fn` item `item` in `file`.
///
/// Position-free: reading it never touches a source map, so a body edit
/// leaves it untouched (see the module docs).
#[allow(
  clippy::too_many_lines,
  reason = "signature lowering: receiver analysis, the parameter loop (with `self`), and the return type"
)]
#[salsa::tracked(returns(clone))]
pub fn item_signature(
  db: &dyn Db,
  package: Package,
  file: SourceFile,
  item: ItemId,
) -> FnSignature {
  let tree = togi_hir::module_item_tree(db, file);
  let Some(Item::Function(fn_item)) = item.get(&tree) else {
    return FnSignature::default();
  };
  let fn_item = fn_item.clone();
  let path = file.path(db).to_owned();
  let receiver = fn_item.receiver.clone();
  let display_name = receiver.as_ref().map_or_else(
    || fn_item.name.clone(),
    |receiver| format!("{}::{}", receiver.base_name(), fn_item.name),
  );
  let owner = owner_key(&path, &display_name);
  let mut issues = Vec::new();
  let (type_generic_params, type_owner, receiver_decl) = receiver.as_ref().map_or_else(
    || (Vec::new(), String::new(), None),
    |receiver| {
      receiver_info(
        db,
        package,
        file,
        &tree,
        receiver,
        &fn_item.name,
        &mut issues,
      )
    },
  );
  let has_self = receiver.is_some()
    && fn_item
      .params
      .first()
      .is_some_and(|param| param.name == "self");
  let mut generics = generic_map(&type_owner, &type_generic_params);
  generics.extend(generic_map(&owner, &fn_item.generic_params));
  let mut ctx = LowerCtx::new(db, package, file, &tree, generics);
  let mut params = Vec::new();
  for (index, param) in fn_item.params.iter().enumerate() {
    let at_param = IssueAt::Param(u16::try_from(index).unwrap_or(u16::MAX));
    if receiver.is_some() && index > 0 && param.name == "self" {
      issues.push(TypeIssue::new(
        INVALID_METHOD_RECEIVER_CODE,
        "`self` must be the first parameter of a method".to_owned(),
        at_param,
      ));
    }
    let mut ty = param.ty.map(|id| ctx.lower(&tree, file, id, true));
    if has_self && index == 0 {
      // `self` needs no annotation: unannotated, its type is the
      // receiver type; annotated, it must name the receiver type
      // (its arguments may be the method's own generics, as in
      // `fn Pair::swap<T>(self: Pair<T>)`).
      let pattern = self_pattern(
        db,
        &mut ctx,
        &tree,
        file,
        receiver.as_ref(),
        &type_generic_params,
      );
      match (&ty, &pattern) {
        (Some(annotated), Some(expected)) => {
          if let (Some(found_decl), Some(expected_decl)) =
            (annotated.nominal_decl(), expected.nominal_decl())
            && found_decl != expected_decl
          {
            issues.push(TypeIssue::new(
              INVALID_METHOD_RECEIVER_CODE,
              format!(
                "the `self` type `{annotated}` does not match the receiver type `{expected}`"
              ),
              at_param,
            ));
          }
        },
        (None, Some(pattern)) => ty = Some(pattern.clone()),
        _ => {},
      }
    }
    if ty.is_none() && param.name != "self" {
      let message = param.pattern_text.as_ref().map_or_else(
        || {
          format!(
            "parameter `{}` needs a type annotation (write `{}: <type>`)",
            param.name, param.name
          )
        },
        |pattern| {
          format!(
            "parameter pattern `{pattern}` needs a type annotation (write `{pattern}: <type>`)"
          )
        },
      );
      issues.push(TypeIssue::new(MISSING_ANNOTATION_CODE, message, at_param));
    }
    params.push(ParamSig {
      name: param.name.clone(),
      ty,
      mutable: param.mutable,
      pattern_text: param.pattern_text.clone(),
    });
  }
  let return_type = fn_item
    .return_type
    .map(|id| ctx.lower(&tree, file, id, false));
  let effects = fn_item
    .effects
    .as_ref()
    .map(|terms| ctx.lower_effect_row(&tree, file, terms));
  issues.extend(ctx.issues.iter().cloned());
  if fn_item.exported && return_type.is_none() {
    issues.push(TypeIssue::new(
      MISSING_RETURN_TYPE_CODE,
      format!(
        "exported function `{display_name}` needs a return type (write `-> <type>` after the parameters)"
      ),
      IssueAt::Item,
    ));
  }
  dedup_issues(&mut issues);
  FnSignature {
    name: fn_item.name.clone(),
    exported: fn_item.exported,
    receiver_type_name: receiver.as_ref().map(|receiver| {
      receiver_decl
        .as_ref()
        .map_or_else(|| receiver.base_name().to_owned(), |decl| decl.name.clone())
    }),
    has_self,
    type_generic_params,
    type_owner,
    generic_params: fn_item.generic_params,
    owner,
    params,
    return_type,
    effects,
    issues,
  }
}

/// Built-in type names never declared by a togi module: naming one as
/// a method receiver is the invalid-receiver error, not an unresolved
/// name.
fn is_builtin_type_name(name: &str) -> bool {
  matches!(
    name,
    "Number"
      | "Int"
      | "BigInt"
      | "Bool"
      | "String"
      | "Never"
      | "Unknown"
      | "Array"
      | "JsArray"
      | "Map"
      | "JsMap"
      | "Set"
      | "Promise"
      | "Option"
      | "Result"
      | "Jsx"
  )
}

/// Analyzes a method receiver: the receiver type must name a
/// `struct`/`enum` declared in this module (ADR-0021; methods live
/// with their type, ADR-0005). Returns the type's generic parameter
/// names and owner key (in scope for the declaration) and its
/// declaration key, recording any invalid-receiver issue.
#[allow(
  clippy::type_complexity,
  reason = "the receiver's generic names, owner and declaration key travel together"
)]
fn receiver_info(
  db: &dyn Db,
  package: Package,
  file: SourceFile,
  tree: &ModuleItemTree,
  receiver: &togi_hir::MethodReceiver,
  method_name: &str,
  issues: &mut Vec<TypeIssue>,
) -> (Vec<String>, String, Option<DeclKey>) {
  let base = receiver.base_name();
  let origin = resolve_type_path(db, package, tree, file, &receiver.names);
  match origin {
    Some(origin) if origin.file != file => {
      issues.push(TypeIssue::new(
        INVALID_METHOD_RECEIVER_CODE,
        format!(
          "method `{method_name}` for type `{base}` must be declared in the module that \
           declares `{base}` (`{}`)",
          origin.file.path(db),
        ),
        IssueAt::Receiver,
      ));
      (Vec::new(), String::new(), None)
    },
    Some(origin) if origin.kind == DeclKind::Alias => {
      issues.push(TypeIssue::new(
        INVALID_METHOD_RECEIVER_CODE,
        format!("methods attach only to `struct`/`enum` types, not to the type alias `{base}`"),
        IssueAt::Receiver,
      ));
      (Vec::new(), String::new(), None)
    },
    Some(origin) => {
      let decl = decl_key_of(db, origin);
      let (names, owner) = match origin.kind {
        DeclKind::Struct => {
          let fields = struct_fields(db, package, file, origin.item);
          (fields.generic_params, fields.owner)
        },
        DeclKind::Enum => {
          let variants = enum_variants(db, package, file, origin.item);
          (variants.generic_params, variants.owner)
        },
        DeclKind::Alias | DeclKind::Effect | DeclKind::EffectAlias => (Vec::new(), String::new()),
      };
      (names, owner, Some(decl))
    },
    None if is_builtin_type_name(base) => {
      issues.push(TypeIssue::new(
        INVALID_METHOD_RECEIVER_CODE,
        format!("methods attach only to `struct`/`enum` types, not to `{base}`"),
        IssueAt::Receiver,
      ));
      (Vec::new(), String::new(), None)
    },
    None => (Vec::new(), String::new(), None),
  }
}

/// The receiver type pattern of a method: the written receiver type
/// lowered in the method's generic scope, padded with the receiver
/// type's own parameters when written without arguments
/// (`fn Pair::swap(self)`, or `fn Pair<T>::swap(self)`).
fn self_pattern(
  db: &dyn Db,
  ctx: &mut LowerCtx<'_>,
  tree: &ModuleItemTree,
  file: SourceFile,
  receiver: Option<&togi_hir::MethodReceiver>,
  type_generic_params: &[String],
) -> Option<Type> {
  let receiver = receiver?;
  let lowered = ctx.lower(tree, file, receiver.ty, false);
  let TypeData::Nominal { decl, name, args } = lowered.data().clone() else {
    return Some(lowered);
  };
  if args.len() >= type_generic_params.len() {
    return Some(lowered);
  }
  let mut padded = args;
  for (index, param_name) in type_generic_params.iter().enumerate().skip(padded.len()) {
    let fallback = ctx.generics().get(param_name).cloned().unwrap_or_else(|| {
      Type::param(
        owner_key(file.path(db), &name),
        u32::try_from(index).unwrap_or(u32::MAX),
        param_name.clone(),
      )
    });
    padded.push(fallback);
  }
  Some(Type::new(TypeData::Nominal {
    decl,
    name,
    args: padded,
  }))
}

/// Lowers the fields of the `struct` item `item` in `file`.
#[salsa::tracked(returns(clone))]
pub fn struct_fields(
  db: &dyn Db,
  package: Package,
  file: SourceFile,
  item: ItemId,
) -> StructFields {
  let tree = togi_hir::module_item_tree(db, file);
  let Some(Item::Struct(struct_item)) = item.get(&tree) else {
    return StructFields::default();
  };
  let struct_item = struct_item.clone();
  lower_decl_fields(db, package, file, &tree, &struct_item)
}

/// Lowers the variants of the `enum` item `item` in `file`.
#[salsa::tracked(returns(clone))]
pub fn enum_variants(
  db: &dyn Db,
  package: Package,
  file: SourceFile,
  item: ItemId,
) -> EnumVariants {
  let tree = togi_hir::module_item_tree(db, file);
  let Some(Item::Enum(enum_item)) = item.get(&tree) else {
    return EnumVariants::default();
  };
  let enum_item = enum_item.clone();
  let path = file.path(db).to_owned();
  let owner = owner_key(&path, &enum_item.name);
  let mut ctx = LowerCtx::new(
    db,
    package,
    file,
    &tree,
    generic_map(&owner, &enum_item.generic_params),
  );
  let mut variants = Vec::new();
  for variant in &enum_item.variants {
    let mut fields = Vec::new();
    for field in &variant.fields {
      fields.push(FieldSig {
        name: field.name.clone(),
        ty: ctx.lower(&tree, file, field.ty, false),
      });
    }
    variants.push(VariantSig {
      name: variant.name.clone(),
      fields,
    });
  }
  let mut issues = ctx.issues.clone();
  dedup_issues(&mut issues);
  EnumVariants {
    name: enum_item.name.clone(),
    tag: enum_item.tag.clone(),
    generic_params: enum_item.generic_params,
    owner,
    variants,
    issues,
  }
}

/// Lowers (expands) the `type` alias `item` in `file`.
#[salsa::tracked(returns(clone))]
pub fn type_alias_target(
  db: &dyn Db,
  package: Package,
  file: SourceFile,
  item: ItemId,
) -> AliasTarget {
  let tree = togi_hir::module_item_tree(db, file);
  let Some(Item::TypeAlias(alias_item)) = item.get(&tree) else {
    return AliasTarget::default();
  };
  let alias_item = alias_item.clone();
  let path = file.path(db).to_owned();
  let owner = owner_key(&path, &alias_item.name);
  let mut ctx = LowerCtx::new(
    db,
    package,
    file,
    &tree,
    generic_map(&owner, &alias_item.generic_params),
  );
  // The alias itself is on the visited stack, so `type A = A` (and
  // longer cycles back to it) is caught here.
  ctx
    .visited
    .push(DeclKey::new(path, alias_item.name.clone()));
  let ty = ctx.lower(&tree, file, alias_item.ty, false);
  let mut issues = ctx.issues.clone();
  dedup_issues(&mut issues);
  AliasTarget {
    name: alias_item.name.clone(),
    generic_params: alias_item.generic_params,
    owner,
    ty: Some(ty),
    issues,
  }
}

/// One lowered effect operation.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct OperationSig {
  /// The operation name.
  pub name: String,
  /// Whether declared `ctl`.
  pub ctl: bool,
  /// Parameter types, in order (an unannotated parameter is `Unknown`).
  pub params: Vec<Type>,
  /// The return type (`()` when omitted).
  pub ret: Type,
}

/// A lowered `effect` declaration.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct EffectDecl {
  /// The effect name (empty for a non-effect item).
  pub name: String,
  /// The declaration key of the effect.
  pub decl: DeclKey,
  /// Generic parameter names, in order.
  pub generic_params: Vec<String>,
  /// The owner key for this declaration's generic parameters.
  pub owner: String,
  /// Operations, in declaration order.
  pub operations: Vec<OperationSig>,
  /// Lowering problems, in source order.
  pub issues: Vec<TypeIssue>,
}

/// Lowers the `effect` item `item` in `file`: its operations' types
/// with the effect's generic parameters rigid.
#[salsa::tracked(returns(clone))]
pub fn effect_decl(db: &dyn Db, package: Package, file: SourceFile, item: ItemId) -> EffectDecl {
  let tree = togi_hir::module_item_tree(db, file);
  let Some(Item::Effect(effect_item)) = item.get(&tree) else {
    return EffectDecl {
      name: String::new(),
      decl: DeclKey::core(""),
      generic_params: Vec::new(),
      owner: String::new(),
      operations: Vec::new(),
      issues: Vec::new(),
    };
  };
  let effect_item = effect_item.clone();
  let path = file.path(db).to_owned();
  let owner = owner_key(&path, &effect_item.name);
  let mut ctx = LowerCtx::new(
    db,
    package,
    file,
    &tree,
    generic_map(&owner, &effect_item.generic_params),
  );
  let mut operations = Vec::new();
  for operation in &effect_item.operations {
    let params = operation
      .params
      .iter()
      .map(|param| {
        param
          .ty
          .map_or_else(Type::unknown, |ty| ctx.lower(&tree, file, ty, true))
      })
      .collect();
    let ret = operation
      .return_type
      .map_or_else(Type::unit, |ty| ctx.lower(&tree, file, ty, false));
    operations.push(OperationSig {
      name: operation.name.clone(),
      ctl: operation.ctl,
      params,
      ret,
    });
  }
  let mut issues = ctx.issues;
  dedup_issues(&mut issues);
  EffectDecl {
    name: effect_item.name.clone(),
    decl: DeclKey::new(path, effect_item.name.clone()),
    generic_params: effect_item.generic_params,
    owner,
    operations,
    issues,
  }
}

/// Whether the effect declaration `decl` declares at least one `ctl`
/// operation (ADR-0016): codegen emits functions whose row contains
/// such an effect as generators.
#[must_use]
pub fn effect_has_ctl(db: &dyn Db, package: Package, decl: &DeclKey) -> bool {
  let Some(file) = togi_db::package_file(db, package, decl.module.clone()) else {
    return false;
  };
  let tree = togi_hir::module_item_tree(db, file);
  tree.items.iter().any(|item| {
    matches!(item, Item::Effect(effect) if effect.name == decl.name) && {
      let decl = effect_decl(db, package, file, item.id());
      decl.operations.iter().any(|operation| operation.ctl)
    }
  })
}

/// Resolves the effect declaration `name` used in `file` (a local or
/// imported effect) to its origin, if it is one.
#[must_use]
pub fn resolve_effect_origin(
  db: &dyn Db,
  package: Package,
  tree: &ModuleItemTree,
  file: SourceFile,
  name: &str,
) -> Option<DeclOrigin> {
  let origin = resolve_type_path(db, package, tree, file, &[name.to_owned()])?;
  (origin.kind == DeclKind::Effect).then_some(origin)
}

/// Drops exact duplicate issues (a cycle can be reported through two
/// expansion paths); order is otherwise discovery order, and the
/// rangeful queries sort by CST range anyway.
fn dedup_issues(issues: &mut Vec<TypeIssue>) {
  let mut seen = BTreeSet::new();
  issues.retain(|issue| seen.insert((issue.code.clone(), issue.message.clone())));
}

fn lower_decl_fields(
  db: &dyn Db,
  package: Package,
  file: SourceFile,
  tree: &ModuleItemTree,
  struct_item: &StructItem,
) -> StructFields {
  let path = file.path(db).to_owned();
  let owner = owner_key(&path, &struct_item.name);
  let mut ctx = LowerCtx::new(
    db,
    package,
    file,
    tree,
    generic_map(&owner, &struct_item.generic_params),
  );
  let fields = struct_item
    .fields
    .iter()
    .map(|field| FieldSig {
      name: field.name.clone(),
      ty: ctx.lower(tree, file, field.ty, false),
    })
    .collect();
  let mut issues = ctx.issues;
  dedup_issues(&mut issues);
  StructFields {
    name: struct_item.name.clone(),
    generic_params: struct_item.generic_params.clone(),
    owner,
    fields,
    issues,
  }
}

/// What kind of type declaration an origin lookup found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeclKind {
  /// A `struct`.
  Struct,
  /// An `enum`.
  Enum,
  /// A `type` alias.
  Alias,
  /// An `effect` declaration.
  Effect,
  /// An effect alias (`effect App = …`).
  EffectAlias,
}

/// A type declaration traced to its origin: declaring file, item and kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeclOrigin {
  /// The declaring module.
  pub file: SourceFile,
  /// The declaration item in that module.
  pub item: ItemId,
  /// What kind of declaration it is.
  pub kind: DeclKind,
}

/// The declaration key of an origin (declaring path + declared name).
#[must_use]
pub fn decl_key_of(db: &dyn Db, origin: DeclOrigin) -> DeclKey {
  let tree = togi_hir::module_item_tree(db, origin.file);
  let name = match origin.item.get(&tree) {
    Some(Item::Struct(item)) => item.name.clone(),
    Some(Item::Enum(item)) => item.name.clone(),
    Some(Item::TypeAlias(item)) => item.name.clone(),
    Some(Item::Effect(item)) => item.name.clone(),
    Some(Item::EffectAlias(item)) => item.name.clone(),
    _ => String::new(),
  };
  DeclKey::new(origin.file.path(db).to_owned(), name)
}

/// Finds the type declaration named `name` in `file`'s own item tree.
#[must_use]
pub fn local_decl(tree: &ModuleItemTree, file: SourceFile, name: &str) -> Option<DeclOrigin> {
  for item in &tree.items {
    let origin = match item {
      Item::Struct(item) if item.name == name => Some(DeclOrigin {
        file,
        item: item.id,
        kind: DeclKind::Struct,
      }),
      Item::Enum(item) if item.name == name => Some(DeclOrigin {
        file,
        item: item.id,
        kind: DeclKind::Enum,
      }),
      Item::TypeAlias(item) if item.name == name => Some(DeclOrigin {
        file,
        item: item.id,
        kind: DeclKind::Alias,
      }),
      Item::Effect(item) if item.name == name => Some(DeclOrigin {
        file,
        item: item.id,
        kind: DeclKind::Effect,
      }),
      Item::EffectAlias(item) if item.name == name => Some(DeclOrigin {
        file,
        item: item.id,
        kind: DeclKind::EffectAlias,
      }),
      _ => None,
    };
    if origin.is_some() {
      return origin;
    }
  }
  None
}

/// The module a relative togi `specifier` written in `from_path` names.
#[must_use]
pub fn target_module(
  db: &dyn Db,
  package: Package,
  from_path: &str,
  specifier: &str,
) -> Option<SourceFile> {
  let rel = togi_hir::resolve_togi_specifier(from_path, specifier)?;
  togi_db::package_file(db, package, rel)
}

/// The origin declaration of a name `module` exports as `exported`,
/// traced through local exports, re-exports and `export *` chains.
/// Mirrors name resolution's trace (position-free trees only).
#[must_use]
pub fn export_origin(
  db: &dyn Db,
  package: Package,
  module: SourceFile,
  exported: &str,
  visited: &mut BTreeSet<(String, String)>,
) -> Option<(SourceFile, String)> {
  let path = module.path(db).to_owned();
  if !visited.insert((path.clone(), exported.to_owned())) {
    return Some((module, exported.to_owned()));
  }
  let tree = togi_hir::module_item_tree(db, module);
  for item in &tree.items {
    match item {
      Item::Function(item) if item.exported && !item.is_method() && item.name == exported => {
        return Some((module, exported.to_owned()));
      },
      Item::Struct(item) if item.exported && item.name == exported => {
        return Some((module, exported.to_owned()));
      },
      Item::Enum(item) if item.exported && item.name == exported => {
        return Some((module, exported.to_owned()));
      },
      Item::TypeAlias(item) if item.exported && item.name == exported => {
        return Some((module, exported.to_owned()));
      },
      Item::Effect(item)
        if item.exported
          && (item.name == exported || item.operations.iter().any(|op| op.name == exported)) =>
      {
        return Some((module, exported.to_owned()));
      },
      Item::EffectAlias(item) if item.exported && item.name == exported => {
        return Some((module, exported.to_owned()));
      },
      Item::ExportDefault(_) if exported == "default" => {
        return Some((module, exported.to_owned()));
      },
      Item::ExportAll(item) if item.name.as_deref() == Some(exported) => {
        return Some((module, exported.to_owned()));
      },
      Item::ExportNamed(item) =>
        for specifier in &item.specifiers {
          if specifier.exported() != exported {
            continue;
          }
          return match &item.source {
            None =>
              if let Some((import_item, binding)) = import_binding(&tree, &specifier.name) {
                if binding.kind == ImportBindingKind::Namespace {
                  Some((module, specifier.name.clone()))
                } else {
                  target_module(db, package, &path, import_item.source.as_deref()?)
                    .and_then(|target| {
                      export_origin(db, package, target, &binding.imported, visited)
                    })
                    .or_else(|| Some((module, specifier.name.clone())))
                }
              } else {
                Some((module, specifier.name.clone()))
              },
            Some(source) => target_module(db, package, &path, source)
              .and_then(|target| export_origin(db, package, target, &specifier.name, visited))
              .or_else(|| Some((module, exported.to_owned()))),
          };
        },
      _ => {},
    }
  }
  for item in &tree.items {
    if let Item::ExportAll(item) = item
      && item.name.is_none()
      && let Some(source) = &item.source
      && let Some(target) = target_module(db, package, &path, source)
      && togi_hir::module_exports(db, package, target).exports(exported)
      && let Some(origin) = export_origin(db, package, target, exported, visited)
    {
      return Some(origin);
    }
  }
  None
}

/// The module a namespace export `exported` of `module` stands for.
#[must_use]
pub fn namespace_export_target(
  db: &dyn Db,
  package: Package,
  module: SourceFile,
  exported: &str,
  visited: &mut BTreeSet<(String, String)>,
) -> Option<SourceFile> {
  let path = module.path(db).to_owned();
  if !visited.insert((path.clone(), exported.to_owned())) {
    return None;
  }
  let tree = togi_hir::module_item_tree(db, module);
  for item in &tree.items {
    match item {
      Item::ExportAll(item) if item.name.as_deref() == Some(exported) => {
        return item
          .source
          .as_deref()
          .and_then(|source| target_module(db, package, &path, source));
      },
      Item::ExportNamed(item) =>
        for specifier in &item.specifiers {
          if specifier.exported() != exported {
            continue;
          }
          return match &item.source {
            None => {
              let (import_item, binding) = import_binding(&tree, &specifier.name)?;
              let source = import_item.source.as_deref()?;
              let target = target_module(db, package, &path, source)?;
              if binding.kind == ImportBindingKind::Namespace {
                Some(target)
              } else {
                namespace_export_target(db, package, target, &binding.imported, visited)
              }
            },
            Some(source) => {
              let target = target_module(db, package, &path, source)?;
              namespace_export_target(db, package, target, &specifier.name, visited)
            },
          };
        },
      _ => {},
    }
  }
  for item in &tree.items {
    if let Item::ExportAll(item) = item
      && item.name.is_none()
      && let Some(source) = &item.source
      && let Some(target) = target_module(db, package, &path, source)
      && togi_hir::module_exports(db, package, target).exports(exported)
      && let Some(found) = namespace_export_target(db, package, target, exported, visited)
    {
      return Some(found);
    }
  }
  None
}

/// The import binding introducing local name `local`, with its item.
fn import_binding<'a>(
  tree: &'a ModuleItemTree,
  local: &str,
) -> Option<(&'a togi_hir::ImportItem, &'a togi_hir::ImportBinding)> {
  for item in &tree.items {
    if let Item::Import(item) = item
      && let Some(binding) = item.bindings.iter().find(|binding| binding.local == local)
    {
      return Some((item, binding));
    }
  }
  None
}

/// Resolves what `module` exports as `exported` to a type declaration,
/// traced to its origin.
#[must_use]
pub fn resolve_exported_decl(
  db: &dyn Db,
  package: Package,
  module: SourceFile,
  exported: &str,
) -> Option<DeclOrigin> {
  let (origin_file, origin_name) =
    export_origin(db, package, module, exported, &mut BTreeSet::new())?;
  let tree = togi_hir::module_item_tree(db, origin_file);
  local_decl(&tree, origin_file, &origin_name)
}

/// The module namespace import `local` in `tree` (in `file`) stands for.
#[must_use]
pub fn namespace_module(
  db: &dyn Db,
  package: Package,
  tree: &ModuleItemTree,
  file: SourceFile,
  local: &str,
) -> Option<SourceFile> {
  let (import_item, binding) = import_binding(tree, local)?;
  let path = file.path(db);
  let target = target_module(db, package, path, import_item.source.as_deref()?)?;
  if binding.kind == ImportBindingKind::Namespace {
    Some(target)
  } else {
    namespace_export_target(db, package, target, &binding.imported, &mut BTreeSet::new())
  }
}

/// Resolves a type name path (`["Shape"]`, `["shapes", "Shape"]`) used
/// in `file` to its declaration origin, if it is a togi declaration.
#[must_use]
pub fn resolve_type_path(
  db: &dyn Db,
  package: Package,
  tree: &ModuleItemTree,
  file: SourceFile,
  segments: &[String],
) -> Option<DeclOrigin> {
  match segments {
    [name] => {
      if let Some(origin) = local_decl(tree, file, name) {
        return Some(origin);
      }
      let (import_item, binding) = import_binding(tree, name)?;
      if binding.kind == ImportBindingKind::Namespace {
        return None;
      }
      let target = target_module(db, package, file.path(db), import_item.source.as_deref()?)?;
      resolve_exported_decl(db, package, target, &binding.imported)
    },
    [first, second, ..] => {
      let module = namespace_module(db, package, tree, file, first)?;
      resolve_exported_decl(db, package, module, second)
    },
    _ => None,
  }
}

/// Lowers HIR types in one module's context. Generic parameters are the
/// `generics` map (name → rigid [`TypeData::Param`]); expanding an
/// alias swaps in the alias's own map with the call's arguments
/// substituted.
pub struct LowerCtx<'a> {
  db: &'a dyn Db,
  package: Package,
  /// The module whose tree `lower` is reading by default.
  file: SourceFile,
  generics: BTreeMap<String, Type>,
  /// Problems found (cycles), in discovery order.
  pub issues: Vec<TypeIssue>,
  /// Where cycle issues are attributed (the item, or a body annotation).
  root_at: IssueAt,
  visited: Vec<DeclKey>,
  depth: usize,
}

impl<'a> LowerCtx<'a> {
  /// A lowering context for `file` (whose tree is `tree`) with the given
  /// generic-parameter map; issues are attributed to the item.
  #[must_use]
  pub fn new(
    db: &'a dyn Db,
    package: Package,
    file: SourceFile,
    _tree: &ModuleItemTree,
    generics: BTreeMap<String, Type>,
  ) -> Self {
    Self {
      db,
      package,
      file,
      generics,
      issues: Vec::new(),
      root_at: IssueAt::Item,
      visited: Vec::new(),
      depth: 0,
    }
  }

  /// A lowering context for annotations inside a body; issues are
  /// attributed to the body type at `root`.
  #[must_use]
  pub fn for_body(
    db: &'a dyn Db,
    package: Package,
    file: SourceFile,
    generics: BTreeMap<String, Type>,
    root_at: IssueAt,
  ) -> Self {
    Self {
      db,
      package,
      file,
      generics,
      issues: Vec::new(),
      root_at,
      visited: Vec::new(),
      depth: 0,
    }
  }

  /// The generic-parameter map this context lowers with.
  #[must_use]
  pub const fn generics(&self) -> &BTreeMap<String, Type> {
    &self.generics
  }

  /// Lowers the HIR type `id` of `tree` (which belongs to `file`).
  ///
  /// `top_param` is true only for a function parameter's own annotation:
  /// a record there is open, every nested record closed.
  pub fn lower(
    &mut self,
    tree: &ModuleItemTree,
    file: SourceFile,
    id: TypeId,
    top_param: bool,
  ) -> Type {
    if self.depth > 64 {
      return Type::unknown();
    }
    self.depth += 1;
    let result = self.lower_inner(tree, file, id, top_param);
    self.depth -= 1;
    result
  }

  fn lower_inner(
    &mut self,
    tree: &ModuleItemTree,
    file: SourceFile,
    id: TypeId,
    top_param: bool,
  ) -> Type {
    let Some(hir) = tree.types.get(id.index()) else {
      return Type::unknown();
    };
    match hir.clone() {
      HirType::Reference { names, args } => self.lower_reference(tree, file, &names, &args),
      HirType::Tuple(elems) => {
        let lowered: Vec<Type> = elems
          .iter()
          .map(|elem| self.lower(tree, file, *elem, false))
          .collect();
        Type::tuple(lowered)
      },
      HirType::Record(fields) => {
        let lowered = fields
          .iter()
          .map(|field: &TypeField| {
            (
              field.name.clone().unwrap_or_default(),
              self.lower(tree, file, field.ty, false),
            )
          })
          .collect();
        Type::new(TypeData::Record {
          fields: lowered,
          tail: if top_param {
            RowTail::Open
          } else {
            RowTail::Closed
          },
        })
      },
      HirType::Literal(text) => Type::new(TypeData::Literal(text)),
      HirType::Function {
        params,
        ret,
        effects,
      } => {
        let lowered_params: Vec<Type> = params
          .iter()
          .map(|param| self.lower(tree, file, *param, false))
          .collect();
        let lowered_ret = ret.map_or_else(Type::unit, |ret| self.lower(tree, file, ret, false));
        let row = self.lower_effect_row(tree, file, &effects);
        Type::function_with_effects(lowered_params, lowered_ret, row)
      },
      HirType::Union(members) => {
        let lowered: Vec<Type> = members
          .iter()
          .map(|member| self.lower(tree, file, *member, false))
          .collect();
        Type::new(TypeData::Union(lowered))
      },
      HirType::Refined(inner) => self.lower(tree, file, inner, top_param),
      HirType::Unsupported { .. } => Type::unknown(),
    }
  }

  fn lower_reference(
    &mut self,
    tree: &ModuleItemTree,
    file: SourceFile,
    names: &[String],
    args: &[TypeId],
  ) -> Type {
    // A generic parameter of the owning item shadows every other name.
    if names.len() == 1
      && let Some(ty) = self.generics.get(&names[0])
    {
      return ty.clone();
    }
    let lowered_args: Vec<Type> = args
      .iter()
      .map(|arg| self.lower(tree, file, *arg, false))
      .collect();
    if let Some(origin) = resolve_type_path(self.db, self.package, tree, file, names) {
      return match origin.kind {
        DeclKind::Struct | DeclKind::Enum =>
          Type::nominal(decl_key_of(self.db, origin), lowered_args),
        DeclKind::Alias => self.expand_alias(origin, &lowered_args),
        // An effect name in type position is not a type (resolution
        // keeps it in the type namespace for rows); the interim hole.
        DeclKind::Effect | DeclKind::EffectAlias => Type::extern_(),
      };
    }
    if names.len() != 1 {
      // A dotted name that is no togi declaration (`THREE.Mesh`) is a
      // JavaScript-side type: `Extern` for now.
      return Type::extern_();
    }
    let arg = |index: usize| {
      lowered_args
        .get(index)
        .cloned()
        .unwrap_or_else(Type::unknown)
    };
    match names[0].as_str() {
      "Number" => Type::number(),
      "Int" => Type::int(),
      "BigInt" => Type::big_int(),
      "Bool" => Type::bool_(),
      "String" => Type::string(),
      "Never" => Type::never(),
      "Unknown" => Type::unknown(),
      "Array" | "JsArray" => Type::array(arg(0)),
      "Map" | "JsMap" => Type::map(arg(0), arg(1)),
      "Set" => Type::set(arg(0)),
      "Promise" => Type::promise(arg(0)),
      "Option" => Type::option(arg(0)),
      "Result" => Type::result(arg(0), arg(1)),
      "Jsx" => Type::jsx(),
      // Any other built-in name without a togi meaning yet.
      _ => Type::extern_(),
    }
  }

  /// Lowers an effect row as written (`with …` terms, in `tree`'s
  /// arena): aliases expand where used, a lowercase term is the rigid
  /// effect parameter of that name in the current generic map (or an
  /// undeclared one, which resolution already reported), and the
  /// natives `Async`/`Js` are always in scope.
  pub fn lower_effect_row(
    &mut self,
    tree: &ModuleItemTree,
    file: SourceFile,
    terms: &[togi_hir::EffectTermHir],
  ) -> EffectRow {
    let mut row = EffectRow::empty();
    for term in terms {
      let lowered = self.lower_effect_term(tree, file, term);
      for app in lowered.effects {
        if !row.effects.contains(&app) {
          row.effects.push(app);
        }
      }
      for var in lowered.vars {
        if !row.vars.contains(&var) {
          row.vars.push(var);
        }
      }
    }
    row
  }

  fn lower_effect_term(
    &mut self,
    tree: &ModuleItemTree,
    file: SourceFile,
    term: &togi_hir::EffectTermHir,
  ) -> EffectRow {
    let name = term.name.as_str();
    if name
      .chars()
      .next()
      .is_some_and(|first| first.is_lowercase() || first == '_')
    {
      let var = match self.generics.get(name).map(|ty| ty.data().clone()) {
        Some(TypeData::Param { owner, index, .. }) => EffectVar::Param {
          owner,
          index,
          name: name.to_owned(),
        },
        _ => EffectVar::Param {
          owner: owner_key(file.path(self.db), ""),
          index: 0,
          name: name.to_owned(),
        },
      };
      return EffectRow {
        effects: Vec::new(),
        vars: vec![var],
      };
    }
    let args: Vec<Type> = term
      .args
      .iter()
      .map(|arg| self.lower(tree, file, *arg, false))
      .collect();
    let args_ref = &args;
    let app = |decl: DeclKey, display: String| EffectRow {
      effects: vec![EffectApp {
        decl,
        name: display,
        args: args_ref.clone(),
      }],
      vars: Vec::new(),
    };
    match resolve_type_path(self.db, self.package, tree, file, &[name.to_owned()]) {
      Some(origin) if origin.kind == DeclKind::EffectAlias =>
        self.expand_effect_alias(origin, &args),
      Some(origin) => {
        let decl = decl_key_of(self.db, origin);
        let display = decl.name.clone();
        app(decl, display)
      },
      None if name == "Async" || name == "Js" => app(DeclKey::core(name), name.to_owned()),
      None => app(
        DeclKey::new(file.path(self.db).to_owned(), name),
        name.to_owned(),
      ),
    }
  }

  /// Expands an effect alias (`effect App = Async + Log`) at a use
  /// site, substituting the alias's generic parameters.
  fn expand_effect_alias(&mut self, origin: DeclOrigin, args: &[Type]) -> EffectRow {
    let key = decl_key_of(self.db, origin);
    if self.visited.contains(&key) {
      self.issues.push(TypeIssue::new(
        CYCLIC_ALIAS_CODE,
        format!("cyclic effect alias `{}`", key.name),
        self.root_at,
      ));
      return EffectRow::empty();
    }
    let tree = togi_hir::module_item_tree(self.db, origin.file);
    let Some(Item::EffectAlias(alias_item)) = origin.item.get(&tree) else {
      return EffectRow::empty();
    };
    let alias_item = alias_item.clone();
    let mut generics: BTreeMap<String, Type> = BTreeMap::new();
    for (index, name) in alias_item.generic_params.iter().enumerate() {
      generics.insert(
        name.clone(),
        args.get(index).cloned().unwrap_or_else(Type::unknown),
      );
    }
    let saved = std::mem::replace(&mut self.generics, generics);
    let saved_file = self.file;
    self.file = origin.file;
    self.visited.push(key);
    let lowered = self.lower_effect_row(&tree, origin.file, &alias_item.effects);
    self.visited.pop();
    self.file = saved_file;
    self.generics = saved;
    lowered
  }

  fn expand_alias(&mut self, origin: DeclOrigin, args: &[Type]) -> Type {
    let key = decl_key_of(self.db, origin);
    if self.visited.contains(&key) {
      self.issues.push(TypeIssue::new(
        CYCLIC_ALIAS_CODE,
        format!("cyclic type alias `{}`", key.name),
        self.root_at,
      ));
      return Type::unknown();
    }
    let tree = togi_hir::module_item_tree(self.db, origin.file);
    let Some(Item::TypeAlias(alias_item)) = origin.item.get(&tree) else {
      return Type::unknown();
    };
    let alias_item: &TypeAliasItem = alias_item;
    let mut generics: BTreeMap<String, Type> = BTreeMap::new();
    for (index, name) in alias_item.generic_params.iter().enumerate() {
      generics.insert(
        name.clone(),
        args.get(index).cloned().unwrap_or_else(Type::unknown),
      );
    }
    let saved = std::mem::replace(&mut self.generics, generics);
    let saved_file = self.file;
    self.file = origin.file;
    self.visited.push(key);
    let lowered = self.lower(&tree, origin.file, alias_item.ty, false);
    self.visited.pop();
    self.file = saved_file;
    self.generics = saved;
    lowered
  }
}

/// The `fn` item's generic map for annotations inside its body: written
/// generic names map to rigid parameters owned by the item signature.
///
/// For a method, the receiver type's parameters are in scope too
/// (owned by the type declaration); a method generic of the same
/// name shadows the type's.
#[must_use]
pub fn body_generics(signature: &FnSignature) -> BTreeMap<String, Type> {
  let mut generics = generic_map(&signature.type_owner, &signature.type_generic_params);
  generics.extend(generic_map(&signature.owner, &signature.generic_params));
  generics
}

/// One method declared on a nominal type, with its lowered signature.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct MethodDecl {
  /// The module declaring the type (and the method).
  pub file: SourceFile,
  /// The method item in that module.
  pub item: ItemId,
  /// The method's lowered signature.
  pub signature: FnSignature,
  /// Whether a caller in another module may use it (the method is
  /// exported, or its type is).
  pub exported: bool,
}

/// Every method declared on the type `origin` names, in declaration
/// order. Methods live in the module that declares the type, so the
/// scan is over that module's tree.
#[must_use]
pub fn methods_of_decl(db: &dyn Db, package: Package, origin: DeclOrigin) -> Vec<MethodDecl> {
  let tree = togi_hir::module_item_tree(db, origin.file);
  let declared = decl_key_of(db, origin).name;
  let mut out = Vec::new();
  for item in &tree.items {
    let Item::Function(fn_item) = item else {
      continue;
    };
    let Some(receiver) = &fn_item.receiver else {
      continue;
    };
    if receiver.base_name() != declared {
      continue;
    }
    // The receiver must name this very declaration in its module.
    if local_decl(&tree, origin.file, &declared).is_none_or(|local| local.item != origin.item) {
      continue;
    }
    out.push(MethodDecl {
      file: origin.file,
      item: fn_item.id,
      signature: item_signature(db, package, origin.file, fn_item.id),
      exported: fn_item.is_exported_value(&tree),
    });
  }
  out
}

/// The methods of `origin` usable from `from_file`: every method from
/// the same module, and exported ones (or methods of an exported
/// type) from elsewhere.
#[must_use]
pub fn visible_methods_of_decl(
  db: &dyn Db,
  package: Package,
  origin: DeclOrigin,
  from_file: SourceFile,
) -> Vec<MethodDecl> {
  methods_of_decl(db, package, origin)
    .into_iter()
    .filter(|method| method.file == from_file || method.exported)
    .collect()
}

/// The declaring item of a struct/enum by local name in `file` (through
/// imports and namespaces): the origin a constructor in `file` refers
/// to. `segments` is the type path (`["Shape"]`, `["shapes", "Shape"]`).
#[must_use]
pub fn resolve_decl_for_path(
  db: &dyn Db,
  package: Package,
  file: SourceFile,
  segments: &[String],
) -> Option<DeclOrigin> {
  let tree = togi_hir::module_item_tree(db, file);
  resolve_type_path(db, package, &tree, file, segments)
}
