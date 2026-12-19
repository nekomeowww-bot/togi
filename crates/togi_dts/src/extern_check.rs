//! Wiring shadow TypeScript into the compiler (ADR-0019, slice B).
//!
//! `check_module_externs` runs tsrs over a generated shadow `.ts`
//! file per module and maps semantic diagnostics back to togi
//! source ranges as `togi/extern-type-error` diagnostics.
//!
//! Only expressions that touch an `Extern`-typed value (a JS
//! global, a value from a JavaScript module import, or anything
//! derived from one) are emitted into the shadow file, as scoped
//! blocks with typed declarations for the togi bindings they
//! reference and literal arguments preserved verbatim (so
//! TypeScript overload selection works). Complex togi
//! sub-expressions become casts through their known togi type.
//! Packages with no installed types are declared `any` instead of
//! imported, so an uninstalled `zod` never produces `TS2307`.

use std::{
  collections::{BTreeSet, HashMap, HashSet},
  fmt::Write as _,
  path::{Component, Path, PathBuf},
};

use togi_db::{Database, Diagnostic, Package, SourceFile};
use togi_hir::{
  Body,
  BodySourceMap,
  CallArg,
  ConstructorKind,
  Expr,
  ExprId,
  ImportBindingKind,
  Item,
  ItemId,
  JsxTag,
  ModuleItemTree,
  Param,
  RecordField,
  ResolvedExpr,
  Statement,
};
use togi_syntax::TextRange;
use togi_types::{BodyTypes, DeclKey, Type, TypeData};

use crate::shadow::{ShadowCheckRequest, check_shadow_ts};

/// The shadow diagnostic code every extern type error carries.
pub const EXTERN_TYPE_ERROR_CODE: &str = "togi/extern-type-error";

/// Type-checks one module's extern interactions with shadow TypeScript.
///
/// Returns diagnostics mapped back to togi source ranges (ADR-0019
/// slice B). Returns an empty vector without
/// invoking tsrs when the module has no extern interaction (no
/// non-`.tg`/`.tgx` imports in use and no `Extern`-typed
/// expressions reaching a call, `new`, member or index).
#[must_use]
pub fn check_module_externs(
  db: &Database,
  package: Package,
  file: SourceFile,
  project_root: &Path,
) -> Vec<Diagnostic> {
  let mut checker = ModuleChecker::new(db, package, file, project_root);
  checker.run()
}

/// Parameter types of every togi function callable by bare name from
/// this module: its own `fn` items and `fn`s imported from `.tg`
/// modules. Used for call-argument boundary checks.
fn togi_fn_params(
  db: &Database,
  package: Package,
  file: SourceFile,
  tree: &ModuleItemTree,
  file_path: &str,
) -> HashMap<String, Vec<Option<Type>>> {
  let mut out: HashMap<String, Vec<Option<Type>>> = HashMap::new();
  let params_of = |file: SourceFile, item: ItemId| -> Vec<Option<Type>> {
    togi_types::item_signature(db, package, file, item)
      .params
      .iter()
      .map(|param| param.ty.clone())
      .collect()
  };
  for item in &tree.items {
    if let Item::Function(fn_item) = item {
      let params = params_of(file, fn_item.id);
      out.insert(fn_item.name.clone(), params.clone());
      out.insert(fn_item.js_name(), params);
    }
  }
  let parent = file_path.rsplit_once('/').map_or("", |(dir, _)| dir);
  for item in &tree.items {
    let Item::Import(import) = item else { continue };
    let Some(spec) = &import.source else { continue };
    if !togi_hir::is_togi_specifier(spec) {
      continue;
    }
    let module_path = normalize_path(&Path::new(parent).join(spec))
      .to_string_lossy()
      .replace('\\', "/");
    let Some(foreign) = togi_db::package_file(db, package, module_path) else {
      continue;
    };
    let foreign_tree = togi_hir::module_item_tree(db, foreign);
    for binding in &import.bindings {
      for item in &foreign_tree.items {
        if let Item::Function(fn_item) = item
          && fn_item.name == binding.imported
        {
          out.insert(binding.local.clone(), params_of(foreign, fn_item.id));
        }
      }
    }
  }
  out
}

/// One lowered body plus its inference and resolution side tables.
struct BodyCtx {
  body: Body,
  source_map: BodySourceMap,
  types: BodyTypes,
  resolved: HashMap<ExprId, ResolvedExpr>,
  declared_names: HashSet<String>,
  /// Whether this context is a top-level statement item: its `let`
  /// bindings are module values visible to later contexts.
  top_level: bool,
}

impl BodyCtx {
  fn expr_type(&self, id: ExprId) -> Option<Type> {
    self.types.expr_type(id).cloned()
  }

  fn range(&self, id: ExprId) -> TextRange {
    self.source_map.expr_range(id)
  }
}

/// Which shadow interaction shape an emitted block came from.
enum InteractionKind {
  Expr(ExprId),
  Assign {
    target: ExprId,
    value: ExprId,
  },
  /// An extern value crossing a typed togi boundary (an annotated
  /// `let`, a declared return type, or a togi function parameter):
  /// emitted as `const __togi_bound_N: <T> = <value>;` so a mismatch
  /// between the real TypeScript type and `T` is a TS2322.
  Boundary {
    value: ExprId,
    ty: Type,
  },
}

struct Interaction {
  ctx: usize,
  kind: InteractionKind,
}

struct ModuleChecker<'a> {
  db: &'a dyn togi_db::Db,
  package: Package,
  file: SourceFile,
  file_path: String,
  tree: ModuleItemTree,
  project_root: PathBuf,
  effective_root: PathBuf,
  imported_locals: HashSet<String>,
  module_value_names: HashSet<String>,
  /// Local `struct`/`enum`/`type` name -> shadow TypeScript name.
  local_type_names: HashMap<String, String>,
  /// Foreign declaration -> shadow import alias.
  foreign_type_names: HashMap<DeclKey, String>,
  import_lines: Vec<String>,
  any_locals: Vec<String>,
  siblings: Vec<(String, String)>,
  contexts: Vec<BodyCtx>,
  interactions: Vec<Interaction>,
  /// Togi function name (local or imported from a `.tg` module) ->
  /// parameter types in order (`None` for unannotated): the boundary
  /// types for call arguments (ADR-0019 slice C).
  fn_params: HashMap<String, Vec<Option<Type>>>,
  /// Closure nesting depth during interaction collection: a
  /// `return` inside a closure is checked against the closure's
  /// own return type, never the enclosing function's.
  closure_depth: usize,
}

impl<'a> ModuleChecker<'a> {
  fn new(db: &'a Database, package: Package, file: SourceFile, project_root: &Path) -> Self {
    let tree = togi_hir::module_item_tree(db, file);
    let file_path = file.path(db).to_owned();
    let mut imported_locals: HashSet<String> = HashSet::new();
    for item in &tree.items {
      if let Item::Import(item) = item
        && let Some(source) = &item.source
        && !togi_hir::is_togi_specifier(source)
      {
        for binding in &item.bindings {
          imported_locals.insert(binding.local.clone());
        }
      }
    }
    let absolute = absolutize(project_root);
    let effective_root = nearest_node_modules_root(&absolute);
    let fn_params = togi_fn_params(db, package, file, &tree, &file_path);
    Self {
      db,
      package,
      file,
      file_path,
      tree,
      project_root: absolute,
      effective_root,
      imported_locals,
      module_value_names: HashSet::new(),
      local_type_names: HashMap::new(),
      foreign_type_names: HashMap::new(),
      import_lines: Vec::new(),
      any_locals: Vec::new(),
      siblings: Vec::new(),
      contexts: Vec::new(),
      interactions: Vec::new(),
      fn_params,
      closure_depth: 0,
    }
  }

