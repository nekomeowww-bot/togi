use super::{
  AliasTarget,
  Db,
  DeclKey,
  EnumVariants,
  FieldSig,
  Item,
  ItemId,
  LowerCtx,
  Package,
  SourceFile,
  StructFields,
  Type,
  VariantSig,
  dedup_issues,
  generic_map,
  lower_decl_fields,
  owner_key,
  togi_hir,
};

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

/// The signature of a `#[derive(Default)]` function (ADR-0009):
/// `fn() -> Type`, pure.
#[must_use]
pub fn derived_default_type(nominal: Type) -> Type {
  Type::function(Vec::new(), nominal)
}

/// The signature of a `#[derive(Hash)]` function (ADR-0009):
/// `fn(Type) -> Int`, pure.
#[must_use]
pub fn derived_hash_type(nominal: Type) -> Type {
  Type::function(vec![nominal], Type::int())
}
