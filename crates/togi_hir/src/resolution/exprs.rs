use super::{
  AMBIGUOUS_OPERATION_CODE,
  BTreeSet,
  Binding,
  BindingKind,
  ConstructorTarget,
  Diagnostic,
  ExportedDecl,
  Expr,
  ExprId,
  Fix,
  FixSafety,
  NeverKind,
  ResolvedExpr,
  Resolver,
  SourceFile,
  TextEdit,
  TextRange,
  UNKNOWN_VARIANT_CODE,
  did_you_mean,
  effect_origin_decl,
  export_origin,
  exported_decl,
  find_derived_target,
  find_method_target,
  import_binding,
  index_of_expr,
  is_js_global,
  is_pascal_case,
  target_module,
  unknown_message,
};

impl Resolver<'_> {
  /// Reports a `PascalCase` pattern name that is no variant or constant in
  /// scope (`togi/unknown-variant`, ADR-0008): such a name never becomes a
  /// binding, so a misspelled variant cannot silently catch every value.
  /// When a close variant or constant is in scope the diagnostic suggests
  /// it and the fix writes it in place.
  pub(super) fn unknown_variant(&mut self, name: &str, range: TextRange) {
    // A failed import's enum variants are unknowable here: the link
    // diagnostic already stands (ADR-0031 cascade suppression).
    if !self.env.failed_import_locals.is_empty() && is_pascal_case(name) {
      return;
    }
    let suggestion = did_you_mean(name, &self.env.variant_names());
    let mut diagnostic = Diagnostic::new(
      UNKNOWN_VARIANT_CODE,
      unknown_message("variant", name, suggestion.clone()),
      range,
    );
    if let Some(suggestion) = suggestion {
      diagnostic = diagnostic.with_fix(Fix {
        safety: FixSafety::Suggestion,
        message: format!("write `{suggestion}`"),
        edits: vec![TextEdit {
          range,
          replacement: suggestion,
        }],
      });
    }
    self.diagnostics.push(diagnostic);
  }
}

impl Resolver<'_> {
  /// Classifies a bare effect-operation name (see the call site in
  /// `classify_name`), returning whether it classified one.
  pub(super) fn classify_operation_name(&mut self, id: ExprId, name: &str) -> bool {
    let op_candidates = self.effects.candidates(name);
    if op_candidates.is_empty() {
      return false;
    }
    // A `std` prelude operation (say `Console::log`) never makes a
    // bare call ambiguous against an operation of a declared effect
    // (say a local `Log::log`): the declared effect wins unqualified,
    // and the prelude one stays reachable qualified (`Console::log`).
    let op_candidates: Vec<_> = if op_candidates.iter().any(|entry| !entry.prelude) {
      op_candidates
        .into_iter()
        .filter(|entry| !entry.prelude)
        .collect()
    } else {
      op_candidates
    };
    let entry = op_candidates[0].clone();
    if let Some((_, ctl)) = entry.operations.iter().find(|(op, _)| op == name) {
      let ctl = *ctl;
      self.record_expr(
        id,
        ResolvedExpr::Operation(entry.target(name, ctl, self.db)),
      );
    }
    if op_candidates.len() > 1 {
      let listing = op_candidates
        .iter()
        .map(|candidate| format!("{}::{name}", candidate.local_name))
        .collect::<Vec<_>>()
        .join(", ");
      let range = self.expr_range(id);
      let qualified = format!("{}::{name}", entry.local_name);
      self.diagnostics.push(
        Diagnostic::new(
          AMBIGUOUS_OPERATION_CODE,
          format!(
            "ambiguous operation `{name}`: it belongs to several effects in scope ({listing}); qualify it"
          ),
          range,
        )
        .with_fix(Fix {
          safety: FixSafety::Suggestion,
          message: format!("qualify the operation as `{qualified}`"),
          edits: vec![TextEdit {
            range,
            replacement: qualified,
          }],
        }),
      );
    }
    true
  }
}