  #[allow(
    clippy::too_many_lines,
    reason = "phases of one check: fast-path scan, shadow synthesis, tsrs, mapping"
  )]
  fn run(&mut self) -> Vec<Diagnostic> {
    self.build_contexts();
    self.collect_interactions();
    // Fast path: no extern interaction anywhere in the module, so
    // tsrs is never invoked (an unused import cannot hurt either).
    if self.interactions.is_empty() {
      return Vec::new();
    }
    self.process_imports();
    self.process_foreign_siblings();
    self.assign_local_type_names();
    let local_decls = self.local_type_declarations();

    let mut shadow = String::new();
    for line in &self.import_lines {
      shadow.push_str(line);
      shadow.push('\n');
    }
    for name in &self.any_locals {
      let _ = writeln!(shadow, "declare const {name}: any;");
    }
    for line in &local_decls {
      shadow.push_str(line);
      shadow.push('\n');
    }
    let mut spans: Vec<(usize, usize, TextRange)> = Vec::new();
    for (index, interaction) in self.interactions.iter().enumerate() {
      let (block, block_spans) = self.emit_interaction(interaction, index);
      let offset = shadow.len();
      for (start, end, range) in block_spans {
        spans.push((offset + start, offset + end, range));
      }
      shadow.push_str(&block);
    }
    shadow.push_str("export {};\n");

    let sibling_refs: Vec<(&str, &str)> = self
      .siblings
      .iter()
      .map(|(name, text)| (name.as_str(), text.as_str()))
      .collect();
    let result = check_shadow_ts(&ShadowCheckRequest {
      project_root: &self.effective_root,
      virtual_file_name: "__togi_shadow__.ts",
      source: &shadow,
      probes: &[],
      sibling_files: &sibling_refs,
    });
    map_diagnostics(&result.diagnostics, &spans)
  }

  /// Lowers and infers every body item of the module, once.
  fn build_contexts(&mut self) {
    let items: Vec<ItemId> = self
      .tree
      .items
      .iter()
      .filter_map(|item| match item {
        Item::Function(_) | Item::TopLevel(_) | Item::ExportDefault(_) => Some(item.id()),
        _ => None,
      })
      .collect();
    for item in &self.tree.items {
      if let Item::Function(fn_item) = item {
        self.module_value_names.insert(fn_item.name.clone());
        self.module_value_names.insert(fn_item.js_name());
      }
    }
    for item_id in items {
      let with = togi_hir::function_body_with_source_map(self.db, self.file, item_id);
      let types = togi_types::infer_body(self.db, self.package, self.file, item_id);
      let resolved = togi_hir::resolve_body(self.db, self.package, self.file, item_id);
      let mut declared_names: HashSet<String> = with
        .body
        .params
        .iter()
        .map(|param| param.name.clone())
        .collect();
      for binding in &types.bindings {
        declared_names.insert(binding.name.clone());
      }
      if matches!(
        self.tree.items.get(item_id.index()),
        Some(Item::TopLevel(_))
      ) {
        for binding in &types.bindings {
          self.module_value_names.insert(binding.name.clone());
        }
      }
      self.contexts.push(BodyCtx {
        body: with.body,
        source_map: with.source_map,
        types,
        resolved: resolved.exprs.into_iter().collect(),
        declared_names,
        top_level: matches!(
          self.tree.items.get(item_id.index()),
          Some(Item::TopLevel(_))
        ),
      });
    }
  }

  fn collect_interactions(&mut self) {
    let mut found: Vec<Interaction> = Vec::new();
    for index in 0 .. self.contexts.len() {
      self.collect_in_context(index, &mut found);
    }
    self.interactions = found;
  }

  #[allow(clippy::too_many_lines, reason = "one arm per statement kind")]
  fn collect_in_context(&mut self, index: usize, found: &mut Vec<Interaction>) {
    let statements: Vec<Statement> = self.contexts[index].body.statements.clone();
    let tail = self.contexts[index].body.tail;
    for statement in &statements {
      match statement {
        Statement::Let {
          pattern,
          init,
          else_block,
          ..
        } => {
          self.let_boundary(index, *pattern, *init, found);
          self.walk_expr(index, *init, false, found, 0);
          if let Some(else_block) = else_block {
            self.walk_expr(index, *else_block, false, found, 0);
          }
        },
        Statement::Assign { target, value, .. } => {
          if self.is_extern_member_or_index(index, *target) {
            found.push(Interaction {
              ctx: index,
              kind: InteractionKind::Assign {
                target: *target,
                value: *value,
              },
            });
            self.walk_expr(index, *target, true, found, 0);
          } else {
            self.walk_expr(index, *target, false, found, 0);
          }
          self.walk_expr(index, *value, false, found, 0);
        },
        Statement::Expr(expr) => {
          self.walk_expr(index, *expr, false, found, 0);
        },
        Statement::Return(Some(expr)) => {
          self.return_boundary(index, *expr, found);
          self.walk_expr(index, *expr, false, found, 0);
        },
        Statement::Return(None)
        | Statement::Break
        | Statement::Continue
        | Statement::Unsupported { .. } => {},
        Statement::LocalFn { definition, .. } => {
          self.walk_expr(index, *definition, false, found, 0);
        },
        Statement::For { iterable, body, .. } => {
          match iterable {
            togi_hir::ForIterable::Expr(expr) => self.walk_expr(index, *expr, false, found, 0),
            togi_hir::ForIterable::Range { start, end, .. } => {
              self.walk_expr(index, *start, false, found, 0);
              self.walk_expr(index, *end, false, found, 0);
            },
          }
          self.walk_expr(index, *body, false, found, 0);
        },
        Statement::While { condition, body } => {
          self.walk_condition(index, *condition, found);
          self.walk_expr(index, *body, false, found, 0);
        },
      }
    }
    if let Some(tail) = tail {
      self.return_boundary(index, tail, found);
      self.walk_expr(index, tail, false, found, 0);
    }
  }

  fn walk_condition(
    &mut self,
    index: usize,
    condition: togi_hir::IfCondition,
    found: &mut Vec<Interaction>,
  ) {
    match condition {
      togi_hir::IfCondition::Expr(expr) => self.walk_expr(index, expr, false, found, 0),
      togi_hir::IfCondition::Let { value, .. } => self.walk_expr(index, value, false, found, 0),
    }
  }

  /// The `let` initializer binding `name` visible from context
  /// `ctx_index` at `use_id`: same-context first, then top-level
  /// contexts (module-level `let`s are separate body items whose
  /// bindings later contexts use as module values).
  fn find_init(&self, ctx_index: usize, name: &str, use_id: ExprId) -> Option<(usize, ExprId)> {
    if let Some(init) = extern_init_for(&self.contexts[ctx_index], name, use_id) {
      return Some((ctx_index, init));
    }
    let mut found: Option<(usize, ExprId)> = None;
    for (index, ctx) in self.contexts.iter().enumerate() {
      if index == ctx_index || !ctx.top_level {
        continue;
      }
      if let Some(init) = extern_init_for(ctx, name, use_id) {
        let prefer = index <= ctx_index;
        if found.is_none() || prefer {
          found = Some((index, init));
        }
      }
    }
    found
  }

  /// Whether `id`'s togi type is `Extern` (possibly under one
  /// `.await`): the values a boundary probe can say something about.
  fn externish(&self, index: usize, id: ExprId) -> bool {
    let ctx = &self.contexts[index];
    if ctx.expr_type(id).is_some_and(|ty| ty.is_extern()) {
      return true;
    }
    match ctx.body.exprs.get(id.index()) {
      Some(Expr::Await(inner)) => ctx.expr_type(*inner).is_some_and(|ty| {
        ty.is_extern() || matches!(ty.data(), TypeData::Promise(inner) if inner.is_extern())
      }),
      _ => false,
    }
  }

  /// Records a boundary interaction when `value` is extern-typed
  /// and `ty` is a concrete togi type (never for `Unknown`/`Extern`
  /// targets, which accept anything).
  fn maybe_boundary(&self, index: usize, value: ExprId, ty: Type, found: &mut Vec<Interaction>) {
    if is_concrete(&ty) && self.externish(index, value) {
      found.push(Interaction {
        ctx: index,
        kind: InteractionKind::Boundary { value, ty },
      });
    }
  }

  /// The boundary check for a `let pattern: T = init` (or the
  /// binding's inferred type when unannotated, which is concrete
  /// only when inference actually determined one).
  fn let_boundary(
    &self,
    index: usize,
    pattern: togi_hir::PatternId,
    init: ExprId,
    found: &mut Vec<Interaction>,
  ) {
    let ctx = &self.contexts[index];
    // Only a simple `let name[: T] = …` binding: for a destructuring
    // pattern the binding type is a field type, not the subject's.
    match ctx.body.patterns.get(pattern.index()) {
      Some(togi_hir::Pattern::Bind { .. } | togi_hir::Pattern::Identifier { .. }) => {},
      _ => return,
    }
    if let Some(binding) = ctx
      .types
      .bindings
      .iter()
      .find(|binding| binding.pattern == pattern)
    {
      let ty = binding.ty.clone();
      self.maybe_boundary(index, init, ty, found);
    }
  }

  /// The boundary check for a function `return`/tail expression
  /// against the body's declared return type.
  fn return_boundary(&self, index: usize, expr: ExprId, found: &mut Vec<Interaction>) {
    if let Some(ret) = self.contexts[index].types.return_type.clone() {
      self.maybe_boundary(index, expr, ret, found);
    }
  }

  /// Boundary checks for positional arguments of a call to a togi
  /// function (same-module or `.tg`-imported) whose parameter has a
  /// concrete annotated type.
  fn param_boundaries(
    &self,
    index: usize,
    callee: ExprId,
    args: &[CallArg],
    found: &mut Vec<Interaction>,
  ) {
    let ctx = &self.contexts[index];
    if ctx.resolved.contains_key(&callee) {
      return;
    }
    let name = match ctx.body.exprs.get(callee.index()) {
      Some(Expr::Name(name)) => name.as_str(),
      Some(Expr::Path(segments)) if segments.len() == 1 => segments[0].as_str(),
      _ => return,
    };
    if ctx.declared_names.contains(name) || self.imported_locals.contains(name) {
      return;
    }
    let Some(params) = self.fn_params.get(name) else {
      return;
    };
    for (position, arg) in args.iter().enumerate() {
      let CallArg::Positional(value) = arg else {
        continue;
      };
      if let Some(Some(ty)) = params.get(position) {
        self.maybe_boundary(index, *value, ty.clone(), found);
      }
    }
  }

  /// Whether expr `id` is a member/index rooted at an `Extern` value.
  fn is_extern_member_or_index(&self, index: usize, id: ExprId) -> bool {
    let ctx = &self.contexts[index];
    match ctx.body.exprs.get(id.index()) {
      Some(Expr::Member { object, .. } | Expr::Index { object, .. }) =>
        ctx.expr_type(*object).is_some_and(|ty| ty.is_extern()),
      _ => false,
    }
  }

  /// Whether `id` is a closure under transparent wrappers
  /// (`.await`/`.try`/`?`/`...`/`unsafe`), i.e. a callback argument.
  fn is_wrapped_closure(&self, index: usize, mut id: ExprId) -> bool {
    let ctx = &self.contexts[index];
    for _ in 0 .. 8 {
      match ctx.body.exprs.get(id.index()) {
        Some(Expr::Closure { .. }) => return true,
        Some(
          Expr::Await(inner)
          | Expr::Try(inner)
          | Expr::Propagate(inner)
          | Expr::Spread(inner)
          | Expr::Unsafe(inner),
        ) => id = *inner,
        _ => return false,
      }
    }
    false
  }

  /// Whether `id` is an extern interaction root: a call/`new` on an
  /// `Extern` callee, or a member/index on an `Extern` object (the
  /// outermost such expression; pipes into an extern call count).
  fn is_interaction_root(&self, index: usize, id: ExprId) -> bool {
    let ctx = &self.contexts[index];
    if ctx.resolved.contains_key(&id)
      || ctx.types.method_calls.iter().any(|(call, _)| *call == id)
      || ctx
        .types
        .intrinsic_calls
        .iter()
        .any(|(call, _)| *call == id)
    {
      return false;
    }
    let Some(expr) = ctx.body.exprs.get(id.index()) else {
      return false;
    };
    match expr {
      Expr::Call { callee, .. } | Expr::New { callee, .. } =>
        ctx.expr_type(*callee).is_some_and(|ty| ty.is_extern())
          || name_extern_init(self, index, *callee, id),
      Expr::Member { object, .. } | Expr::Index { object, .. } =>
        ctx.expr_type(*object).is_some_and(|ty| ty.is_extern())
          || name_extern_init(self, index, *object, id),
      Expr::Pipe { right, .. } => match ctx.body.exprs.get(right.index()) {
        Some(Expr::Call { callee, .. }) => ctx.expr_type(*callee).is_some_and(|ty| ty.is_extern()),
        _ => false,
      },
      _ => false,
    }
  }

  #[allow(clippy::too_many_lines, reason = "one arm per expression kind")]
  fn walk_expr(
    &mut self,
    index: usize,
    id: ExprId,
    covered: bool,
    found: &mut Vec<Interaction>,
    depth: usize,
  ) {
    if depth > 256 {
      return;
    }
    let root = !covered && self.is_interaction_root(index, id);
    if root {
      found.push(Interaction {
        ctx: index,
        kind: InteractionKind::Expr(id),
      });
    }
    let spine_covered = covered || root;
    let Some(expr) = self.contexts[index].body.exprs.get(id.index()).cloned() else {
      return;
    };
    match expr {
      Expr::Call { callee, args, .. } => {
        self.param_boundaries(index, callee, &args, found);
        self.walk_expr(index, callee, spine_covered, found, depth + 1);
        for arg in &args {
          // A closure argument of an already-emitted extern call is
          // emitted as a real arrow inside that call (ADR-0019), so
          // its body must not be re-emitted as a detached interaction
          // (where its parameters would degrade to `any`).
          let arg_covered = spine_covered && self.is_wrapped_closure(index, call_arg_value(arg));
          self.walk_expr(index, call_arg_value(arg), arg_covered, found, depth + 1);
        }
      },
      Expr::New { callee, args } => {
        self.walk_expr(index, callee, spine_covered, found, depth + 1);
        for arg in &args {
          let arg_covered = spine_covered && self.is_wrapped_closure(index, *arg);
          self.walk_expr(index, *arg, arg_covered, found, depth + 1);
        }
      },
      Expr::Member { object, .. } => self.walk_expr(index, object, spine_covered, found, depth + 1),
      Expr::Index { object, index: at } => {
        self.walk_expr(index, object, spine_covered, found, depth + 1);
        self.walk_expr(index, at, false, found, depth + 1);
      },
      Expr::Await(inner)
      | Expr::Try(inner)
      | Expr::Propagate(inner)
      | Expr::Spread(inner)
      | Expr::Unsafe(inner) => self.walk_expr(index, inner, covered, found, depth + 1),
      Expr::Binary { left, right, .. } => {
        self.walk_expr(index, left, false, found, depth + 1);
        self.walk_expr(index, right, false, found, depth + 1);
      },
      Expr::Unary { arg, .. } => self.walk_expr(index, arg, false, found, depth + 1),
      Expr::Array(elems) | Expr::Tuple(elems) =>
        for elem in &elems {
          self.walk_expr(index, *elem, false, found, depth + 1);
        },
      Expr::Record { fields } =>
        for field in &fields {
          self.walk_expr(index, field.value(), false, found, depth + 1);
        },
      Expr::Template { exprs, .. } =>
        for expr in &exprs {
          self.walk_expr(index, *expr, false, found, depth + 1);
        },
      Expr::If {
        condition,
        then_branch,
        else_branch,
      } => {
        self.walk_condition(index, condition, found);
        self.walk_expr(index, then_branch, false, found, depth + 1);
        if let Some(else_branch) = else_branch {
          self.walk_expr(index, else_branch, false, found, depth + 1);
        }
      },
      Expr::Pipe { left, right } => {
        self.walk_expr(index, left, false, found, depth + 1);
        self.walk_expr(index, right, spine_covered, found, depth + 1);
      },
      Expr::Range { start, end, .. } => {
        self.walk_expr(index, start, false, found, depth + 1);
        self.walk_expr(index, end, false, found, depth + 1);
      },
      Expr::Match { subject, arms } => {
        self.walk_expr(index, subject, false, found, depth + 1);
        for arm in &arms {
          if let Some(guard) = arm.guard {
            self.walk_expr(index, guard, false, found, depth + 1);
          }
          self.walk_expr(index, arm.body, false, found, depth + 1);
        }
      },
      Expr::Closure { body, .. } => {
        self.closure_depth += 1;
        // Propagate `covered`: a closure already emitted inside an
        // enclosing extern call keeps its body covered.
        self.walk_expr(index, body, covered, found, depth + 1);
        self.closure_depth -= 1;
      },
      Expr::Handle { expr, clauses } => {
        self.walk_expr(index, expr, false, found, depth + 1);
        for clause in &clauses {
          match clause {
            togi_hir::HandlerClause::Operation { body, .. }
            | togi_hir::HandlerClause::Return { body, .. } => {
              self.walk_expr(index, *body, false, found, depth + 1);
            },
          }
        }
      },
      Expr::Jsx {
        tag,
        attributes,
        children,
      } => {
        if let JsxTag::Component(tag_expr) = tag {
          self.walk_expr(index, tag_expr, false, found, depth + 1);
        }
        for attribute in &attributes {
          self.walk_expr(index, attribute.value(), false, found, depth + 1);
        }
        for child in &children {
          self.walk_expr(index, *child, false, found, depth + 1);
        }
      },
      Expr::Block { statements, tail } => {
        self.walk_block(index, &statements, tail, found, depth + 1);
      },
      Expr::Return(Some(inner)) => {
        if self.closure_depth == 0 {
          self.return_boundary(index, inner, found);
        }
        self.walk_expr(index, inner, false, found, depth + 1);
      },
      Expr::Name(_)
      | Expr::Path(_)
      | Expr::StringLiteral(_)
      | Expr::NumberLiteral(_)
      | Expr::BooleanLiteral(_)
      | Expr::Return(None)
      | Expr::Break
      | Expr::Continue
      | Expr::Unsupported { .. } => {},
    }
  }

  #[allow(clippy::too_many_lines, reason = "one arm per statement kind")]
  fn walk_block(
    &mut self,
    index: usize,
    statements: &[Statement],
    tail: Option<ExprId>,
    found: &mut Vec<Interaction>,
    depth: usize,
  ) {
    for statement in statements {
      match statement {
        Statement::Let {
          pattern,
          init,
          else_block,
          ..
        } => {
          self.let_boundary(index, *pattern, *init, found);
          self.walk_expr(index, *init, false, found, depth);
          if let Some(else_block) = else_block {
            self.walk_expr(index, *else_block, false, found, depth);
          }
        },
        Statement::Assign { target, value, .. } => {
          if self.is_extern_member_or_index(index, *target) {
            found.push(Interaction {
              ctx: index,
              kind: InteractionKind::Assign {
                target: *target,
                value: *value,
              },
            });
            self.walk_expr(index, *target, true, found, depth);
          } else {
            self.walk_expr(index, *target, false, found, depth);
          }
          self.walk_expr(index, *value, false, found, depth);
        },
        Statement::Expr(expr) => {
          self.walk_expr(index, *expr, false, found, depth);
        },
        Statement::Return(Some(expr)) => {
          if self.closure_depth == 0 {
            self.return_boundary(index, *expr, found);
          }
          self.walk_expr(index, *expr, false, found, depth);
        },
        Statement::Return(None)
        | Statement::Break
        | Statement::Continue
        | Statement::Unsupported { .. } => {},
        Statement::LocalFn { definition, .. } => {
          self.walk_expr(index, *definition, false, found, depth);
        },
        Statement::For { iterable, body, .. } => {
          match iterable {
            togi_hir::ForIterable::Expr(expr) => self.walk_expr(index, *expr, false, found, depth),
            togi_hir::ForIterable::Range { start, end, .. } => {
              self.walk_expr(index, *start, false, found, depth);
              self.walk_expr(index, *end, false, found, depth);
            },
          }
          self.walk_expr(index, *body, false, found, depth);
        },
        Statement::While { condition, body } => {
          self.walk_condition(index, *condition, found);
          self.walk_expr(index, *body, false, found, depth);
        },
      }
    }
    if let Some(tail) = tail {
      self.walk_expr(index, tail, false, found, depth);
    }
  }

  /// Emits import lines (and relative-`.d.ts` siblings) for every
  /// non-togi import, declaring `any` for packages with no
  /// installed types.
  fn process_imports(&mut self) {
    let items = self.tree.items.clone();
    for item in &items {
      match item {
        Item::Import(item) => {
          let Some(spec) = &item.source else { continue };
          if togi_hir::is_togi_specifier(spec) {
            continue;
          }
          self.emit_import(item.bindings.as_slice(), spec);
        },
        Item::ExportNamed(item) => {
          let Some(spec) = &item.source else { continue };
          if togi_hir::is_togi_specifier(spec) {
            continue;
          }
          if let Some(shadow_spec) = self.installed_specifier(spec) {
            let parts: Vec<String> = item
              .specifiers
              .iter()
              .map(|s| {
                s.alias
                  .as_ref()
                  .map_or_else(|| s.name.clone(), |alias| format!("{} as {alias}", s.name))
              })
              .collect();
            self.import_lines.push(format!(
              "export {{ {} }} from {};",
              parts.join(", "),
              quote_string(&shadow_spec)
            ));
          }
        },
        Item::ExportAll(item) => {
          let Some(spec) = &item.source else { continue };
          if togi_hir::is_togi_specifier(spec) {
            continue;
          }
          if let Some(shadow_spec) = self.installed_specifier(spec) {
            let line = item.name.as_ref().map_or_else(
              || format!("export * from {};", quote_string(&shadow_spec)),
              |name| format!("export * as {name} from {};", quote_string(&shadow_spec)),
            );
            self.import_lines.push(line);
          }
        },
        _ => {},
      }
    }
  }

  /// The specifier to import in the shadow file when the package
  /// has installed types (rewritten for relative `.d.ts` files),
  /// or `None` when it does not.
  fn installed_specifier(&mut self, spec: &str) -> Option<String> {
    if spec.starts_with("./") || spec.starts_with("../") {
      let dts = self.find_relative_dts(spec)?;
      let text = std::fs::read_to_string(&dts).ok()?;
      let index = self.siblings.len();
      self
        .siblings
        .push((format!("__togi_sib_{index}.d.ts"), text));
      Some(format!("./__togi_sib_{index}"))
    } else if package_has_types(&self.effective_root, spec) {
      Some(spec.to_owned())
    } else {
      None
    }
  }

  fn emit_import(&mut self, bindings: &[togi_hir::ImportBinding], spec: &str) {
    let Some(shadow_spec) = self.installed_specifier(spec) else {
      for binding in bindings {
        if is_ident(&binding.local) && !self.any_locals.contains(&binding.local) {
          self.any_locals.push(binding.local.clone());
        }
      }
      return;
    };
    if bindings.is_empty() {
      self
        .import_lines
        .push(format!("import {};", quote_string(&shadow_spec)));
      return;
    }
    let mut default_name: Option<String> = None;
    let mut namespace_name: Option<String> = None;
    let mut named: Vec<String> = Vec::new();
    for binding in bindings {
      match binding.kind {
        ImportBindingKind::Default => default_name = Some(binding.local.clone()),
        ImportBindingKind::Namespace => namespace_name = Some(binding.local.clone()),
        ImportBindingKind::Named => {
          named.push(if binding.imported == binding.local {
            binding.imported.clone()
          } else {
            format!("{} as {}", binding.imported, binding.local)
          });
        },
      }
    }
    if let Some(ns) = namespace_name {
      self.import_lines.push(format!(
        "import * as {ns} from {};",
        quote_string(&shadow_spec)
      ));
      return;
    }
    let mut head = String::from("import ");
    if let Some(default) = default_name {
      head.push_str(&default);
      if !named.is_empty() {
        head.push_str(", ");
      }
    }
    if !named.is_empty() {
      let _ = write!(head, "{{ {} }}", named.join(", "));
    }
    let _ = write!(head, " from {};", quote_string(&shadow_spec));
    self.import_lines.push(head);
  }

  /// Finds a sibling `.d.ts` for a relative non-togi specifier,
  /// trying the plausible on-disk bases (the project root, its
  /// `src/`, and the source file's directory under either).
  fn find_relative_dts(&self, spec: &str) -> Option<PathBuf> {
    let parent = self.file_path.rsplit_once('/').map_or("", |(dir, _)| dir);
    let mut bases: Vec<PathBuf> = Vec::new();
    for root in [&self.effective_root, &self.project_root] {
      for suffix in ["", "src"] {
        let base = if suffix.is_empty() {
          root.clone()
        } else {
          root.join(suffix)
        };
        bases.push(base.join(parent));
        bases.push(base);
      }
    }
    bases.sort();
    bases.dedup();
    for base in bases {
      let target = normalize_path(&base.join(spec));
      let mut candidates: Vec<PathBuf> = Vec::new();
      if let Some(stem) = target.to_string_lossy().strip_suffix(".js") {
        candidates.push(PathBuf::from(format!("{stem}.d.ts")));
      } else if let Some(stem) = target.to_string_lossy().strip_suffix(".mjs") {
        candidates.push(PathBuf::from(format!("{stem}.d.mts")));
      } else if let Some(stem) = target.to_string_lossy().strip_suffix(".cjs") {
        candidates.push(PathBuf::from(format!("{stem}.d.cts")));
      }
      let mut with_ext = target.clone();
      with_ext.set_extension("d.ts");
      candidates.push(with_ext);
      candidates.push(PathBuf::from(format!("{}.d.ts", target.to_string_lossy())));
      candidates.push(target.join("index.d.ts"));
      for candidate in candidates {
        if candidate.is_file() {
          return Some(candidate);
        }
      }
    }
    None
  }

  /// Serves every other package module as a virtual sibling `.d.ts`
  /// (from [`crate::emit_dts`]) and registers import aliases for
  /// its exported type names.
  fn process_foreign_siblings(&mut self) {
    let files = self.package.files(self.db);
    let mut per_module: Vec<(String, Vec<(String, String)>)> = Vec::new();
    for other in files {
      if *other == self.file {
        continue;
      }
      let Some(dts_text) = crate::emit_dts(self.db, self.package, *other) else {
        continue;
      };
      let rel = other.path(self.db).to_owned();
      let sibling_name = Path::new(&rel)
        .with_extension("d.ts")
        .to_string_lossy()
        .replace('\\', "/");
      let stem: String = Path::new(&rel)
        .with_extension("")
        .to_string_lossy()
        .chars()
        .map(|c| match c {
          '/' | '\\' | '-' | '.' => '_',
          c => c,
        })
        .collect();
      let mut imports: Vec<(String, String)> = Vec::new();
      for name in exported_type_names(&dts_text) {
        let alias = format!("__togi_{stem}_{name}");
        self
          .foreign_type_names
          .insert(DeclKey::new(rel.clone(), name.clone()), alias.clone());
        imports.push((name, alias));
      }
      self.siblings.push((sibling_name, dts_text));
      if !imports.is_empty() {
        per_module.push((rel, imports));
      }
    }
    for (rel, imports) in per_module {
      let spec = format!("./{}", Path::new(&rel).with_extension("").to_string_lossy());
      let parts: Vec<String> = imports
        .iter()
        .map(|(name, alias)| format!("{name} as {alias}"))
        .collect();
      self.import_lines.push(format!(
        "import type {{ {} }} from {};",
        parts.join(", "),
        quote_string(&spec)
      ));
    }
  }

  /// Shadow names for this module's local type declarations,
  /// suffixed on collision with an import or foreign alias.
  fn assign_local_type_names(&mut self) {
    let mut taken: HashSet<String> = self.imported_locals.clone();
    taken.extend(self.foreign_type_names.values().cloned());
    for item in &self.tree.items {
      let name = match item {
        Item::Struct(item) => Some(&item.name),
        Item::Enum(item) => Some(&item.name),
        Item::TypeAlias(item) => Some(&item.name),
        _ => None,
      };
      let Some(name) = name else { continue };
      let mut candidate = name.clone();
      let mut suffix = 2_u32;
      while taken.contains(&candidate) {
        candidate = format!("{name}$shadow{suffix}");
        suffix += 1;
      }
      taken.insert(candidate.clone());
      self.local_type_names.insert(name.clone(), candidate);
    }
  }

  fn shadow_type_name(&self, name: &str) -> String {
    self
      .local_type_names
      .get(name)
      .cloned()
      .unwrap_or_else(|| name.to_owned())
  }

  /// The shadow TypeScript declarations of this module's local
  /// `struct`/`enum`/`type` items (runtime shapes: a one-field
  /// struct is its field type, an enum a discriminated union).
  fn local_type_declarations(&self) -> Vec<String> {
    let mut lines = Vec::new();
    for item in &self.tree.items {
      match item {
        Item::Struct(item) => {
          let fields = togi_types::struct_fields(self.db, self.package, self.file, item.id);
          let generics = generics_decl(&item.generic_params);
          let shadow = self.shadow_type_name(&item.name);
          if fields.fields.len() == 1 && fields.fields[0].name.is_none() {
            let inner = self.ts_type(&fields.fields[0].ty, &item.generic_params, false);
            lines.push(format!("type {shadow}{generics} = {inner};"));
          } else if fields.fields.is_empty() {
            lines.push(format!("type {shadow}{generics} = {{}};"));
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
                format!(
                  "{}: {}",
                  key_text(&name),
                  self.ts_type(&field.ty, &item.generic_params, false)
                )
              })
              .collect();
            lines.push(format!(
              "type {shadow}{generics} = {{ {} }};",
              members.join("; ")
            ));
          }
        },
        Item::Enum(item) => {
          let variants = togi_types::enum_variants(self.db, self.package, self.file, item.id);
          let generics = generics_decl(&item.generic_params);
          let shadow = self.shadow_type_name(&item.name);
          let mut members: Vec<String> = Vec::new();
          for variant in &variants.variants {
            if variant.fields.is_empty() {
              members.push(quote_string(&variant.name));
            } else {
              let mut parts = vec![format!(
                "{}: {}",
                key_text(&variants.tag),
                quote_string(&variant.name)
              )];
              for field in &variant.fields {
                let name = field.name.clone().unwrap_or_else(|| "value".to_owned());
                parts.push(format!(
                  "{}: {}",
                  key_text(&name),
                  self.ts_type(&field.ty, &item.generic_params, false)
                ));
              }
              members.push(format!("{{ {} }}", parts.join("; ")));
            }
          }
          let body = if members.is_empty() {
            "never".to_owned()
          } else {
            members.join(" | ")
          };
          lines.push(format!("type {shadow}{generics} = {body};"));
        },
        Item::TypeAlias(item) => {
          let target = togi_types::type_alias_target(self.db, self.package, self.file, item.id);
          let ty = target.ty.unwrap_or_else(Type::unknown);
          let generics = generics_decl(&item.generic_params);
          let shadow = self.shadow_type_name(&item.name);
          lines.push(format!(
            "type {shadow}{generics} = {};",
            self.ts_type(&ty, &item.generic_params, false)
          ));
        },
        _ => {},
      }
    }
    lines
  }

  /// Renders a lowered togi type as shadow TypeScript. `generics`
  /// are the type parameter names in scope (empty outside a type
  /// declaration, where parameters become `unknown`).
  fn ts_type(&self, ty: &Type, generics: &[String], nested: bool) -> String {
    self.ts_type_depth(ty, generics, nested, 0)
  }

  #[allow(
    clippy::too_many_lines,
    reason = "one arm per type shape, mirroring the .d.ts emitter"
  )]
  fn ts_type_depth(&self, ty: &Type, generics: &[String], nested: bool, depth: usize) -> String {
    if depth > 64 {
      return "unknown".to_owned();
    }
    let inner = |this: &Self, t: &Type| this.ts_type_depth(t, generics, true, depth + 1);
    match ty.data() {
      TypeData::Never => "never".to_owned(),
      TypeData::Unknown | TypeData::Extern | TypeData::Var(_) => "unknown".to_owned(),
      TypeData::Unit => "void".to_owned(),
      TypeData::Bool => "boolean".to_owned(),
      TypeData::Number | TypeData::Int => "number".to_owned(),
      TypeData::BigInt => "bigint".to_owned(),
      TypeData::Str => "string".to_owned(),
      TypeData::Array(elem) => format!("Array<{}>", inner(self, elem)),
      TypeData::Map(key, value) => {
        format!("Map<{}, {}>", inner(self, key), inner(self, value))
      },
      TypeData::Set(elem) => format!("Set<{}>", inner(self, elem)),
      TypeData::Promise(elem) => format!("Promise<{}>", inner(self, elem)),
      TypeData::Tuple(elems) => {
        let elems: Vec<String> = elems.iter().map(|e| inner(self, e)).collect();
        format!("[{}]", elems.join(", "))
      },
      TypeData::Function {
        params,
        ret,
        effects,
      } => {
        let texts: Vec<String> = params
          .iter()
          .enumerate()
          .map(|(i, p)| format!("arg{i}: {}", inner(self, p)))
          .collect();
        let ret_text = self.ts_type_depth(ret, generics, true, depth + 1);
        let is_async = effects
          .effects
          .iter()
          .any(|app| app.decl.module == "core" && app.decl.name == "Async");
        let ret_text = if is_async && !matches!(ret.data(), TypeData::Promise(_)) {
          format!("Promise<{ret_text}>")
        } else {
          ret_text
        };
        let rendered = format!("({}) => {}", texts.join(", "), ret_text);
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
            .map(|(name, field_ty)| {
              format!(
                "{}: {}",
                key_text(name),
                self.ts_type_depth(field_ty, generics, false, depth + 1)
              )
            })
            .collect();
          format!("{{ {} }}", members.join("; "))
        },
      TypeData::Nominal { decl, args, .. } => {
        if decl.module == "core" && decl.name == "Jsx" {
          return "unknown".to_owned();
        }
        if decl.module == "core" && decl.name == "Option" {
          let inner_ty = args.first().cloned().unwrap_or_else(Type::unknown);
          let mut parts = self.option_parts(&inner_ty, generics, depth + 1);
          if !parts.iter().any(|p| p == "undefined") {
            parts.push("undefined".to_owned());
          }
          let joined = parts.join(" | ");
          return if nested && parts.len() > 1 {
            format!("({joined})")
          } else {
            joined
          };
        }
        if decl.module == "core" && decl.name == "Result" {
          let ok = args.first().cloned().unwrap_or_else(Type::unknown);
          let err = args.get(1).cloned().unwrap_or_else(Type::unknown);
          return format!(
            "{{ readonly ok: true; readonly value: {} }} | {{ readonly ok: false; readonly error: {} }}",
            inner(self, &ok),
            inner(self, &err)
          );
        }
        let name = if decl.module == self.file_path {
          // An effect declaration also lands here when named in a
          // type; only struct/enum/alias names were registered.
          self.shadow_type_name(&decl.name)
        } else if let Some(alias) = self.foreign_type_names.get(decl) {
          alias.clone()
        } else {
          return "unknown".to_owned();
        };
        // A known local/foreign name may still be an effect (not a
        // type we emitted); the shadow type declarations and
        // sibling `.d.ts` files cover the rest.
        if args.is_empty() {
          name
        } else {
          let args: Vec<String> = args.iter().map(|a| inner(self, a)).collect();
          format!("{name}<{}>", args.join(", "))
        }
      },
      TypeData::Param { name, .. } =>
        if generics.iter().any(|g| g == name) {
          name.clone()
        } else {
          "unknown".to_owned()
        },
      TypeData::Literal(text) => text.trim().to_owned(),
      TypeData::Union(members) => {
        let mut parts: Vec<String> = Vec::new();
        for member in members {
          let part = self.ts_type_depth(member, generics, true, depth + 1);
          if !parts.contains(&part) {
            parts.push(part);
          }
        }
        let joined = parts.join(" | ");
        if nested && parts.len() > 1 {
          format!("({joined})")
        } else {
          joined
        }
      },
    }
  }

  fn option_parts(&self, ty: &Type, generics: &[String], depth: usize) -> Vec<String> {
    if let TypeData::Nominal { decl, args, .. } = ty.data()
      && decl.module == "core"
      && decl.name == "Option"
    {
      let inner = args.first().cloned().unwrap_or_else(Type::unknown);
      return self.option_parts(&inner, generics, depth + 1);
    }
    vec![self.ts_type_depth(ty, generics, true, depth)]
  }

  /// Emits one interaction as an async immediately-invoked block
  /// (async so `.await` translates), returning the block text and
  /// spans relative to the expression inside it.
  fn emit_interaction(
    &self,
    interaction: &Interaction,
    index: usize,
  ) -> (String, Vec<(usize, usize, TextRange)>) {
    let ctx = &self.contexts[interaction.ctx];
    let mut builder = Builder {
      checker: self,
      ctx,
      ctx_index: interaction.ctx,
      text: String::new(),
      spans: Vec::new(),
      decls: Vec::new(),
      decl_names: HashSet::new(),
      depth: 0,
      scopes: Vec::new(),
    };
    let ok = match &interaction.kind {
      InteractionKind::Expr(id) => builder.emit_expr(*id),
      InteractionKind::Assign { target, value } => {
        let target_ok = builder.emit_expr(*target);
        if target_ok {
          builder.text.push_str(" = ");
          builder.emit_arg(*value);
        }
        target_ok
      },
      InteractionKind::Boundary { value, ty } => {
        builder.emit_boundary(*value, ty, index);
        true
      },
    };
    if !ok {
      return (String::new(), Vec::new());
    }
    let mut block = String::from("(async () => {\n");
    let mut spans: Vec<(usize, usize, TextRange)> = Vec::new();
    for decl in &builder.decls {
      let line_start = block.len();
      for &(start, end, range) in &decl.spans {
        spans.push((line_start + start, line_start + end, range));
      }
      block.push_str(&decl.line);
      block.push('\n');
    }
    let body_offset = block.len();
    block.push_str(&builder.text);
    block.push_str(";\n})();\n");
    for (start, end, range) in builder.spans {
      spans.push((body_offset + start, body_offset + end, range));
    }
    (block, spans)
  }
}

