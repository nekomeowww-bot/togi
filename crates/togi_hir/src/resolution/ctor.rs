use super::{
  BTreeMap,
  BTreeSet,
  BindingKind,
  ConstructorKind,
  ConstructorTarget,
  Db,
  EnumItem,
  ExportedDecl,
  ImportBindingKind,
  Item,
  ModuleItemTree,
  Package,
  SourceFile,
  StructItem,
  exported_decl,
  module_item_tree,
  target_module,
};

/// An enum declaration's constructor data, independent of the owning
/// tree's type arena (field types never matter to resolution).
#[derive(Debug, Clone)]
pub(super) struct EnumDecl {
  /// The declaration this enum was traced to — `module path` + declared
  /// name — so the same enum reached under two local names (a direct
  /// import and a barrel alias) is one enum for bare-variant purposes.
  pub(super) origin: (String, String),
  /// The name this enum is usable under in the importing module.
  pub(super) name: String,
  /// The discriminant key (ADR-0020).
  pub(super) tag: String,
  /// Variants in declaration order: name and declared field names.
  pub(super) variants: Vec<(String, Vec<Option<String>>)>,
}

impl EnumDecl {
  pub(super) fn from_item(item: &EnumItem, local_name: &str) -> Self {
    Self {
      origin: (String::new(), item.name.clone()),
      name: local_name.to_owned(),
      tag: item.tag.clone(),
      variants: item
        .variants
        .iter()
        .map(|variant| {
          (
            variant.name.clone(),
            variant
              .fields
              .iter()
              .map(|field| field.name.clone())
              .collect(),
          )
        })
        .collect(),
    }
  }

  pub(super) fn target(&self, variant: &str) -> Option<ConstructorTarget> {
    self
      .variants
      .iter()
      .find(|(name, _)| name == variant)
      .map(|(name, fields)| ConstructorTarget {
        kind: ConstructorKind::Variant,
        enum_name: self.name.clone(),
        name: name.clone(),
        tag: self.tag.clone(),
        fields: fields.clone(),
        invariants: Vec::new(),
      })
  }
}

/// The constructor target of a struct declaration.
pub(super) fn struct_target(item: &StructItem) -> ConstructorTarget {
  ConstructorTarget {
    kind: ConstructorKind::Struct,
    enum_name: String::new(),
    name: item.name.clone(),
    tag: String::new(),
    fields: item.fields.iter().map(|field| field.name.clone()).collect(),
    invariants: item.invariants.clone(),
  }
}

/// The built-in `Option`/`Result` variants (ADR-0015).
pub(super) fn builtin_variant(name: &str) -> Option<ConstructorTarget> {
  let (kind, fields) = match name {
    "Some" => (ConstructorKind::Some, vec![Some("value".to_owned())]),
    "None" => (ConstructorKind::None, Vec::new()),
    "Ok" => (ConstructorKind::Ok, vec![Some("value".to_owned())]),
    "Err" => (ConstructorKind::Err, vec![Some("error".to_owned())]),
    _ => return None,
  };
  Some(ConstructorTarget {
    kind,
    enum_name: String::new(),
    name: name.to_owned(),
    tag: String::new(),
    fields,
    invariants: Vec::new(),
  })
}

/// The constructors in scope for one module: its own declarations, the
/// declarations its imports bring in (traced to their origins), and its
/// namespace imports. Built from position-free item trees only.
#[derive(Default)]
pub(super) struct CtorEnv {
  /// Local struct declarations, by name.
  pub(super) local_structs: BTreeMap<String, ConstructorTarget>,
  /// Local enum declarations, in source order.
  pub(super) local_enums: Vec<EnumDecl>,
  /// Imported structs, by local name.
  pub(super) imported_structs: BTreeMap<String, ConstructorTarget>,
  /// Imported enums, in import order (each under its local name).
  pub(super) imported_enums: Vec<EnumDecl>,
  /// Namespace imports (direct or through a re-exported namespace), by
  /// local name: the module whose exports they stand for.
  pub(super) namespaces: BTreeMap<String, SourceFile>,
  /// Locals of imports that failed to link (missing extension, unresolved
  /// module, or missing export): they resolve as unknown values, so no
  /// follow-on diagnostic is reported for them — nor, while any import
  /// failed, for `PascalCase` names that may be variants of an imported
  /// enum whose module never linked (ADR-0031 cascade suppression).
  pub(super) failed_import_locals: BTreeSet<String>,
}