impl Resolver<'_> {
  /// Classifies a bare name: a lexical or module value binding wins
  /// (shadowing), then an imported/local struct, then a unique bare
  /// variant, then a JavaScript global; anything else is unresolved.
  pub(super) fn classify_name(&mut self, id: ExprId, name: &str) {
    if name.is_empty() {
      return;
    }
    if self.lookup_lexical(name).is_some() {
      return;
    }
    // An import naming an operation directly (`import { log } …`):
    // classified like a bare operation of a local effect.
    if let Some((_, entry, operation, ctl)) = self
      .effects
      .imported_operations
      .iter()
      .find(|(local, _, _, _)| local == name)
    {
      let (entry, operation, ctl) = (entry.clone(), operation.clone(), *ctl);
      self.record_expr(
        id,
        ResolvedExpr::Operation(entry.target(&operation, ctl, self.db)),
      );
      return;
    }
    match self.scopes.first().and_then(|scope| scope.get(name)) {
      Some(Binding {
        kind: BindingKind::Value | BindingKind::ImportNamespace,
        ..
      }) => return,
      Some(Binding {
        kind: BindingKind::ImportStruct,
        ..
      }) => {
        if let Some(target) = self.env.imported_structs.get(name).cloned() {
          self.record_expr(id, ResolvedExpr::Constructor(target));
        }
        return;
      },
      Some(Binding {
        kind: BindingKind::ImportEnum,
        ..
      }) => {
        // An enum name alone is not a value (its variants are).
        if !is_js_global(name) {
          let range = self.expr_range(id);
          self.unresolved_name(name, range);
        }
        return;
      },
      None => {},
    }
    if let Some(target) = self.env.local_structs.get(name).cloned() {
      self.record_expr(id, ResolvedExpr::Constructor(target));
      return;
    }
    // A bare variant whose name is a JavaScript global resolves to the
    // global in value position (ADR-0023): `Error('x')` with an
    // `Event::Error` variant in scope is the global `Error`, and the
    // variant must be qualified (`Event::Error`). Patterns are unaffected
    // (they classify through `bind_pattern`/`path_pattern` below).
    // `fetch` under a declared `Net` row is the `std` `Net` operation
    // (ADR-0016), not the JavaScript global: handled network access
    // is refused by default in tests and bound by the entry in
    // programs, while `fetch` in any other row stays the global
    // (`Async + Js`) it has always been.
    if name == "fetch"
      && self
        .body
        .effects
        .as_ref()
        .is_some_and(|terms| terms.iter().any(|term| term.name == "Net"))
      && let Some(entry) = self.effects.by_local_name("Net")
    {
      let entry = entry.clone();
      self.record_expr(
        id,
        ResolvedExpr::Operation(entry.target("fetch", false, self.db)),
      );
      return;
    }
    if is_js_global(name) {
      return;
    }
    // The built-ins `panic`/`unreachable` (ADR-0013), resolved like a
    // built-in variant unless a binding above shadowed them.
    let never = match name {
      "panic" => Some(NeverKind::Panic),
      "unreachable" => Some(NeverKind::Unreachable),
      _ => None,
    };
    if let Some(kind) = never {
      self.record_expr(id, ResolvedExpr::Never(kind));
      return;
    }
    // The built-in `inspect(value, expected)` assertion (ADR-0032),
    // resolved like `panic` unless a binding above shadowed it.
    if name == "inspect" {
      self.record_expr(id, ResolvedExpr::InspectBuiltin);
      return;
    }
    // An effect operation (ADR-0016): a bare name provided by effects
    // in scope. Two effects providing it make the bare call ambiguous
    // (qualify it as `Effect::op`); the first candidate is recorded
    // either way, and the diagnostic blocks emission.
    if self.classify_operation_name(id, name) {
      return;
    }
    let candidates = self.env.variant_candidates(name);
    if !candidates.is_empty() {
      self.record_expr_candidates(id, &candidates);
      let target = candidates.into_iter().next().expect("candidates exist");
      self.record_expr(id, ResolvedExpr::Constructor(target));
      return;
    }
    if !is_js_global(name) {
      let range = self.expr_range(id);
      self.unresolved_name(name, range);
    }
  }
}

impl Resolver<'_> {
  /// The constructor a `::` path denotes, if any: a namespace path
  /// (`ns::Struct`, `ns::Enum::Variant`) or a qualified variant.
  pub(super) fn path_ctor_target(&self, segments: &[String]) -> Option<ConstructorTarget> {
    if segments.len() >= 2
      && let Some(module) = self.namespace_target(&segments[0])
    {
      let by_namespace = match segments {
        [_, item] => match exported_decl(self.db, self.package, module, item, item) {
          Some(ExportedDecl::Struct(target)) => Some(target),
          _ => None,
        },
        [_, ty, variant] => match exported_decl(self.db, self.package, module, ty, ty) {
          Some(ExportedDecl::Enum(decl)) => decl.target(variant),
          _ => None,
        },
        _ => None,
      };
      if by_namespace.is_some() {
        return by_namespace;
      }
    }
    match segments {
      [ty, item] => self.env.qualified_variant(ty, item),
      _ => None,
    }
  }
}

impl Resolver<'_> {
  /// The method or associated function a `Type::name` (or
  /// `namespace::Type::name`) path denotes, traced to the module that
  /// declares `Type` (ADR-0005): resolution classifies the path
  /// here; visibility and typing are the type checker's.
  pub(super) fn method_target(&self, segments: &[String]) -> Option<crate::MethodTarget> {
    let (origin_file, declared) = self.path_type_origin(segments)?;
    let method = segments.last()?;
    find_method_target(self.db, origin_file, &declared, method)
  }
}

impl Resolver<'_> {
  /// The derived associated function a `Type::name` path denotes, when
  /// the type derives that function (ADR-0009).
  pub(super) fn derived_target(&self, segments: &[String]) -> Option<crate::DerivedTarget> {
    let (origin_file, declared) = self.path_type_origin(segments)?;
    let method = segments.last()?;
    find_derived_target(self.db, origin_file, &declared, method)
  }
}