/// One `const` declaration line hoisted above an interaction block:
/// the full line text (without its newline) plus the togi spans of
/// any expression inside it, relative to the line start. Extern
/// locals initialized from their defining expression keep their
/// real TypeScript type this way (ADR-0019 slice C).
struct Decl {
  name: String,
  line: String,
  spans: Vec<(usize, usize, TextRange)>,
}

/// Per-interaction shadow text builder: appends TypeScript for one
/// togi expression, recording `(start, end, togi_range)` spans and
/// the local declarations the expression needs.
struct Builder<'m> {
  checker: &'m ModuleChecker<'m>,
  ctx: &'m BodyCtx,
  ctx_index: usize,
  text: String,
  spans: Vec<(usize, usize, TextRange)>,
  decls: Vec<Decl>,
  decl_names: HashSet<String>,
  depth: usize,
  /// Names bound by enclosing shadow arrow parameters / block
  /// locals: uses refer to those bindings, never to a hoisted
  /// `const … = undefined as any` declaration.
  scopes: Vec<HashSet<String>>,
}

type Checkpoint = (usize, usize, usize);

impl Builder<'_> {
  const fn checkpoint(&self) -> Checkpoint {
    (self.text.len(), self.spans.len(), self.decls.len())
  }

  fn rollback(&mut self, cp: Checkpoint) {
    self.text.truncate(cp.0);
    self.spans.truncate(cp.1);
    for decl in self.decls.drain(cp.2 ..) {
      self.decl_names.remove(&decl.name);
    }
  }

  fn record(&mut self, start: usize, range: TextRange) {
    let end = self.text.len();
    self.spans.push((start, end, range));
  }

  /// Whether `name` is bound by an enclosing shadow arrow/block.
  fn in_scope(&self, name: &str) -> bool {
    self.scopes.iter().any(|scope| scope.contains(name))
  }

  fn declare(&mut self, name: &str, ty: &Type, use_id: ExprId) {
    if self.decl_names.contains(name) || !is_ident(name) || self.in_scope(name) {
      return;
    }
    self.decl_names.insert(name.to_owned());
    // Variable-mediated extern flows (ADR-0019 slice C): a local
    // bound to an `Extern` initializer (`let m = Math.max`,
    // `let s = z.string()`, `let u = new URL(…)`) is declared from
    // its defining shadow expression, so it keeps the real
    // TypeScript type instead of degrading to `any`.
    if !is_concrete(ty)
      && let Some((init_ctx, init)) = self.checker.find_init(self.ctx_index, name, use_id)
      && self.checker.contexts[init_ctx]
        .expr_type(init)
        .is_some_and(|init_ty| init_ty.is_extern())
    {
      if init_ctx == self.ctx_index {
        let cp = self.checkpoint();
        if self.emit_expr(init) {
          let prefix_len = format!("const {name} = ").len();
          let init_text = self.text[cp.0 ..].to_owned();
          let init_spans: Vec<(usize, usize, TextRange)> = self.spans[cp.1 ..]
            .iter()
            .map(|&(start, end, range)| (start - cp.0 + prefix_len, end - cp.0 + prefix_len, range))
            .collect();
          let dep_decls: Vec<Decl> = self.decls.drain(cp.2 ..).collect();
          self.text.truncate(cp.0);
          self.spans.truncate(cp.1);
          self.decls.extend(dep_decls);
          self.decls.push(Decl {
            name: name.to_owned(),
            line: format!("const {name} = {init_text};"),
            spans: init_spans,
          });
          return;
        }
        self.rollback(cp);
        // `rollback` dropped the dependency names; this name stays
        // inserted as the cycle guard for the fallback below.
      } else if self.declare_from_other_ctx(name, init_ctx, init) {
        return;
      }
    }
    let ty_text = if is_concrete(ty) {
      self.checker.ts_type(ty, &[], false)
    } else {
      "any".to_owned()
    };
    self.decls.push(Decl {
      name: name.to_owned(),
      line: format!("const {name}: {ty_text} = undefined as any;"),
      spans: Vec::new(),
    });
  }

  /// Declares `name` from an initializer living in another body
  /// context (a top-level `let` used inside a later item), emitting
  /// the initializer with a sub-builder over that context and
  /// merging any hoisted dependency declarations.
  fn declare_from_other_ctx(&mut self, name: &str, init_ctx: usize, init: ExprId) -> bool {
    let mut sub = Builder {
      checker: self.checker,
      ctx: &self.checker.contexts[init_ctx],
      ctx_index: init_ctx,
      text: String::new(),
      spans: Vec::new(),
      decls: Vec::new(),
      decl_names: self.decl_names.clone(),
      depth: self.depth,
      scopes: self.scopes.clone(),
    };
    if !sub.emit_expr(init) {
      return false;
    }
    let prefix_len = format!("const {name} = ").len();
    let init_spans: Vec<(usize, usize, TextRange)> = sub
      .spans
      .iter()
      .map(|&(start, end, range)| (start + prefix_len, end + prefix_len, range))
      .collect();
    for decl in sub.decls {
      if !self.decl_names.contains(&decl.name) {
        self.decl_names.insert(decl.name.clone());
        self.decls.push(decl);
      }
    }
    self.decls.push(Decl {
      name: name.to_owned(),
      line: format!("const {name} = {};", sub.text),
      spans: init_spans,
    });
    true
  }

  /// Emits `const __togi_bound_N: <T> = <value>;` for a boundary
  /// interaction (ADR-0019 slice C). An `.await`ed value is emitted
  /// without the `await`, against the unwrapped target type.
  fn emit_boundary(&mut self, value: ExprId, ty: &Type, index: usize) {
    let (emit_id, target_ty) = match self.ctx.body.exprs.get(value.index()) {
      Some(Expr::Await(inner)) => {
        let inner = *inner;
        let unwrapped = match ty.data() {
          TypeData::Promise(promise_ty) => (**promise_ty).clone(),
          _ => ty.clone(),
        };
        (inner, unwrapped)
      },
      _ => (value, ty.clone()),
    };
    let target_text = self.checker.ts_type(&target_ty, &[], false);
    let start = self.text.len();
    let _ = write!(self.text, "const __togi_bound_{index}: {target_text} = ");
    let cp = self.checkpoint();
    if !self.emit_expr(emit_id) {
      self.rollback(cp);
      self.emit_arg(emit_id);
    }
    self.record(start, self.ctx.range(value));
  }

  /// Appends an argument: its translation when possible, else a
  /// typed placeholder cast (or `any` for opaque types/closures).
  fn emit_arg(&mut self, id: ExprId) {
    let cp = self.checkpoint();
    if !self.emit_expr(id) {
      self.rollback(cp);
      self.placeholder(id);
    }
  }

  fn placeholder(&mut self, id: ExprId) {
    let start = self.text.len();
    let is_closure = matches!(
      self.ctx.body.exprs.get(id.index()),
      Some(Expr::Closure { .. })
    );
    let text = match self.ctx.expr_type(id) {
      Some(ty) if !is_closure && is_concrete(&ty) => {
        format!(
          "(undefined as unknown as {})",
          self.checker.ts_type(&ty, &[], false)
        )
      },
      _ => "(undefined as any)".to_owned(),
    };
    self.text.push_str(&text);
    self.record(start, self.ctx.range(id));
  }

  #[allow(clippy::too_many_lines, reason = "one arm per expression kind")]
  fn emit_expr(&mut self, id: ExprId) -> bool {
    if self.depth > 256 {
      return false;
    }
    self.depth += 1;
    let result = self.emit_expr_inner(id);
    self.depth -= 1;
    result
  }

  #[allow(clippy::too_many_lines, reason = "one arm per expression kind")]
  fn emit_expr_inner(&mut self, id: ExprId) -> bool {
    let start = self.text.len();
    let Some(expr) = self.ctx.body.exprs.get(id.index()).cloned() else {
      return false;
    };
    let ok = match &expr {
      Expr::StringLiteral(text) => {
        self.text.push_str(&quote_string(text));
        true
      },
      Expr::NumberLiteral(text) => {
        self.text.push_str(text);
        true
      },
      Expr::BooleanLiteral(value) => {
        self.text.push_str(if *value { "true" } else { "false" });
        true
      },
      Expr::Name(name) => self.emit_name(id, name),
      Expr::Path(segments) => self.emit_path(id, segments),
      Expr::Member { object, name } => {
        if !self.emit_expr(*object) {
          return false;
        }
        if is_ident(name) {
          self.text.push('.');
          self.text.push_str(name);
        } else {
          self.text.push('[');
          self.text.push_str(&quote_string(name));
          self.text.push(']');
        }
        true
      },
      Expr::Index { object, index } => {
        if !self.emit_expr(*object) {
          return false;
        }
        self.text.push('[');
        self.emit_arg(*index);
        self.text.push(']');
        true
      },
      Expr::Call { callee, args, .. } => self.emit_call(id, *callee, args),
      Expr::New { callee, args } => {
        let cp = self.checkpoint();
        if !self.emit_expr(*callee) {
          self.rollback(cp);
          return false;
        }
        let callee_text = self.text[cp.0 ..].to_owned();
        let callee_spans: Vec<(usize, usize, TextRange)> = self.spans[cp.1 ..]
          .iter()
          .map(|(s, e, r)| (*s + 4, *e + 4, *r))
          .collect();
        self.rollback(cp);
        self.text.push_str("new ");
        self.text.push_str(&callee_text);
        self.spans.extend(callee_spans);
        self.text.push('(');
        for (i, arg) in args.iter().enumerate() {
          if i > 0 {
            self.text.push_str(", ");
          }
          self.emit_arg(*arg);
        }
        self.text.push(')');
        true
      },
      Expr::Array(elems) | Expr::Tuple(elems) => {
        self.text.push('[');
        for (i, elem) in elems.iter().enumerate() {
          if i > 0 {
            self.text.push_str(", ");
          }
          self.emit_arg(*elem);
        }
        self.text.push(']');
        true
      },
      Expr::Record { fields } => {
        self.text.push_str("{ ");
        let mut first = true;
        for field in fields {
          if !first {
            self.text.push_str(", ");
          }
          first = false;
          match field {
            RecordField::Field { key, value } => {
              self.text.push_str(&key_text(key));
              self.text.push_str(": ");
              self.emit_arg(*value);
            },
            RecordField::Spread(base) => {
              self.text.push_str("...");
              self.emit_arg(*base);
            },
          }
        }
        self.text.push_str(" }");
        true
      },
      Expr::Template { quasis, exprs } => {
        self.text.push('`');
        for (i, quasi) in quasis.iter().enumerate() {
          self.text.push_str(&escape_template(quasi));
          if let Some(expr) = exprs.get(i) {
            self.text.push_str("${");
            self.emit_arg(*expr);
            self.text.push('}');
          }
        }
        self.text.push('`');
        true
      },
      Expr::Await(inner) => {
        self.text.push_str("(await ");
        if !self.emit_expr(*inner) {
          return false;
        }
        self.text.push(')');
        true
      },
      Expr::Try(inner) | Expr::Propagate(inner) | Expr::Unsafe(inner) => self.emit_expr(*inner),
      Expr::Spread(inner) => {
        self.text.push_str("...");
        self.emit_expr(*inner)
      },
      Expr::Pipe { left, right } => self.emit_pipe(*left, *right),
      Expr::Closure { params, body, .. } => self.emit_closure(params, *body),
      _ => false,
    };
    if ok {
      self.record(start, self.ctx.range(id));
    }
    ok
  }

  fn emit_name(&mut self, id: ExprId, name: &str) -> bool {
    if let Some(ResolvedExpr::Constructor(target)) = self.ctx.resolved.get(&id).cloned() {
      return self.emit_bare_constructor(&target);
    }
    if self.ctx.resolved.contains_key(&id) {
      return false;
    }
    if !is_ident(name) {
      return false;
    }
    if self.in_scope(name) || self.checker.imported_locals.contains(name) {
      // An arrow parameter shadows any import/global of its name.
      self.text.push_str(name);
      return true;
    }
    let shadowed_global = togi_hir::JS_GLOBALS.contains(&name)
      && !self.ctx.declared_names.contains(name)
      && !self.checker.module_value_names.contains(name);
    if !shadowed_global {
      let ty = self.ctx.expr_type(id).unwrap_or_else(Type::unknown);
      self.declare(name, &ty, id);
    }
    self.text.push_str(name);
    true
  }

  fn emit_path(&mut self, id: ExprId, segments: &[String]) -> bool {
    match self.ctx.resolved.get(&id).cloned() {
      Some(ResolvedExpr::Number(name)) => {
        self.text.push_str(&name);
        true
      },
      Some(ResolvedExpr::Constructor(target)) => self.emit_bare_constructor(&target),
      _ => segments.len() == 1 && self.emit_name(id, &segments[0]),
    }
  }

  fn emit_bare_constructor(&mut self, target: &togi_hir::ConstructorTarget) -> bool {
    match target.kind {
      ConstructorKind::Variant if target.fields.is_empty() => {
        self.text.push_str(&quote_string(&target.name));
        true
      },
      ConstructorKind::None => {
        self.text.push_str("undefined");
        true
      },
      _ => false,
    }
  }

  #[allow(
    clippy::too_many_lines,
    reason = "constructor shapes plus the ordinary call form"
  )]
  fn emit_call(&mut self, id: ExprId, callee: ExprId, args: &[CallArg]) -> bool {
    if let Some(ResolvedExpr::Constructor(target)) = self.ctx.resolved.get(&id) {
      let target = target.clone();
      return self.emit_constructor_call(&target, args);
    }
    if self
      .ctx
      .types
      .intrinsic_calls
      .iter()
      .any(|(call, _)| *call == id)
      || self
        .ctx
        .types
        .method_calls
        .iter()
        .any(|(call, _)| *call == id)
    {
      return false;
    }
    if let Some(ResolvedExpr::BuiltinNew(name)) = self.ctx.resolved.get(&callee).cloned() {
      self.text.push_str("new ");
      self.text.push_str(&name);
      self.text.push('(');
      self.emit_positional_args(args);
      self.text.push(')');
      return true;
    }
    if self.ctx.resolved.contains_key(&callee) {
      return false;
    }
    let cp = self.checkpoint();
    if !self.emit_expr(callee) {
      self.rollback(cp);
      return false;
    }
    self.text.push('(');
    self.emit_positional_args(args);
    self.text.push(')');
    true
  }

  fn emit_positional_args(&mut self, args: &[CallArg]) {
    let mut first = true;
    for arg in args {
      match arg {
        CallArg::Positional(expr) | CallArg::Spread(expr) => {
          if !first {
            self.text.push_str(", ");
          }
          first = false;
          if matches!(arg, CallArg::Spread(_)) {
            self.text.push_str("...");
          }
          self.emit_arg(*expr);
        },
        CallArg::Named { value, .. } => {
          // Named arguments only occur on constructors (handled
          // separately); keep the value so arity stays honest.
          if !first {
            self.text.push_str(", ");
          }
          first = false;
          self.emit_arg(*value);
        },
      }
    }
  }

  #[allow(
    clippy::too_many_lines,
    reason = "one arm per constructor kind, each spelling its runtime shape"
  )]
  #[allow(
    clippy::branches_sharing_code,
    reason = "every constructor shape succeeds with the same tail value"
  )]
  fn emit_constructor_call(
    &mut self,
    target: &togi_hir::ConstructorTarget,
    args: &[CallArg],
  ) -> bool {
    match target.kind {
      ConstructorKind::Struct => {
        if target.fields.len() == 1 && target.fields[0].is_none() && args.len() == 1 {
          self.emit_arg(call_arg_value(&args[0]));
          return true;
        }
        self.text.push_str("{ ");
        let mut first = true;
        for (i, arg) in args.iter().enumerate() {
          if !first {
            self.text.push_str(", ");
          }
          first = false;
          match arg {
            CallArg::Spread(base) => {
              self.text.push_str("...");
              self.emit_arg(*base);
            },
            CallArg::Named { key, value } => {
              self.text.push_str(&key_text(key));
              self.text.push_str(": ");
              self.emit_arg(*value);
            },
            CallArg::Positional(value) => {
              let key = target
                .fields
                .get(i)
                .and_then(|f| f.as_deref())
                .unwrap_or("value");
              self.text.push_str(&key_text(key));
              self.text.push_str(": ");
              self.emit_arg(*value);
            },
          }
        }
        self.text.push_str(" }");
        true
      },
      ConstructorKind::Variant => {
        if target.fields.is_empty() {
          self.text.push_str(&quote_string(&target.name));
          return true;
        }
        self.text.push_str("{ ");
        let tag = if target.tag.is_empty() {
          "type"
        } else {
          &target.tag
        };
        self.text.push_str(&key_text(tag));
        self.text.push_str(": ");
        self.text.push_str(&quote_string(&target.name));
        for (i, arg) in args.iter().enumerate() {
          self.text.push_str(", ");
          match arg {
            CallArg::Named { key, value } => {
              self.text.push_str(&key_text(key));
              self.text.push_str(": ");
              self.emit_arg(*value);
            },
            CallArg::Positional(value) => {
              let key = target
                .fields
                .get(i)
                .and_then(|f| f.as_deref())
                .unwrap_or("value");
              self.text.push_str(&key_text(key));
              self.text.push_str(": ");
              self.emit_arg(*value);
            },
            CallArg::Spread(base) => {
              self.text.push_str("...");
              self.emit_arg(*base);
            },
          }
        }
        self.text.push_str(" }");
        true
      },
      ConstructorKind::Some => {
        if let Some(arg) = args.first() {
          self.emit_arg(call_arg_value(arg));
        } else {
          self.text.push_str("undefined");
        }
        true
      },
      ConstructorKind::None => {
        self.text.push_str("undefined");
        true
      },
      ConstructorKind::Ok => {
        self.text.push_str("{ ok: true, value: ");
        if let Some(arg) = args.first() {
          self.emit_arg(call_arg_value(arg));
        }
        self.text.push_str(" }");
        true
      },
      ConstructorKind::Err => {
        self.text.push_str("{ ok: false, error: ");
        if let Some(arg) = args.first() {
          self.emit_arg(call_arg_value(arg));
        }
        self.text.push_str(" }");
        true
      },
    }
  }

  /// Emits a closure as a real TypeScript arrow function with
  /// unannotated parameters, so `tsrs` infers parameter types from
  /// the enclosing extern signature (`Promise<number>.then`
  /// contextually types `x` as `number`). Pattern parameters and
  /// other shapes the shadow cannot spell fall back (`false`) to
  /// the caller's `(undefined as any)` placeholder.
  fn emit_closure(&mut self, params: &[Param], body: ExprId) -> bool {
    let cp = self.checkpoint();
    let mut names: Vec<&str> = Vec::new();
    for param in params {
      if param.pattern.is_some()
        || !is_ident(&param.name)
        || param.name.starts_with('$')
        || names.contains(&param.name.as_str())
      {
        return false;
      }
      names.push(&param.name);
    }
    let is_async = expr_contains_await(self.ctx, body, 0);
    let scope: HashSet<String> = names.iter().map(|name| (*name).to_owned()).collect();
    self.scopes.push(scope);
    if is_async {
      self.text.push_str("async ");
    }
    self.text.push('(');
    self.text.push_str(&names.join(", "));
    self.text.push_str(") => ");
    let ok = match self.ctx.body.exprs.get(body.index()).cloned() {
      Some(Expr::Block { statements, tail }) => self.emit_arrow_block(&statements, tail),
      Some(_) => {
        self.text.push('(');
        self.emit_arg(body);
        self.text.push(')');
        true
      },
      None => false,
    };
    self.scopes.pop();
    if !ok {
      self.rollback(cp);
    }
    ok
  }

  /// Emits a closure block body as `{ …; return <tail>; }`.
  /// Statements outside the shadow subset fail the whole closure.
  fn emit_arrow_block(&mut self, statements: &[Statement], tail: Option<ExprId>) -> bool {
    self.scopes.push(HashSet::new());
    self.text.push_str("{ ");
    let mut ok = true;
    for statement in statements {
      if !ok {
        break;
      }
      match statement {
        Statement::Let { pattern, init, .. } => {
          let name = match self.ctx.body.patterns.get(pattern.index()) {
            Some(
              togi_hir::Pattern::Bind { name, .. } | togi_hir::Pattern::Identifier { name, .. },
            ) if is_ident(name) && !name.starts_with('$') => name.clone(),
            _ => {
              ok = false;
              break;
            },
          };
          self.text.push_str("const ");
          self.text.push_str(&name);
          self.text.push_str(" = ");
          self.emit_arg(*init);
          self.text.push_str("; ");
          if let Some(scope) = self.scopes.last_mut() {
            scope.insert(name);
          }
        },
        Statement::Assign { target, value, .. } => {
          let cp = self.checkpoint();
          if self.emit_expr(*target) {
            self.text.push_str(" = ");
            self.emit_arg(*value);
            self.text.push_str("; ");
          } else {
            self.rollback(cp);
            ok = false;
          }
        },
        Statement::Expr(expr) => {
          self.emit_arg(*expr);
          self.text.push_str("; ");
        },
        Statement::Return(Some(expr)) => {
          self.text.push_str("return ");
          self.emit_arg(*expr);
          self.text.push_str("; ");
        },
        Statement::Return(None) => self.text.push_str("return; "),
        Statement::LocalFn { name, definition } if is_ident(name) => {
          if let Some(scope) = self.scopes.last_mut() {
            scope.insert(name.clone());
          }
          self.text.push_str("const ");
          self.text.push_str(name);
          self.text.push_str(" = ");
          self.emit_arg(*definition);
          self.text.push_str("; ");
        },
        _ => ok = false,
      }
    }
    if ok && let Some(tail) = tail {
      self.text.push_str("return ");
      self.emit_arg(tail);
      self.text.push_str("; ");
    }
    self.text.push('}');
    self.scopes.pop();
    ok
  }

  fn emit_pipe(&mut self, left: ExprId, right: ExprId) -> bool {
    let cp = self.checkpoint();
    self.text.push('(');
    let right_expr = self.ctx.body.exprs.get(right.index()).cloned();
    let ok = match right_expr {
      Some(Expr::Call { callee, args, .. }) =>
        if self.emit_expr(callee) {
          self.text.push('(');
          self.emit_arg(left);
          for arg in &args {
            self.text.push_str(", ");
            self.emit_arg(call_arg_value(arg));
          }
          self.text.push(')');
          true
        } else {
          false
        },
      _ =>
        if self.emit_expr(right) {
          self.text.push('(');
          self.emit_arg(left);
          self.text.push(')');
          true
        } else {
          false
        },
    };
    if ok {
      self.text.push(')');
    } else {
      self.rollback(cp);
    }
    ok
  }
}