impl CtorEnv {
  pub(super) fn struct_in_scope(&self, name: &str) -> Option<ConstructorTarget> {
    self
      .local_structs
      .get(name)
      .or_else(|| self.imported_structs.get(name))
      .cloned()
  }

  /// Every constructor a bare `name` could denote, in scope order:
  /// local enums, imported enums, then built-in `Option`/`Result`.
  pub(super) fn variant_candidates(&self, name: &str) -> Vec<ConstructorTarget> {
    let mut out = Vec::new();
    let mut seen: BTreeSet<(String, String)> = BTreeSet::new();
    for decl in self.local_enums.iter().chain(&self.imported_enums) {
      // The same origin enum under two local names is one candidate.
      if !seen.insert((decl.origin.0.clone(), decl.origin.1.clone())) {
        continue;
      }
      if let Some(target) = decl.target(name) {
        out.push(target);
      }
    }
    if let Some(target) = builtin_variant(name) {
      out.push(target);
    }
    out
  }

  /// Every bare variant name usable in this module, plus the qualified
  /// numeric constants: the candidates an unknown-variant suggestion is
  /// drawn from.
  pub(super) fn variant_names(&self) -> BTreeSet<String> {
    let mut names: BTreeSet<String> = [
      "Some",
      "None",
      "Ok",
      "Err",
      "Number::NaN",
      "Number::Infinity",
    ]
    .iter()
    .map(|name| (*name).to_owned())
    .collect();
    for decl in self.local_enums.iter().chain(&self.imported_enums) {
      for (variant, _) in &decl.variants {
        names.insert(variant.clone());
      }
    }
    names
  }

  /// Resolves `Type::Item` against the enums in scope (built-in
  /// `Option`/`Result` first, as before) and then the imported/local
  /// enums usable under `ty`.
  pub(super) fn qualified_variant(&self, ty: &str, item: &str) -> Option<ConstructorTarget> {
    match ty {
      "Option" => {
        return builtin_variant(item)
          .filter(|target| matches!(target.kind, ConstructorKind::Some | ConstructorKind::None));
      },
      "Result" => {
        return builtin_variant(item)
          .filter(|target| matches!(target.kind, ConstructorKind::Ok | ConstructorKind::Err));
      },
      _ => {},
    }
    for decl in self.local_enums.iter().chain(&self.imported_enums) {
      if decl.name == ty
        && let Some(target) = decl.target(item)
      {
        return Some(target);
      }
    }
    None
  }
}

/// Whether `target` is a variant whose single field has no name: it is
/// stored under `value` (ADR-0021), not under `'0'`.
pub(super) fn single_unnamed_variant(target: &ConstructorTarget) -> bool {
  target.kind == ConstructorKind::Variant && target.fields.len() == 1 && target.fields[0].is_none()
}

/// The runtime key of a constructor field at `index`: `None` when the
/// field is the value itself (`Some(x)`, a newtype struct), the declared
/// name when written, `value` for the unnamed single field of a variant,
/// the index as a string for a bare field type, and `fallback` when no
/// declared field matched.
pub(super) fn field_runtime_key(
  target: &ConstructorTarget,
  index: Option<usize>,
  fallback: &str,
) -> Option<String> {
  if target.kind == ConstructorKind::Some {
    return None;
  }
  match index {
    Some(index) => {
      if target.kind == ConstructorKind::Struct
        && target.fields.len() == 1
        && target.fields[0].is_none()
      {
        return None;
      }
      if single_unnamed_variant(target) {
        return Some("value".to_owned());
      }
      Some(
        target
          .fields
          .get(index)
          .cloned()
          .flatten()
          .unwrap_or_else(|| index.to_string()),
      )
    },
    None => Some(if fallback.is_empty() {
      if single_unnamed_variant(target) {
        "value".to_owned()
      } else {
        "0".to_owned()
      }
    } else {
      fallback.to_owned()
    }),
  }
}