impl Resolver<'_> {
  /// The `(declaring module, declared name)` a two- or three-segment
  /// qualified path's type part denotes, for method and derived
  /// classification.
  pub(super) fn path_type_origin(&self, segments: &[String]) -> Option<(SourceFile, String)> {
    let first = segments.first()?;
    if self.lookup_lexical(first).is_some() {
      return None;
    }
    Some(match segments {
      [ty, _method] => {
        if self.value_shadowed(ty) {
          return None;
        }
        let local = self.env.local_structs.contains_key(ty)
          || self.env.local_enums.iter().any(|decl| decl.name == *ty);
        if local {
          (self.file, ty.clone())
        } else {
          let (import_item, binding) = import_binding(self.tree, ty)?;
          let source = import_item.source.as_deref()?;
          let target = target_module(self.db, self.package, self.file.path(self.db), source)?;
          export_origin(
            self.db,
            self.package,
            target,
            &binding.imported,
            &mut BTreeSet::new(),
          )?
        }
      },
      [namespace, ty, _method] => {
        let module = self.namespace_target(namespace)?;
        export_origin(self.db, self.package, module, ty, &mut BTreeSet::new())?
      },
      _ => return None,
    })
  }
}

impl Resolver<'_> {
  /// The effect operation a qualified path denotes (`Log::log`, or
  /// `namespace::Log::log` through a namespace import).
  pub(super) fn operation_target(&self, segments: &[String]) -> Option<crate::OperationTarget> {
    match segments {
      [effect, op] => {
        if self.lookup_lexical(effect).is_some() {
          return None;
        }
        let entry = self.effects.by_local_name(effect)?;
        let (_, ctl) = entry.operations.iter().find(|(name, _)| name == op)?;
        let ctl = *ctl;
        Some(entry.target(op, ctl, self.db))
      },
      [namespace, effect, op] => {
        let module = self.namespace_target(namespace)?;
        let entry = effect_origin_decl(self.db, self.package, module, effect)?;
        let (_, ctl) = entry.operations.iter().find(|(name, _)| name == op)?;
        let ctl = *ctl;
        Some(entry.target(op, ctl, self.db))
      },
      _ => None,
    }
  }
}

impl Resolver<'_> {
  pub(super) fn classify_path(&mut self, id: ExprId, segments: &[String]) {
    if segments.len() == 2
      && segments[0] == "Number"
      && (segments[1] == "NaN" || segments[1] == "Infinity")
    {
      self.record_expr(id, ResolvedExpr::Number(segments[1].clone()));
      return;
    }
    if let Some(target) = self.path_ctor_target(segments) {
      self.record_expr(id, ResolvedExpr::Constructor(target));
    } else if let Some(target) = self.operation_target(segments) {
      self.record_expr(id, ResolvedExpr::Operation(target));
    } else if let Some(target) = self.method_target(segments) {
      self.record_expr(id, ResolvedExpr::Method(target));
    } else if let Some(target) = self.derived_target(segments) {
      self.record_expr(id, ResolvedExpr::Derived(target));
    } else if segments.len() == 2
      && segments[1] == "new"
      && (segments[0] == "Map" || segments[0] == "Set")
    {
      // The built-in associated constructors `Map::new()` /
      // `Set::new()` (a user-defined `Map::new` method, found above,
      // still wins).
      self.record_expr(id, ResolvedExpr::BuiltinNew(segments[0].clone()));
    } else if segments.len() == 2 && segments[0] == "Ref" && segments[1] == "new" {
      // The built-in `Ref::new(value: T) -> Ref<T>`: pure, no `Js`
      // effect; type inference and codegen recognise the path
      // directly (a user-defined `Ref::new` method, found above,
      // still wins).
    } else if segments.len() == 2 && segments[0] == "Int" && segments[1] == "from" {
      // The built-in `Int::from(n: Number) -> Option<Int>` (ADR-0017):
      // type inference and codegen recognise the path directly, so
      // it records no classification (a user-defined `Int::from`
      // method, found above, still wins).
    } else if !segments
      .first()
      .is_some_and(|first| self.env.failed_import_locals.contains(first))
    {
      // A qualified variant of an enum whose import failed is the link
      // diagnostic's cascade, not a second mistake.
      let range = self.expr_range(id);
      self.diagnostics.push(Diagnostic::unsupported(
        "not supported yet: paths with ::".to_owned(),
        range,
      ));
    }
  }
}

impl Resolver<'_> {
  /// A namespace member that is a struct (`shapes.Item` where
  /// `shapes` is a namespace import) is that struct's constructor.
  pub(super) fn classify_member(&mut self, id: ExprId, object: ExprId, name: &str) {
    if let Some(Expr::Name(ns)) = self.body.exprs.get(index_of_expr(object)).cloned()
      && let Some(module) = self.namespace_target(&ns)
      && let Some(ExportedDecl::Struct(target)) =
        exported_decl(self.db, self.package, module, name, name)
    {
      self.record_expr(id, ResolvedExpr::Constructor(target));
    }
  }
}