/// Whether `id` contains an `.await` without crossing a nested
/// closure boundary (such a closure is emitted `async`).
fn expr_contains_await(ctx: &BodyCtx, id: ExprId, depth: usize) -> bool {
  if depth > 256 {
    return false;
  }
  let Some(expr) = ctx.body.exprs.get(id.index()) else {
    return false;
  };
  match expr {
    Expr::Await(_) => true,
    // Nested closures are a boundary: their awaits are their own.
    Expr::Call { callee, args, .. } =>
      expr_contains_await(ctx, *callee, depth + 1)
        || args
          .iter()
          .any(|arg| expr_contains_await(ctx, call_arg_value(arg), depth + 1)),
    Expr::New { callee, args } =>
      expr_contains_await(ctx, *callee, depth + 1)
        || args
          .iter()
          .any(|arg| expr_contains_await(ctx, *arg, depth + 1)),
    Expr::Member { object, .. } => expr_contains_await(ctx, *object, depth + 1),
    Expr::Index { object, index } =>
      expr_contains_await(ctx, *object, depth + 1) || expr_contains_await(ctx, *index, depth + 1),
    Expr::Try(inner)
    | Expr::Propagate(inner)
    | Expr::Spread(inner)
    | Expr::Unsafe(inner)
    | Expr::Return(Some(inner)) => expr_contains_await(ctx, *inner, depth + 1),
    Expr::Binary { left, right, .. } | Expr::Pipe { left, right } =>
      expr_contains_await(ctx, *left, depth + 1) || expr_contains_await(ctx, *right, depth + 1),
    Expr::Unary { arg, .. } => expr_contains_await(ctx, *arg, depth + 1),
    Expr::Array(elems) | Expr::Tuple(elems) => elems
      .iter()
      .any(|elem| expr_contains_await(ctx, *elem, depth + 1)),
    Expr::Record { fields } => fields
      .iter()
      .any(|field| expr_contains_await(ctx, field.value(), depth + 1)),
    Expr::Template { exprs, .. } => exprs
      .iter()
      .any(|expr| expr_contains_await(ctx, *expr, depth + 1)),
    Expr::If {
      condition,
      then_branch,
      else_branch,
    } =>
      condition_contains_await(ctx, condition, depth + 1)
        || expr_contains_await(ctx, *then_branch, depth + 1)
        || else_branch.is_some_and(|branch| expr_contains_await(ctx, branch, depth + 1)),
    Expr::Range { start, end, .. } =>
      expr_contains_await(ctx, *start, depth + 1) || expr_contains_await(ctx, *end, depth + 1),
    Expr::Match { subject, arms } =>
      expr_contains_await(ctx, *subject, depth + 1)
        || arms.iter().any(|arm| {
          arm
            .guard
            .is_some_and(|guard| expr_contains_await(ctx, guard, depth + 1))
            || expr_contains_await(ctx, arm.body, depth + 1)
        }),
    Expr::Handle { expr, clauses } =>
      expr_contains_await(ctx, *expr, depth + 1)
        || clauses.iter().any(|clause| {
          let body = match clause {
            togi_hir::HandlerClause::Operation { body, .. }
            | togi_hir::HandlerClause::Return { body, .. } => body,
          };
          expr_contains_await(ctx, *body, depth + 1)
        }),
    Expr::Jsx {
      tag,
      attributes,
      children,
    } =>
      matches!(tag, JsxTag::Component(tag_expr) if expr_contains_await(ctx, *tag_expr, depth + 1))
        || attributes
          .iter()
          .any(|attribute| expr_contains_await(ctx, attribute.value(), depth + 1))
        || children
          .iter()
          .any(|child| expr_contains_await(ctx, *child, depth + 1)),
    Expr::Block { statements, tail } =>
      statements
        .iter()
        .any(|statement| statement_contains_await(ctx, statement, depth + 1))
        || tail.is_some_and(|tail| expr_contains_await(ctx, tail, depth + 1)),
    _ => false,
  }
}