/// What `module` declares as `imported` (a struct or enum declaration),
/// whether or not it exports it: the lenient fallback for a failed import
/// (a missing export names a declaration the target has but does not
/// export), so its variants still resolve and only the link diagnostic
/// stands.
pub(super) fn lenient_declared_decl(
  db: &dyn Db,
  module: SourceFile,
  imported: &str,
  local_name: &str,
) -> Option<ExportedDecl> {
  let tree = module_item_tree(db, module);
  for item in &tree.items {
    match item {
      Item::Struct(item) if item.name == imported => {
        return Some(ExportedDecl::Struct(struct_target(item)));
      },
      Item::Enum(item) if item.name == imported => {
        let mut decl = EnumDecl::from_item(item, local_name);
        decl.origin = (module.path(db).to_owned(), imported.to_owned());
        return Some(ExportedDecl::Enum(decl));
      },
      _ => {},
    }
  }
  None
}

/// Whether a relative specifier carries no file extension (ADR-0031
/// requires one).
pub(super) fn missing_extension_specifier(source: &str) -> bool {
  (source.starts_with("./") || source.starts_with("../"))
    && std::path::Path::new(source).extension().is_none()
}

/// Builds the constructor environment of one module: its local
/// declarations, plus what each import brings in (traced through
/// re-exports to its origin declaration), and the binding kind each
/// import local carries in the module scope.
pub(super) fn ctor_env(
  db: &dyn Db,
  package: Package,
  from_path: &str,
  tree: &ModuleItemTree,
) -> (CtorEnv, BTreeMap<String, BindingKind>) {
  let mut env = CtorEnv::default();
  let mut import_kinds: BTreeMap<String, BindingKind> = BTreeMap::new();
  for module_item in &tree.items {
    match module_item {
      Item::Struct(module_item) => {
        env
          .local_structs
          .insert(module_item.name.clone(), struct_target(module_item));
      },
      Item::Enum(module_item) => {
        let mut decl = EnumDecl::from_item(module_item, &module_item.name);
        decl.origin = (from_path.to_owned(), module_item.name.clone());
        env.local_enums.push(decl);
      },
      Item::Import(module_item) => {
        // A failed link (missing extension, unresolved module, missing
        // export) makes the import's locals resolve as unknown, so uses
        // of them — and of the variants of an imported enum — produce no
        // follow-on diagnostics (ADR-0031). Where the target file can
        // still be found (an extensionless specifier naming an existing
        // `.tg`/`.tgx` file, or a declaration the target does not
        // export), its constructors are brought in leniently instead.
        let source = module_item.source.as_deref();
        let missing_extension = source.is_some_and(missing_extension_specifier);
        let target = source.and_then(|source| {
          target_module(db, package, from_path, source).or_else(|| {
            if missing_extension {
              ["tg", "tgx"]
                .iter()
                .find_map(|ext| target_module(db, package, from_path, &format!("{source}.{ext}")))
            } else {
              None
            }
          })
        });
        let togi_relative_unresolved = source.is_some_and(|source| {
          crate::resolve_togi_specifier(from_path, source).is_some() && target.is_none()
        });
        for binding in &module_item.bindings {
          let exported = target.is_some_and(|module| {
            binding.kind == ImportBindingKind::Namespace
              || crate::lowering::module_exports(db, package, module).exports(&binding.imported)
          });
          if missing_extension || togi_relative_unresolved || (target.is_some() && !exported) {
            env.failed_import_locals.insert(binding.local.clone());
          }
          let decl = match (target, binding.kind) {
            (Some(module), ImportBindingKind::Namespace) => Some(ExportedDecl::Namespace(module)),
            (Some(module), ImportBindingKind::Named) =>
              exported_decl(db, package, module, &binding.imported, &binding.local)
                .or_else(|| lenient_declared_decl(db, module, &binding.imported, &binding.local)),
            (Some(module), ImportBindingKind::Default) =>
              exported_decl(db, package, module, "default", &binding.local),
            _ => None,
          };
          let kind = match decl {
            Some(ExportedDecl::Struct(target)) => {
              env.imported_structs.insert(binding.local.clone(), target);
              BindingKind::ImportStruct
            },
            Some(ExportedDecl::Enum(decl)) => {
              env.imported_enums.push(decl);
              BindingKind::ImportEnum
            },
            Some(ExportedDecl::Namespace(module)) => {
              env.namespaces.insert(binding.local.clone(), module);
              BindingKind::ImportNamespace
            },
            None => BindingKind::Value,
          };
          import_kinds.insert(binding.local.clone(), kind);
        }
      },
      _ => {},
    }
  }
  (env, import_kinds)
}
