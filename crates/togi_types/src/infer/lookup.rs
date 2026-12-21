use super::{
  BTreeMap,
  BTreeSet,
  Checker,
  EffectRow,
  Expr,
  ExprId,
  HirTypeId,
  IssueAt,
  Item,
  ItemId,
  LowerCtx,
  ModuleItemTree,
  OperationTarget,
  Pattern,
  SourceFile,
  Statement,
  Type,
  body_generics,
  call_graph_sccs,
  contains_unknown,
  fn_effect_row,
  fn_return_type,
  infer_body,
  item_signature,
  pattern_names,
};

impl Checker<'_> {
  pub(super) fn lookup(&mut self, name: &str) -> Option<Type> {
    for scope in self.scopes.iter().rev() {
      if let Some(ty) = scope.get(name) {
        return Some(ty.clone());
      }
    }
    if let Some(ty) = self.module_lets.get(name) {
      return Some(ty.clone());
    }
    // A top-level `let` (annotation cached) or function of this module.
    if let Some(ty) = self.module_binding(name) {
      self.module_lets.insert(name.to_owned(), ty.clone());
      return Some(ty);
    }
    // An import.
    if let Some(ty) = self.import_binding_type(name) {
      self.module_lets.insert(name.to_owned(), ty.clone());
      return Some(ty);
    }
    if togi_hir::JS_GLOBALS.contains(&name) {
      return Some(Type::extern_());
    }
    None
  }

  pub(super) fn module_binding(&mut self, name: &str) -> Option<Type> {
    for item in self.tree.items.clone() {
      match &item {
        Item::Function(fn_item) if fn_item.name == name && !fn_item.is_method() => {
          return Some(self.module_fn_type(fn_item.id));
        },
        Item::TopLevel(top) => {
          if let Some(ty) = self.top_level_let_annotation(top.id, name) {
            return Some(ty);
          }
          // Only probe this item's inferred binding type when it
          // actually binds `name`: probing every top-level item would
          // create query dependencies the call-graph SCC cannot see
          // (and could cycle through `fn_return_type`).
          let top_body = togi_hir::function_body(self.db, self.file, top.id);
          let binds_name = top_body.statements.iter().any(|statement| {
            matches!(statement, Statement::Let { pattern, .. }
              if pattern_names(&top_body, *pattern).iter().any(|bound| bound == name))
          });
          if !binds_name {
            continue;
          }
          // An unannotated top-level `let` from an earlier item (or any
          // top-level `let` seen from a function body): reuse that
          // item's inferred binding type when it is fully determined.
          // Top-level-to-top-level lookups only go backwards in source
          // order, so this chain cannot cycle.
          if self.allows_top_infer(top.id)
            && !self.in_same_cyclic_scc(top.id)
            && let Some(bound) = infer_body(self.db, self.package, self.file, top.id)
              .bindings
              .iter()
              .find(|binding| binding.name == name)
              .map(|binding| binding.ty.clone())
            && !contains_unknown(&bound)
            && !bound.is_extern()
          {
            return Some(bound);
          }
        },
        _ => {},
      }
    }
    None
  }

  /// Whether inferring the top-level item `target` from this body is
  /// acyclic: function/export-default bodies may read any top-level
  /// `let`; a top-level body may read only earlier ones (sequential
  /// top-level scope).
  pub(super) fn allows_top_infer(&self, target: ItemId) -> bool {
    match self.tree.items.get(self.item_id.index()) {
      Some(Item::Function(_) | Item::ExportDefault(_)) => true,
      Some(Item::TopLevel(_)) => target.index() < self.item_id.index(),
      _ => false,
    }
  }

  /// The annotation of a top-level `let name: T = …` item, if written.
  pub(super) fn top_level_let_annotation(&self, item: ItemId, name: &str) -> Option<Type> {
    let body = togi_hir::function_body(self.db, self.file, item);
    for statement in &body.statements {
      if let Statement::Let {
        pattern,
        ty: Some(ty),
        ..
      } = statement
        && let Some(Pattern::Identifier { name: bound, .. } | Pattern::Bind { name: bound, .. }) =
          body.patterns.get(pattern.index())
        && bound == name
      {
        let shim = ModuleItemTree {
          items: self.tree.items.clone(),
          types: body.types.clone(),
        };
        let mut ctx2 = LowerCtx::for_body(
          self.db,
          self.package,
          self.file,
          BTreeMap::new(),
          IssueAt::Item,
        );
        return Some(ctx2.lower(&shim, self.file, *ty, false));
      }
    }
    None
  }

  /// The call-graph components of this module, fetched lazily (see
  /// [`call_graph_sccs`]).
  pub(super) fn scc_map(&mut self) -> &BTreeMap<u32, (u32, bool)> {
    self.sccs.get_or_insert_with(|| {
      call_graph_sccs(self.db, self.package, self.file)
        .into_iter()
        .map(|(index, component, cyclic)| (index, (component, cyclic)))
        .collect()
    })
  }

  /// Whether `other` shares a cyclic call-graph component with the item
  /// being checked. Such pairs must never be inferred through each
  /// other (the return type cannot be discovered mutually), which is
  /// what keeps salsa query cycles impossible here.
  pub(super) fn in_same_cyclic_scc(&mut self, other: ItemId) -> bool {
    let mine = u32::try_from(self.item_id.index()).unwrap_or(u32::MAX);
    let theirs = u32::try_from(other.index()).unwrap_or(u32::MAX);
    let map = self.scc_map();
    match (map.get(&mine), map.get(&theirs)) {
      (Some((component, cyclic)), Some((other_component, _))) =>
        component == other_component && *cyclic,
      _ => false,
    }
  }

  /// Instantiates a signature into a function type: parameters and the
  /// given return type share one fresh variable per generic parameter.
  /// `given_args` (a turbofish) pins the generic parameters directly;
  /// a parameter without an annotation gets a fresh variable.
  pub(super) fn instantiate_signature(
    &mut self,
    sig: &crate::signatures::FnSignature,
    ret_override: Option<&Type>,
    row_override: Option<&EffectRow>,
    given_args: Option<&[Type]>,
  ) -> Type {
    let sig = sig.clone();
    self.instantiate_row_vars.clear();
    let mut map: BTreeMap<(String, u32), Type> = BTreeMap::new();
    if let Some(given) = given_args {
      for (index, ty) in given.iter().enumerate() {
        map.insert(
          (sig.owner.clone(), u32::try_from(index).unwrap_or(u32::MAX)),
          ty.clone(),
        );
      }
    }
    let owner = sig.owner.clone();
    let mut params: Vec<Type> = Vec::new();
    for param in &sig.params {
      let ty = match &param.ty {
        Some(ty) => self.instantiate_with(&mut map, &owner, ty),
        None => self.fresh(),
      };
      params.push(ty);
    }
    let ret = match ret_override.or(sig.return_type.as_ref()) {
      Some(ty) => {
        let ty = ty.clone();
        self.instantiate_with(&mut map, &owner, &ty)
      },
      None => self.fresh(),
    };
    let owners = vec![owner.clone()];
    let row = row_override
      .or(sig.effects.as_ref())
      .map_or_else(EffectRow::empty, |declared| {
        self.instantiate_effect_row(declared, &owners, &map)
      });
    Type::function_with_effects(params, ret, row)
  }

  /// The row a same-module callee `item` should be checked against:
  /// an SCC-compute override, else its declared row, else (when the
  /// caller is not the callee itself) its inferred row from
  /// [`fn_effect_row`].
  pub(super) fn callee_row(
    &self,
    sig: &crate::signatures::FnSignature,
    item: ItemId,
  ) -> Option<EffectRow> {
    if let Some(row) = &sig.effects {
      return Some(row.clone());
    }
    if let Some(override_row) = self
      .scc_overrides
      .as_ref()
      .and_then(|overrides| overrides.get(&item).cloned())
    {
      return Some(override_row);
    }
    if item == self.item_id {
      // A self-call: the body's own performed row already counts
      // every direct effect; the recursive call adds nothing new.
      return None;
    }
    Some(fn_effect_row(self.db, self.package, self.file, item))
  }

  /// The type of a same-module function used as a value: its annotated
  /// signature, or — when the return type is unannotated and the
  /// function is not in a recursive cycle — the inferred return type
  /// from [`fn_return_type`]. An inferred return with undetermined
  /// parts (`Unknown` after pruning) falls back to a fresh variable,
  /// as before SCC propagation existed.
  pub(super) fn module_fn_type(&mut self, item: ItemId) -> Type {
    let sig = item_signature(self.db, self.package, self.file, item);
    let row = self.callee_row(&sig, item);
    if sig.return_type.is_some() || self.in_same_cyclic_scc(item) {
      return self.instantiate_signature(&sig, None, row.as_ref(), None);
    }
    match fn_return_type(self.db, self.package, self.file, item) {
      Some(ret) if !contains_unknown(&ret) =>
        self.instantiate_signature(&sig, Some(&ret), row.as_ref(), None),
      _ => self.instantiate_signature(&sig, None, row.as_ref(), None),
    }
  }

  pub(super) fn signature_function_type(
    &mut self,
    sig: &crate::signatures::FnSignature,
    row_override: Option<&EffectRow>,
  ) -> Type {
    self.instantiate_signature(sig, None, row_override, None)
  }

  /// The signature of the imported function `name` refers to (traced
  /// to its origin declaration), with its origin item.
  pub(super) fn imported_signature(
    &self,
    name: &str,
  ) -> Option<(crate::signatures::FnSignature, Option<(SourceFile, ItemId)>)> {
    for item in &self.tree.items {
      if let Item::Import(import) = item
        && let Some(binding) = import.bindings.iter().find(|binding| binding.local == name)
      {
        let source = import.source.as_deref()?;
        let target =
          crate::signatures::target_module(self.db, self.package, self.file.path(self.db), source)?;
        if binding.kind == togi_hir::ImportBindingKind::Namespace {
          return None;
        }
        let (origin_file, origin_name) = crate::signatures::export_origin(
          self.db,
          self.package,
          target,
          &binding.imported,
          &mut BTreeSet::new(),
        )?;
        let origin_tree = togi_hir::module_item_tree(self.db, origin_file);
        for origin_item in &origin_tree.items {
          if let Item::Function(fn_item) = origin_item
            && fn_item.name == origin_name
            && !fn_item.is_method()
          {
            return Some((
              item_signature(self.db, self.package, origin_file, fn_item.id),
              Some((origin_file, fn_item.id)),
            ));
          }
        }
        return None;
      }
    }
    None
  }

  /// The row an imported callee performs: its declared row, else its
  /// inferred row from its origin module.
  pub(super) fn imported_row(
    &self,
    sig: &crate::signatures::FnSignature,
    origin: Option<(SourceFile, ItemId)>,
  ) -> Option<EffectRow> {
    if let Some(row) = &sig.effects {
      return Some(row.clone());
    }
    origin.map(|(file, item)| fn_effect_row(self.db, self.package, file, item))
  }

  /// The function type of an imported effect operation `name`, if the
  /// import names one (`import { log } from …`).
  pub(super) fn imported_operation_type(&mut self, name: &str) -> Option<Type> {
    for item in &self.tree.items {
      let Item::Import(import) = item else {
        continue;
      };
      let Some(binding) = import.bindings.iter().find(|binding| binding.local == name) else {
        continue;
      };
      if binding.kind != togi_hir::ImportBindingKind::Named {
        return None;
      }
      let source = import.source.as_deref()?;
      let target =
        crate::signatures::target_module(self.db, self.package, self.file.path(self.db), source)?;
      let (origin_file, origin_name) = crate::signatures::export_origin(
        self.db,
        self.package,
        target,
        &binding.imported,
        &mut BTreeSet::new(),
      )?;
      let origin_tree = togi_hir::module_item_tree(self.db, origin_file);
      for origin_item in &origin_tree.items {
        if let Item::Effect(effect_item) = origin_item
          && effect_item
            .operations
            .iter()
            .any(|operation| operation.name == origin_name)
        {
          let target = OperationTarget {
            effect: effect_item.name.clone(),
            operation: origin_name.clone(),
            module: origin_file.path(self.db).to_owned(),
            item: u32::try_from(effect_item.id.index()).unwrap_or(u32::MAX),
            exported: true,
            ctl: effect_item
              .operations
              .iter()
              .find(|operation| operation.name == origin_name)
              .is_some_and(|operation| operation.ctl),
          };
          return self.operation_type(&target);
        }
      }
      return None;
    }
    None
  }

  pub(super) fn import_binding_type(&mut self, name: &str) -> Option<Type> {
    if let Some((sig, origin)) = self.imported_signature(name) {
      let row = self.imported_row(&sig, origin);
      return Some(self.signature_function_type(&sig, row.as_ref()));
    }
    if let Some(ty) = self.imported_operation_type(name) {
      return Some(ty);
    }
    // An import that names no origin function (a value, a namespace, a
    // JavaScript module) is the interim `Extern`.
    for item in &self.tree.items {
      if let Item::Import(import) = item
        && import.bindings.iter().any(|binding| binding.local == name)
      {
        return Some(Type::extern_());
      }
    }
    None
  }

  /// Whether a module-level `let`/`fn` item of this module binds
  /// `name`, shadowing any import of the same name. This is a
  /// syntactic scan (no type inference), mirroring the bindings
  /// [`lookup`](Self::lookup) prefers over imports.
  fn module_level_binds(&self, name: &str) -> bool {
    for item in &self.tree.items {
      match &item {
        Item::Function(fn_item) if !fn_item.is_method() && fn_item.name == name => {
          return true;
        },
        Item::TopLevel(top) => {
          let body = togi_hir::function_body(self.db, self.file, top.id);
          let binds = body.statements.iter().any(|statement| {
            matches!(statement, Statement::Let { pattern, .. }
              if pattern_names(&body, *pattern).iter().any(|bound| bound == name))
          });
          if binds {
            return true;
          }
        },
        _ => {},
      }
    }
    false
  }

  /// Whether the `Extern` callee at `callee` is an imported function
  /// known pure (ADR-0016 sources 2+3): annotated
  /// `/* @__NO_SIDE_EFFECTS__ */` in the dependency, or listed in a
  /// `togi.pureFunctions` config. A local scope binding or a
  /// module-level `let`/`fn` shadowing the import name disqualifies
  /// it; a namespace import counts only its direct member
  /// (`dep.fn()`).
  pub(super) fn extern_callee_is_pure(&mut self, callee: ExprId) -> bool {
    let segments = self.path_segments(callee);
    let Some(head) = segments.first() else {
      return false;
    };
    if self.scopes.iter().any(|scope| scope.contains_key(head)) {
      return false;
    }
    if self.module_level_binds(head) {
      return false;
    }
    for item in self.tree.items.clone() {
      let Item::Import(import) = &item else {
        continue;
      };
      let Some(source) = import.source.as_deref() else {
        continue;
      };
      let Some(binding) = import
        .bindings
        .iter()
        .find(|binding| &binding.local == head)
      else {
        continue;
      };
      let imported = if binding.kind == togi_hir::ImportBindingKind::Namespace {
        if segments.len() != 2 {
          return false;
        }
        segments[1].clone()
      } else {
        if segments.len() != 1 {
          return false;
        }
        binding.imported.clone()
      };
      if crate::pkg_interface::split_bare(source).is_some() {
        return crate::pkg_interface::bare_pkg_fn_is_pure(self.db, self.package, source, &imported);
      }
      let file_abs = std::path::Path::new(self.package.root(self.db)).join(self.file.path(self.db));
      let from_dir = file_abs.parent().map_or_else(
        || std::path::Path::new(".").to_path_buf(),
        std::path::Path::to_path_buf,
      );
      return crate::pkg_interface::relative_fn_is_pure(&from_dir, source, &imported);
    }
    false
  }

  /// Whether the declared return of the `arg_index`-th (or named
  /// `arg_name`) parameter of the genuine extern callee at `callee`
  /// accepts a `Promise`, read from the imported function's `.d.ts`
  /// declaration (ADR-0016): `Some(true)`/`Some(false)` on positive
  /// evidence, `None` when the callee is no import of this module
  /// (a JavaScript global, a member chain on a computed receiver,
  /// a shadowed name) or the declaration shape is undecidable.
  pub(super) fn extern_param_accepts_promise(
    &mut self,
    callee: ExprId,
    arg_name: Option<&str>,
    arg_index: usize,
  ) -> Option<bool> {
    let segments = self.path_segments(callee);
    let head = segments.first()?;
    if self.scopes.iter().any(|scope| scope.contains_key(head)) || self.module_level_binds(head) {
      return None;
    }
    for item in &self.tree.items {
      let Item::Import(import) = item else {
        continue;
      };
      let Some(binding) = import
        .bindings
        .iter()
        .find(|binding| &binding.local == head)
      else {
        continue;
      };
      let source = import.source.as_deref()?;
      let imported = if binding.kind == togi_hir::ImportBindingKind::Namespace {
        if segments.len() != 2 {
          return None;
        }
        segments[1].clone()
      } else {
        if segments.len() != 1 {
          return None;
        }
        binding.imported.clone()
      };
      return crate::pkg_interface::dts_param_accepts_promise(
        self.db,
        self.package,
        self.file.path(self.db),
        source,
        &imported,
        arg_name,
        arg_index,
      );
    }
    None
  }

  pub(super) fn body_type(&mut self, id: HirTypeId, top_param: bool, at: IssueAt) -> Type {
    let shim = ModuleItemTree {
      items: self.tree.items.clone(),
      types: self.body.types.clone(),
    };
    let generics = body_generics(&self.signature);
    let mut ctx = LowerCtx::for_body(self.db, self.package, self.file, generics, at);
    let lowered = ctx.lower(&shim, self.file, id, top_param);
    ctx.issues.iter().for_each(|issue| {
      if !self.issues.contains(issue) {
        self.issues.push(issue.clone());
      }
    });
    lowered
  }

  /// The path segments of a name/path/member expression (`a.b.c`,
  /// `a::B::C` — both flatten the same way here).
  pub(super) fn path_segments(&mut self, id: ExprId) -> Vec<String> {
    let mut depth = 0;
    self.path_segments_inner(id, &mut depth)
  }

  pub(super) fn path_segments_inner(&mut self, id: ExprId, depth: &mut usize) -> Vec<String> {
    if *depth > 64 {
      return Vec::new();
    }
    *depth += 1;
    let Some(expr) = self.body.exprs.get(id.index()).cloned() else {
      return Vec::new();
    };
    match &expr {
      Expr::Name(name) => vec![name.clone()],
      Expr::Path(segments) => segments.clone(),
      Expr::Member { object, name } => {
        let mut segments = self.path_segments_inner(*object, depth);
        segments.push(name.clone());
        segments
      },
      _ => Vec::new(),
    }
  }
}