fn condition_contains_await(
  ctx: &BodyCtx,
  condition: &togi_hir::IfCondition,
  depth: usize,
) -> bool {
  match condition {
    togi_hir::IfCondition::Expr(expr) => expr_contains_await(ctx, *expr, depth),
    togi_hir::IfCondition::Let { value, .. } => expr_contains_await(ctx, *value, depth),
  }
}

fn statement_contains_await(ctx: &BodyCtx, statement: &Statement, depth: usize) -> bool {
  match statement {
    Statement::Let {
      init, else_block, ..
    } =>
      expr_contains_await(ctx, *init, depth)
        || else_block.is_some_and(|expr| expr_contains_await(ctx, expr, depth)),
    Statement::Assign { target, value, .. } =>
      expr_contains_await(ctx, *target, depth) || expr_contains_await(ctx, *value, depth),
    Statement::Expr(expr) | Statement::Return(Some(expr)) => expr_contains_await(ctx, *expr, depth),
    Statement::For { iterable, body, .. } => {
      let iterable_awaits = match iterable {
        togi_hir::ForIterable::Expr(expr) => expr_contains_await(ctx, *expr, depth),
        togi_hir::ForIterable::Range { start, end, .. } =>
          expr_contains_await(ctx, *start, depth) || expr_contains_await(ctx, *end, depth),
      };
      iterable_awaits || expr_contains_await(ctx, *body, depth)
    },
    Statement::While { condition, body } =>
      condition_contains_await(ctx, condition, depth) || expr_contains_await(ctx, *body, depth),
    _ => false,
  }
}

const fn call_arg_value(arg: &CallArg) -> ExprId {
  match arg {
    CallArg::Positional(expr) | CallArg::Spread(expr) => *expr,
    CallArg::Named { value, .. } => *value,
  }
}

/// Whether `id` (in context `ctx_index`) is a plain name whose
/// `let` initializer is `Extern`-typed. Needed because inference
/// stamps a use of an extern-bound variable in callee position
/// with a synthetic function type, hiding the binding's `Extern`
/// type from `expr_type` (ADR-0019 slice C).
fn name_extern_init(
  checker: &ModuleChecker<'_>,
  ctx_index: usize,
  id: ExprId,
  use_id: ExprId,
) -> bool {
  let ctx = &checker.contexts[ctx_index];
  let name = match ctx.body.exprs.get(id.index()) {
    Some(Expr::Name(name)) => name.as_str(),
    Some(Expr::Path(segments)) if segments.len() == 1 => segments[0].as_str(),
    _ => return false,
  };
  checker
    .find_init(ctx_index, name, use_id)
    .and_then(|(init_ctx, init)| checker.contexts[init_ctx].expr_type(init))
    .is_some_and(|ty| ty.is_extern())
}

/// The initializer expression of the `let` binding `name` visible
/// at `use_id` in `ctx` (the nearest preceding binding in arena
/// order, else the earliest), if `name` is bound by a simple
/// `let` pattern anywhere in the body.
fn extern_init_for(ctx: &BodyCtx, name: &str, use_id: ExprId) -> Option<ExprId> {
  let mut candidates: Vec<ExprId> = Vec::new();
  let mut scan = |statements: &[Statement]| {
    for statement in statements {
      let Statement::Let { pattern, init, .. } = statement else {
        continue;
      };
      let pattern_name = match ctx.body.patterns.get(pattern.index()) {
        Some(togi_hir::Pattern::Bind { name, .. } | togi_hir::Pattern::Identifier { name, .. }) =>
          name.as_str(),
        _ => continue,
      };
      if pattern_name == name {
        candidates.push(*init);
      }
    }
  };
  scan(&ctx.body.statements);
  for expr in &ctx.body.exprs {
    if let Expr::Block { statements, .. } = expr {
      scan(statements);
    }
  }
  candidates.sort_by_key(|init| init.index());
  let use_index = use_id.index();
  candidates
    .iter()
    .rev()
    .find(|init| init.index() < use_index)
    .copied()
    .or_else(|| candidates.first().copied())
}

/// Whether `ty` has no opaque hole (no `Extern`/`Unknown`/free
/// variable/parameter anywhere), so a cast through it is exact.
fn is_concrete(ty: &Type) -> bool {
  is_concrete_depth(ty, 0)
}

fn is_concrete_depth(ty: &Type, depth: usize) -> bool {
  if depth > 64 {
    return false;
  }
  match ty.data() {
    TypeData::Unknown | TypeData::Extern | TypeData::Var(_) | TypeData::Param { .. } => false,
    TypeData::Nominal { decl, args, .. } =>
      !(decl.module == "core" && decl.name == "Jsx")
        && args.iter().all(|a| is_concrete_depth(a, depth + 1)),
    TypeData::Array(elem) | TypeData::Set(elem) | TypeData::Promise(elem) =>
      is_concrete_depth(elem, depth + 1),
    TypeData::Map(key, value) =>
      is_concrete_depth(key, depth + 1) && is_concrete_depth(value, depth + 1),
    TypeData::Tuple(elems) | TypeData::Union(elems) =>
      elems.iter().all(|e| is_concrete_depth(e, depth + 1)),
    TypeData::Function { params, ret, .. } =>
      params.iter().all(|p| is_concrete_depth(p, depth + 1)) && is_concrete_depth(ret, depth + 1),
    TypeData::Record { fields, .. } => fields.iter().all(|(_, f)| is_concrete_depth(f, depth + 1)),
    _ => true,
  }
}

/// Exports of a `.d.ts` text that are type declarations
/// (`export interface X`, `export type X`).
fn exported_type_names(dts: &str) -> Vec<String> {
  let mut names = Vec::new();
  for line in dts.lines() {
    let trimmed = line.trim();
    for prefix in ["export interface ", "export type "] {
      if let Some(rest) = trimmed.strip_prefix(prefix) {
        let name: String = rest
          .chars()
          .take_while(|c| c.is_alphanumeric() || *c == '_' || *c == '$')
          .collect();
        if !name.is_empty() && !names.contains(&name) {
          names.push(name);
        }
      }
    }
  }
  names
}

/// Whether package `spec` (bare or `node:`) has installed types
/// under the `node_modules` of `effective_root` (the nearest
/// ancestor directory containing one).
fn package_has_types(effective_root: &Path, spec: &str) -> bool {
  let Some(rest) = spec.strip_prefix("node:") else {
    return bare_package_has_types(effective_root, spec);
  };
  let _ = rest;
  has_types_node(effective_root)
}

fn has_types_node(effective_root: &Path) -> bool {
  let mut current: Option<&Path> = Some(effective_root);
  while let Some(dir) = current {
    if dir.join("node_modules/@types/node").is_dir() {
      return true;
    }
    current = dir.parent();
  }
  false
}

fn bare_package_has_types(effective_root: &Path, spec: &str) -> bool {
  let (package, types_name) = if let Some(stripped) = spec.strip_prefix('@') {
    let mut parts = stripped.splitn(2, '/');
    let scope = parts.next().unwrap_or("");
    let name = parts.next().unwrap_or("");
    if name.is_empty() {
      return false;
    }
    (format!("@{scope}/{name}"), format!("{scope}__{name}"))
  } else {
    let head = spec.split('/').next().unwrap_or(spec);
    (head.to_owned(), head.to_owned())
  };
  let nm = effective_root.join("node_modules");
  if nm.join("@types").join(&types_name).is_dir() {
    return true;
  }
  // A bare Node built-in name (`fs`, `path`, …) is typed by
  // `@types/node` when present.
  if !spec.contains('/') && is_node_builtin(spec) && has_types_node(effective_root) {
    return true;
  }
  let pkg_dir = nm.join(&package);
  if !pkg_dir.is_dir() {
    return false;
  }
  if dir_has_dts(&pkg_dir) {
    return true;
  }
  let manifest = pkg_dir.join("package.json");
  if let Ok(text) = std::fs::read_to_string(&manifest)
    && text.contains(".d.ts")
  {
    return true;
  }
  // One level down (`dist/index.d.ts` style entries).
  if let Ok(entries) = std::fs::read_dir(&pkg_dir) {
    for entry in entries.flatten() {
      if entry.path().is_dir() && dir_has_dts(&entry.path()) {
        return true;
      }
    }
  }
  false
}

fn dir_has_dts(dir: &Path) -> bool {
  let Ok(entries) = std::fs::read_dir(dir) else {
    return false;
  };
  entries.flatten().any(|entry| {
    entry.path().extension().is_some_and(|ext| ext == "ts")
      && entry.path().to_string_lossy().ends_with(".d.ts")
  })
}

fn is_node_builtin(name: &str) -> bool {
  matches!(
    name,
    "assert"
      | "buffer"
      | "child_process"
      | "cluster"
      | "console"
      | "constants"
      | "crypto"
      | "dgram"
      | "dns"
      | "domain"
      | "events"
      | "fs"
      | "http"
      | "http2"
      | "https"
      | "inspector"
      | "module"
      | "net"
      | "os"
      | "path"
      | "perf_hooks"
      | "process"
      | "punycode"
      | "querystring"
      | "readline"
      | "repl"
      | "stream"
      | "string_decoder"
      | "sys"
      | "timers"
      | "tls"
      | "trace_events"
      | "tty"
      | "url"
      | "util"
      | "v8"
      | "vm"
      | "wasi"
      | "worker_threads"
      | "zlib"
  )
}

/// The nearest ancestor of `start` (inclusive) containing a
/// `node_modules` directory, or `start` itself.
fn nearest_node_modules_root(start: &Path) -> PathBuf {
  let mut current: Option<&Path> = Some(start);
  while let Some(dir) = current {
    if dir.join("node_modules").is_dir() {
      return dir.to_path_buf();
    }
    current = dir.parent();
  }
  start.to_path_buf()
}

fn absolutize(path: &Path) -> PathBuf {
  if path.is_absolute() {
    normalize_path(path)
  } else {
    normalize_path(
      &std::env::current_dir()
        .unwrap_or_else(|_| PathBuf::from("."))
        .join(path),
    )
  }
}

/// Folds `.`/`..` components lexically (no filesystem access).
fn normalize_path(path: &Path) -> PathBuf {
  let mut absolute = false;
  let mut parts: Vec<std::ffi::OsString> = Vec::new();
  for component in path.components() {
    match component {
      Component::RootDir | Component::Prefix(_) => {
        absolute = true;
      },
      Component::ParentDir =>
        if matches!(parts.last(), Some(last) if last != "..") {
          parts.pop();
        } else if !absolute {
          parts.push(std::ffi::OsString::from(".."));
        },
      Component::CurDir => {},
      Component::Normal(part) => parts.push(part.to_owned()),
    }
  }
  let mut out = if absolute {
    PathBuf::from("/")
  } else {
    PathBuf::new()
  };
  out.extend(parts);
  if out.as_os_str().is_empty() {
    out.push(".");
  }
  out
}

fn is_ident(name: &str) -> bool {
  let mut chars = name.chars();
  chars.next().is_some_and(|first| {
    (first.is_alphabetic() || first == '_' || first == '$')
      && chars.all(|ch| ch.is_alphanumeric() || ch == '_' || ch == '$')
  })
}

fn key_text(name: &str) -> String {
  if is_ident(name) {
    name.to_owned()
  } else {
    quote_string(name)
  }
}

/// A double-quoted, escaped string literal.
fn quote_string(text: &str) -> String {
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

fn escape_template(text: &str) -> String {
  let mut out = String::new();
  let mut chars = text.chars().peekable();
  while let Some(ch) = chars.next() {
    match ch {
      '\\' => out.push_str("\\\\"),
      '`' => out.push_str("\\`"),
      '$' if chars.peek() == Some(&'{') => out.push_str("\\$"),
      ch => out.push(ch),
    }
  }
  out
}

fn generics_decl(names: &[String]) -> String {
  if names.is_empty() {
    String::new()
  } else {
    format!("<{}>", names.join(", "))
  }
}

/// The quoted name in a `Cannot find name 'x'` style message.
fn quoted_name(message: &str) -> Option<&str> {
  let start = message.find('\'')? + 1;
  let rest = &message[start ..];
  let end = rest.find('\'')?;
  Some(&rest[.. end])
}

/// Maps shadow diagnostics to togi diagnostics, dropping
/// uninstalled-package noise (`TS2307`), JS-only packages
/// (`TS7016`), unknown JS globals the bundled libs do not declare
/// (`process` without `@types/node`, `TS2304`/`TS2580`), and any
/// diagnostic not overlapping a recorded interaction span.
fn map_diagnostics(
  diagnostics: &[crate::shadow::ShadowDiagnostic],
  spans: &[(usize, usize, TextRange)],
) -> Vec<Diagnostic> {
  let mut seen: BTreeSet<(u32, String, u32, u32)> = BTreeSet::new();
  let mut out: Vec<Diagnostic> = Vec::new();
  for diagnostic in diagnostics {
    if matches!(diagnostic.code, 2307 | 7016) {
      continue;
    }
    if matches!(diagnostic.code, 2304 | 2580 | 2591)
      && quoted_name(&diagnostic.message).is_some_and(|name| togi_hir::JS_GLOBALS.contains(&name))
    {
      continue;
    }
    let Some(range) = mapped_range(diagnostic.start, diagnostic.end, spans) else {
      continue;
    };
    let start = u32::from(range.start());
    let end = u32::from(range.end());
    if !seen.insert((diagnostic.code, diagnostic.message.clone(), start, end)) {
      continue;
    }
    // De-duplicate identical findings at the same range that only
    // differ by the code a nested/outer emission produced twice.
    out.push(Diagnostic::new(
      EXTERN_TYPE_ERROR_CODE,
      format!("TS{}: {}", diagnostic.code, diagnostic.message),
      range,
    ));
  }
  out
}

fn mapped_range(
  start: usize,
  end: usize,
  spans: &[(usize, usize, TextRange)],
) -> Option<TextRange> {
  let mut best: Option<&(usize, usize, TextRange)> = None;
  for span in spans {
    let contains = start >= span.0 && start < span.1.max(span.0 + 1);
    let overlaps = start < span.1 && end > span.0;
    if (contains || overlaps) && best.is_none_or(|current| span.1 - span.0 < current.1 - current.0)
    {
      best = Some(span);
    }
  }
  best.map(|span| span.2)
}

#[cfg(test)]
mod tests {
  use std::sync::atomic::{AtomicU32, Ordering};

  use togi_db::{Database, Package, SourceFile};
  use togi_syntax::FileKind;

  use super::{EXTERN_TYPE_ERROR_CODE, check_module_externs};

  /// Runs the extern shadow check over a one-file module in a fresh
  /// temporary project root (bundled TS libs only).
  fn check(source: &str) -> Vec<togi_db::Diagnostic> {
    static COUNTER: AtomicU32 = AtomicU32::new(0);
    let unique = COUNTER.fetch_add(1, Ordering::Relaxed);
    let root = std::env::temp_dir().join(format!(
      "togi-dts-extern-test-{}-{unique}",
      std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("create temp project root");
    let db = Database::default();
    let file = SourceFile::new(&db, "main.tg".to_owned(), source.to_owned(), FileKind::Tg);
    let package = Package::new(&db, String::new(), vec![file]);
    let diagnostics = check_module_externs(&db, package, file, &root);
    let _ = std::fs::remove_dir_all(&root);
    diagnostics
  }

  #[test]
  fn promise_then_callback_param_is_contextually_typed() {
    // `x` is inferred `number` from `Promise<number>.then`, so
    // `x.toUpperCase()` is a TS2339 extern-type-error, mapped once.
    let diagnostics = check("Promise.resolve(1).then(x => x.toUpperCase())\n");
    assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
    let diagnostic = &diagnostics[0];
    assert_eq!(diagnostic.code(), EXTERN_TYPE_ERROR_CODE);
    assert!(
      diagnostic.message().contains("TS2339"),
      "expected TS2339, got {}",
      diagnostic.message()
    );
    assert!(
      diagnostic.message().contains("toUpperCase"),
      "expected the member name in the message, got {}",
      diagnostic.message()
    );

    // The same body over `Promise<string>` checks cleanly.
    let diagnostics = check("Promise.resolve('hi').then(x => x.toUpperCase())\n");
    assert!(
      diagnostics.is_empty(),
      "string callback must pass, got {diagnostics:?}"
    );
  }

  #[test]
  fn set_timeout_callback_body_is_checked() {
    let diagnostics = check("setTimeout(() => console.log(1), 100)\n");
    assert!(
      diagnostics.is_empty(),
      "setTimeout callback must pass, got {diagnostics:?}"
    );
  }
}
